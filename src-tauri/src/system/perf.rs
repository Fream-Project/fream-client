//! Performance values for the in-game overlay's statistics line, FPS, CPU, GPU, memory, battery
//!
//! Everything is read from the kernel's interfaces, nothing is installed:
//!
//! * **FPS / frame times**: Fream's Vulkan layer in the game, `system::vkfps` sends one message per present into a
//!   System V message queue that is read here. (gamescope's own frame reports for MangoHud only exist with its
//!   headless / DRM backends, not as a window on the desktop - measured 2026-11-14.)
//! * **CPU**: `/proc/stat`, total and per core, `cpufreq`, clock, hwmon `k10temp` / `zenpower` / `coretemp`
//!   (temperature), RAPL, power, only if readable - usually root-only
//! * **GPU**: AMD via sysfs, `gpu_busy_percent`, VRAM, hwmon edge/junction/mem temperature, power, clocks, fan,
//!   NVIDIA via `nvidia-smi`, Intel only the clock. With several GPUs the one with the most VRAM is shown
//! * **Memory**: `/proc/meminfo`. **Battery**: `/sys/class/power_supply`.
//!
//! A value that cannot be read is `None`, the overlay shows a dash, never a guess

use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Performance values for the overlay
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfSnapshot {
    pub fps: Option<f32>,
    pub frametime_ms: Option<f32>,
    pub frametime_max_ms: Option<f32>,
    /// FPS of the slowest 1 % of the frames of the last `LOW_WINDOW`.
    pub fps_low1: Option<f32>,
    pub cpu_usage: Option<f32>,
    pub cpu_cores: Vec<f32>,
    pub cpu_mhz: Option<f32>,
    pub cpu_temp: Option<f32>,
    pub cpu_power_w: Option<f32>,
    pub gpu_name: Option<String>,
    pub gpu_usage: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub gpu_hotspot: Option<f32>,
    pub gpu_mem_temp: Option<f32>,
    pub gpu_mhz: Option<f32>,
    pub gpu_mem_mhz: Option<f32>,
    pub gpu_power_w: Option<f32>,
    pub gpu_fan_rpm: Option<f32>,
    pub vram_used_mb: Option<f32>,
    pub vram_total_mb: Option<f32>,
    pub ram_used_mb: Option<f32>,
    pub ram_total_mb: Option<f32>,
    pub swap_used_mb: Option<f32>,
    pub swap_total_mb: Option<f32>,
    pub battery_percent: Option<f32>,
    pub battery_watts: Option<f32>,
    pub battery_charging: Option<bool>,
}

// Pure parsers, tested

/// One `cpu` / `cpuN` line of `/proc/stat`: (busy, total) jiffies
///
/// # Arguments
/// * `line` - &str
///
/// # Returns
/// Option<(String, u64, u64)>
pub(crate) fn parse_cpu_line(line: &str) -> Option<(String, u64, u64)> {
    let mut parts = line.split_whitespace();
    let name = parts.next()?;
    if !name.starts_with("cpu") {
        return None;
    }
    let v: Vec<u64> = parts.filter_map(|p| p.parse().ok()).collect();
    if v.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq steal, guest is already part of user
    let total: u64 = v.iter().take(8).sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some((name.to_string(), total.saturating_sub(idle), total))
}

/// Usage in percent between two, busy, total samples
///
/// # Arguments
/// * `prev` - (u64, u64)
/// * `now` - (u64, u64)
///
/// # Returns
/// Option<f32>
pub(crate) fn usage_between(prev: (u64, u64), now: (u64, u64)) -> Option<f32> {
    let dt = now.1.checked_sub(prev.1)?;
    let db = now.0.checked_sub(prev.0)?;
    (dt > 0).then(|| (db as f32 / dt as f32 * 100.0).clamp(0.0, 100.0))
}

/// `/proc/meminfo` ->, ram used, ram total, swap used, swap total in MiB
///
/// # Arguments
/// * `text` - &str
///
/// # Returns
/// (Option<f32>, Option<f32>, Option<f32>, Option<f32>)
pub(crate) fn parse_meminfo(text: &str) -> (Option<f32>, Option<f32>, Option<f32>, Option<f32>) {
    let mut kb: HashMap<&str, f32> = HashMap::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if let (Some(k), Some(v)) = (it.next(), it.next()) {
            if let Ok(v) = v.parse::<f32>() {
                kb.insert(k.trim_end_matches(':'), v);
            }
        }
    }
    let mb = |v: f32| v / 1024.0;
    let total = kb.get("MemTotal").copied();
    let used = total.zip(kb.get("MemAvailable").copied()).map(|(t, a)| mb(t - a));
    let swap_total = kb.get("SwapTotal").copied();
    let swap_used = swap_total.zip(kb.get("SwapFree").copied()).map(|(t, f)| mb(t - f));
    (used, total.map(mb), swap_used, swap_total.map(mb))
}

/// A message of Fream's frame time layer, without the leading `long` type: (pid, frame time in ns)
/// Layout, `vkfps/fream_vkfps.c`: version u32 = 1 @0, pid u32 @4, frame time u64 @8
///
/// # Arguments
/// * `body` - &[u8]
///
/// # Returns
/// Option<(u32, u64)>
pub(crate) fn parse_frame_msg(body: &[u8]) -> Option<(u32, u64)> {
    if body.len() < 16 {
        return None;
    }
    let version = u32::from_le_bytes(body[0..4].try_into().ok()?);
    if version != 1 {
        return None;
    }
    let pid = u32::from_le_bytes(body[4..8].try_into().ok()?);
    let ft = u64::from_le_bytes(body[8..16].try_into().ok()?);
    (ft > 0 && ft < 10_000_000_000).then_some((pid, ft))
}

/// The game among the processes that present, a launcher and the game, or several helper processes: the one
/// with the most frames in the last second
///
/// # Arguments
/// * `frames` - &[(u32, u64)]
///
/// # Returns
/// Option<u32>
pub(crate) fn busiest_pid(frames: &[(u32, u64)]) -> Option<u32> {
    let mut count: HashMap<u32, usize> = HashMap::new();
    for (pid, _) in frames {
        *count.entry(*pid).or_default() += 1;
    }
    count.into_iter().max_by_key(|(pid, n)| (*n, *pid)).map(|(pid, _)| pid)
}

/// `nvidia-smi --query-gpu=name,utilization.gpu,temperature.gpu,clocks.gr,clocks.mem,power.draw,fan.speed,
/// memory.used,memory.total --format=csv,noheader,nounits`, first GPU. Fan speed is in percent there
///
/// # Arguments
/// * `line` - &str
///
/// # Returns
/// Option<NvidiaValues>
pub(crate) fn parse_nvidia_smi(line: &str) -> Option<NvidiaValues> {
    let f: Vec<&str> = line.lines().next()?.split(',').map(|s| s.trim()).collect();
    if f.len() < 9 {
        return None;
    }
    let num = |s: &str| s.parse::<f32>().ok();
    Some(NvidiaValues {
        name: f[0].to_string(),
        usage: num(f[1]),
        temp: num(f[2]),
        mhz: num(f[3]),
        mem_mhz: num(f[4]),
        power_w: num(f[5]),
        vram_used_mb: num(f[7]),
        vram_total_mb: num(f[8]),
    })
}

/// Values from nvidia-smi
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NvidiaValues {
    pub name: String,
    pub usage: Option<f32>,
    pub temp: Option<f32>,
    pub mhz: Option<f32>,
    pub mem_mhz: Option<f32>,
    pub power_w: Option<f32>,
    pub vram_used_mb: Option<f32>,
    pub vram_total_mb: Option<f32>,
}

/// Frame statistics over the frame times, ns of the last second and of the last `LOW_WINDOW`.
/// Returns, fps, mean frame time ms, max frame time ms, 1 % low fps
///
/// # Arguments
/// * `last_second` - &[u64]
/// * `window` - &[u64]
///
/// # Returns
/// (Option<f32>, Option<f32>, Option<f32>, Option<f32>)
pub(crate) fn frame_stats(last_second: &[u64], window: &[u64]) -> (Option<f32>, Option<f32>, Option<f32>, Option<f32>) {
    if last_second.is_empty() {
        return (None, None, None, None);
    }
    let mean = last_second.iter().sum::<u64>() as f64 / last_second.len() as f64;
    let max = *last_second.iter().max().unwrap_or(&0) as f64;
    let mut sorted: Vec<u64> = window.to_vec();
    sorted.sort_unstable();
    let low = if sorted.len() >= 10 {
        let idx = ((sorted.len() as f64) * 0.99).ceil() as usize - 1;
        Some((1e9 / sorted[idx.min(sorted.len() - 1)] as f64) as f32)
    } else {
        None
    };
    (Some((1e9 / mean) as f32), Some((mean / 1e6) as f32), Some((max / 1e6) as f32), low)
}

// Frame times from Fream's Vulkan layer, see `system::vkfps`

/// Frames this old still count for the 1 % low
const LOW_WINDOW: Duration = Duration::from_secs(5);

/// Frame times from the Vulkan layer
struct Frames {
    /// (arrival, pid, frame time ns)
    times: VecDeque<(Instant, u32, u64)>,
    /// Any frame message ever arrived, a static game then shows 0 fps, without a source a dash
    seen: bool,
}

/// Helper Method: Shared frame times
///
/// # Returns
/// Mutex of the frame times
fn frames() -> &'static Mutex<Frames> {
    static FRAMES: OnceLock<Mutex<Frames>> = OnceLock::new();
    FRAMES.get_or_init(|| Mutex::new(Frames { times: VecDeque::new(), seen: false }))
}

/// Helper Method: Starts the reader of the layer's frame messages, once per process
fn start_frame_reader() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("perf-frames".into())
        .spawn(|| {
            let qid = unsafe { libc::msgget(crate::system::vkfps::QUEUE_KEY, libc::IPC_CREAT | 0o666) };
            if qid < 0 {
                eprintln!("[perf] no frame queue: {}", std::io::Error::last_os_error());
                return;
            }
            let mut buf = vec![0u8; std::mem::size_of::<libc::c_long>() + 64];
            // Messages still queued from an earlier game, nobody read them are not this game's frames
            let mut stale = 0;
            while unsafe { libc::msgrcv(qid, buf.as_mut_ptr() as *mut libc::c_void, 64, 0, libc::IPC_NOWAIT) } >= 0 {
                stale += 1;
            }
            if stale > 0 {
                println!("[perf] dropped {} old frame messages", stale);
            }
            loop {
                let n = unsafe { libc::msgrcv(qid, buf.as_mut_ptr() as *mut libc::c_void, 64, 0, 0) };
                if n < 0 {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
                let start = std::mem::size_of::<libc::c_long>();
                let Some((pid, ft)) = parse_frame_msg(&buf[start..start + n as usize]) else { continue };
                let now = Instant::now();
                let mut f = frames().lock().unwrap();
                f.seen = true;
                f.times.push_back((now, pid, ft));
                while f.times.front().is_some_and(|(t, _, _)| now.duration_since(*t) > LOW_WINDOW) {
                    f.times.pop_front();
                }
            }
        })
        .ok();
}

/// Helper Method: FPS and frame time of the game
///
/// # Arguments
/// * `s` - snapshot to fill
fn read_frames(s: &mut PerfSnapshot) {
    start_frame_reader();
    let f = frames().lock().unwrap();
    if !f.seen {
        return;
    }
    let now = Instant::now();
    let recent: Vec<(u32, u64)> =
        f.times.iter().filter(|(t, _, _)| now.duration_since(*t) <= Duration::from_secs(1)).map(|(_, p, v)| (*p, *v)).collect();
    let pid = busiest_pid(&recent);
    let last: Vec<u64> = recent.iter().filter(|(p, _)| Some(*p) == pid).map(|(_, v)| *v).collect();
    let window: Vec<u64> = f.times.iter().filter(|(_, p, _)| Some(*p) == pid).map(|(_, _, v)| *v).collect();
    let (fps, ft, max, low) = frame_stats(&last, &window);
    // No new frame for a second: the game shows a still picture, 0 fps
    s.fps = Some(fps.unwrap_or(0.0));
    s.frametime_ms = ft;
    s.frametime_max_ms = max;
    s.fps_low1 = low;
}

// Sampler

/// Reads CPU, GPU and battery values
#[derive(Default)]
pub struct PerfSampler {
    prev_cpu: HashMap<String, (u64, u64)>,
    prev_rapl: Option<(Instant, u64)>,
    gpu: Option<GpuSource>,
    gpu_probed: bool,
}

/// Where GPU values come from
#[derive(Clone)]
enum GpuSource {
    /// `/sys/class/drm/cardN/device` of an amdgpu card and its hwmon directory
    Amd { device: PathBuf, hwmon: Option<PathBuf> },
    Nvidia,
    /// i915 / xe: only the clock
    Intel { card: PathBuf },
}

/// Helper Method: Number from a sysfs file
///
/// # Arguments
/// * `path` - file
///
/// # Returns
/// Value, None if missing
fn read_f32(path: impl AsRef<Path>) -> Option<f32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Helper Method: Trimmed text of a file
///
/// # Arguments
/// * `path` - file
///
/// # Returns
/// Text, None if missing
fn read_str(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

impl PerfSampler {
    /// Current values
    ///
    /// # Returns
    /// PerfSnapshot
    pub fn sample(&mut self) -> PerfSnapshot {
        let mut s = PerfSnapshot::default();
        read_frames(&mut s);
        self.read_cpu(&mut s);
        self.read_gpu(&mut s);
        let (ru, rt, su, st) = parse_meminfo(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default());
        s.ram_used_mb = ru;
        s.ram_total_mb = rt;
        s.swap_used_mb = su;
        s.swap_total_mb = st;
        read_battery(&mut s);
        s
    }

    /// Helper Method: CPU load per core and temperature
    ///
    /// # Arguments
    /// * `s` - snapshot to fill
    fn read_cpu(&mut self, s: &mut PerfSnapshot) {
        let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
        let mut cores: Vec<(usize, f32)> = Vec::new();
        for line in stat.lines().take_while(|l| l.starts_with("cpu")) {
            let Some((name, busy, total)) = parse_cpu_line(line) else { continue };
            let usage = self.prev_cpu.get(&name).and_then(|p| usage_between(*p, (busy, total)));
            self.prev_cpu.insert(name.clone(), (busy, total));
            match name.strip_prefix("cpu").and_then(|n| n.parse::<usize>().ok()) {
                Some(i) => cores.push((i, usage.unwrap_or(0.0))),
                None => s.cpu_usage = usage,
            }
        }
        cores.sort_by_key(|(i, _)| *i);
        s.cpu_cores = cores.into_iter().map(|(_, u)| u).collect();

        // Clock: average over the cores, kHz
        let freqs: Vec<f32> = (0..s.cpu_cores.len())
            .filter_map(|i| read_f32(format!("/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq")))
            .collect();
        if !freqs.is_empty() {
            s.cpu_mhz = Some(freqs.iter().sum::<f32>() / freqs.len() as f32 / 1000.0);
        }
        s.cpu_temp = cpu_temperature();

        // Package power from RAPL, mostly root-only, then no value
        if let Some(uj) = read_f32("/sys/class/powercap/intel-rapl:0/energy_uj").map(|v| v as u64) {
            let now = Instant::now();
            if let Some((t, prev)) = self.prev_rapl {
                let dt = now.duration_since(t).as_secs_f32();
                if dt > 0.05 && uj >= prev {
                    s.cpu_power_w = Some((uj - prev) as f32 / 1e6 / dt);
                }
            }
            self.prev_rapl = Some((now, uj));
        }
    }

    /// Helper Method: GPU load, memory and temperature
    ///
    /// # Arguments
    /// * `s` - snapshot to fill
    fn read_gpu(&mut self, s: &mut PerfSnapshot) {
        if !self.gpu_probed {
            self.gpu_probed = true;
            self.gpu = probe_gpu();
        }
        match self.gpu.clone() {
            Some(GpuSource::Amd { device, hwmon }) => {
                s.gpu_name = Some("AMD".to_string());
                s.gpu_usage = read_f32(device.join("gpu_busy_percent"));
                s.vram_used_mb = read_f32(device.join("mem_info_vram_used")).map(|b| b / 1048576.0);
                s.vram_total_mb = read_f32(device.join("mem_info_vram_total")).map(|b| b / 1048576.0);
                if let Some(h) = hwmon {
                    for i in 1..=4 {
                        let label = read_str(h.join(format!("temp{i}_label"))).unwrap_or_default();
                        let value = read_f32(h.join(format!("temp{i}_input"))).map(|m| m / 1000.0);
                        match label.as_str() {
                            "edge" => s.gpu_temp = value,
                            "junction" => s.gpu_hotspot = value,
                            "mem" => s.gpu_mem_temp = value,
                            _ => {}
                        }
                    }
                    s.gpu_power_w = read_f32(h.join("power1_average"))
                        .or_else(|| read_f32(h.join("power1_input")))
                        .map(|uw| uw / 1e6);
                    s.gpu_mhz = read_f32(h.join("freq1_input")).map(|hz| hz / 1e6);
                    s.gpu_mem_mhz = read_f32(h.join("freq2_input")).map(|hz| hz / 1e6);
                    s.gpu_fan_rpm = read_f32(h.join("fan1_input"));
                }
            }
            Some(GpuSource::Nvidia) => {
                let out = crate::system::host_env::command("nvidia-smi")
                    .args([
                        "--query-gpu=name,utilization.gpu,temperature.gpu,clocks.gr,clocks.mem,power.draw,fan.speed,memory.used,memory.total",
                        "--format=csv,noheader,nounits",
                    ])
                    .output();
                if let Some(v) = out.ok().and_then(|o| parse_nvidia_smi(&String::from_utf8_lossy(&o.stdout))) {
                    s.gpu_name = Some(v.name);
                    s.gpu_usage = v.usage;
                    s.gpu_temp = v.temp;
                    s.gpu_mhz = v.mhz;
                    s.gpu_mem_mhz = v.mem_mhz;
                    s.gpu_power_w = v.power_w;
                    s.vram_used_mb = v.vram_used_mb;
                    s.vram_total_mb = v.vram_total_mb;
                }
            }
            Some(GpuSource::Intel { card }) => {
                s.gpu_name = Some("Intel".to_string());
                s.gpu_mhz = read_f32(card.join("gt_cur_freq_mhz"))
                    .or_else(|| read_f32(card.join("device/tile0/gt0/freq0/act_freq")));
            }
            None => {}
        }
    }
}

/// Helper Method: The GPU to show: the amdgpu card with the most VRAM, else NVIDIA, driver loaded, else Intel
///
/// # Returns
/// Option<GpuSource>
fn probe_gpu() -> Option<GpuSource> {
    let mut amd: Option<(f32, PathBuf)> = None;
    let mut intel: Option<PathBuf> = None;
    let cards = std::fs::read_dir("/sys/class/drm").ok()?;
    for entry in cards.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let card = entry.path();
        let device = card.join("device");
        let driver = std::fs::read_link(device.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_default();
        match driver.as_str() {
            "amdgpu" => {
                let vram = read_f32(device.join("mem_info_vram_total")).unwrap_or(0.0);
                if amd.as_ref().map(|(v, _)| vram > *v).unwrap_or(true) {
                    amd = Some((vram, device));
                }
            }
            "i915" | "xe" => intel = intel.or(Some(card)),
            _ => {}
        }
    }
    if let Some((_, device)) = amd {
        let hwmon = std::fs::read_dir(device.join("hwmon")).ok().and_then(|mut d| d.next()).and_then(|e| e.ok()).map(|e| e.path());
        return Some(GpuSource::Amd { device, hwmon });
    }
    if Path::new("/proc/driver/nvidia/version").exists() {
        return Some(GpuSource::Nvidia);
    }
    intel.map(|card| GpuSource::Intel { card })
}

/// Helper Method: CPU temperature: k10temp, Tctl / Tdie, zenpower, coretemp, package, else the x86_pkg_temp thermal zone
///
/// # Returns
/// Option<f32>
fn cpu_temperature() -> Option<f32> {
    if let Ok(dir) = std::fs::read_dir("/sys/class/hwmon") {
        for entry in dir.flatten() {
            let h = entry.path();
            let name = read_str(h.join("name")).unwrap_or_default();
            let wanted: &[&str] = match name.as_str() {
                "k10temp" | "zenpower" => &["Tctl", "Tdie"],
                "coretemp" => &["Package id 0"],
                "cpu_thermal" => &[""],
                _ => continue,
            };
            for i in 1..=8 {
                let label = read_str(h.join(format!("temp{i}_label"))).unwrap_or_default();
                if wanted.iter().any(|w| w.is_empty() || *w == label) {
                    if let Some(v) = read_f32(h.join(format!("temp{i}_input"))) {
                        return Some(v / 1000.0);
                    }
                }
            }
        }
    }
    let zones = std::fs::read_dir("/sys/class/thermal").ok()?;
    for z in zones.flatten() {
        if read_str(z.path().join("type")).as_deref() == Some("x86_pkg_temp") {
            return read_f32(z.path().join("temp")).map(|v| v / 1000.0);
        }
    }
    None
}

/// Helper Method: Battery level and state
///
/// # Arguments
/// * `s` - snapshot to fill
fn read_battery(s: &mut PerfSnapshot) {
    let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") else { return };
    for entry in dir.flatten() {
        let p = entry.path();
        if read_str(p.join("type")).as_deref() != Some("Battery") {
            continue;
        }
        s.battery_percent = read_f32(p.join("capacity"));
        s.battery_charging = read_str(p.join("status")).map(|st| st == "Charging" || st == "Full");
        s.battery_watts = read_f32(p.join("power_now")).map(|uw| uw / 1e6).or_else(|| {
            let ua = read_f32(p.join("current_now"))?;
            let uv = read_f32(p.join("voltage_now"))?;
            Some(ua * uv / 1e12)
        });
        return;
    }
}

// Command, overlay process

/// Sampler of the app
#[derive(Default)]
pub struct PerfState(pub Mutex<PerfSampler>);

/// One sample of all values, the overlay polls it at its update interval
///
/// # Arguments
/// * `state` - tauri::State<, PerfState>
///
/// # Returns
/// Result<PerfSnapshot, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn overlay_perf_snapshot(state: tauri::State<'_, PerfState>) -> Result<PerfSnapshot, String> {
    // The sampler is not Send-bound to the async task: take the state out briefly
    let mut sampler = std::mem::take(&mut *state.0.lock().unwrap());
    let (sampler, snapshot) = tokio::task::spawn_blocking(move || {
        let s = sampler.sample();
        (sampler, s)
    })
    .await
    .map_err(|e| e.to_string())?;
    *state.0.lock().unwrap() = sampler;
    Ok(snapshot)
}

#[cfg(test)]
#[path = "../../tests/system/perf_test.rs"]
mod tests;
