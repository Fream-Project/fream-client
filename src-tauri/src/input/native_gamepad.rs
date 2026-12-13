//! Native controller input for the stream VIEWER, `input/native_gamepad.rs`
//!
//! Controllers are read directly from Linux evdev, `/dev/input/event*` instead of the browser Gamepad API
//! WebKitGTK's Gamepad API missed the triggers of a common Bluetooth controller entirely and reported extra
//! "ghost" controllers, which shifted the real one to player 3
//!
//! * Every physical controller appears exactly once, hot-plug aware, rescanned every second
//! * Stick/trigger layout is detected per device: e.g. some Bluetooth pads report the triggers as
//!   ABS_BRAKE/ABS_GAS and the right stick as ABS_Z/ABS_RZ, USB pads, xpad triggers as ABS_Z/ABS_RZ and the
//!   right stick as ABS_RX/ABS_RY
//! * Players: explicit assignments from the frontend, `slots`: controller id or `kbm` per player, every
//!   other enabled controller gets the next free player number once it is used, like on a console, no limit
//!   on the number of players
//! * Optional per-controller bindings, raw button/axis -> Fream control override the standard layout
//! * While forwarding is on, the state is sent to the host directly from here every 4 ms, no IPC roundtrip through
//!   the web view, keyboard/mouse, and "keyboard + mouse as a controller" stay in the frontend

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::os::unix::io::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, State};

use crate::multiplayer::call::CallManager;
use crate::streaming::RemoteInputPayload;

const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;

const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
// "X" in the XInput layout, xpad / hid layout
const BTN_NORTH: u16 = 0x133;
// "Y" in the XInput layout
const BTN_WEST: u16 = 0x134;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_TL2: u16 = 0x138;
const BTN_TR2: u16 = 0x139;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_GAS: u16 = 0x09;
const ABS_BRAKE: u16 = 0x0a;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

/// All Fream controls, in the frontend's naming
const CONTROLS: [&str; 25] = [
    "a", "b", "x", "y", "l1", "r1", "l2", "r2", "back", "start", "guide", "l3", "r3", "dpadUp", "dpadDown",
    "dpadLeft", "dpadRight", "lsUp", "lsDown", "lsLeft", "lsRight", "rsUp", "rsDown", "rsLeft", "rsRight",
];

/// Wire format button bits, see `VirtualInputDevice::apply_input` on the host
const BUTTON_BITS: [(&str, u32); 15] = [
    ("a", 0),
    ("b", 1),
    ("x", 2),
    ("y", 3),
    ("l1", 4),
    ("r1", 5),
    ("back", 8),
    ("start", 9),
    ("l3", 10),
    ("r3", 11),
    ("dpadUp", 12),
    ("dpadDown", 13),
    ("dpadLeft", 14),
    ("dpadRight", 15),
    ("guide", 16),
];

/// Range of an axis
#[derive(Clone, Copy, Debug)]
struct AbsInfo {
    value: i32,
    min: i32,
    max: i32,
}

/// Axis codes of a pad
#[derive(Clone, Debug)]
struct Layout {
    right_x: u16,
    right_y: u16,
    left_trigger: Option<u16>,
    right_trigger: Option<u16>,
}

/// Pad with its axes and pressed buttons
struct Device {
    id: String,
    name: String,
    keys: HashSet<u16>,
    abs: HashMap<u16, AbsInfo>,
    layout: Layout,
    /// Normalized axis values when the device was opened, activity detection
    baseline: HashMap<u16, f32>,
    /// Set, with a sequence number the first time the controller is used -> automatic player order
    activity_seq: Option<u64>,
    /// File descriptor of the event device, open while the device is in the list, see `set_exclusive`
    fd: i32,
}

impl Device {
    /// Helper Method: Axis is a trigger
    ///
    /// # Arguments
    /// * `code` - axis code
    ///
    /// # Returns
    /// true for triggers
    fn is_trigger_axis(&self, code: u16) -> bool {
        Some(code) == self.layout.left_trigger || Some(code) == self.layout.right_trigger
    }

    /// Helper Method: Sticks/hats: -1..1, centered, triggers: 0..1
    ///
    /// # Arguments
    /// * `code` - u16
    ///
    /// # Returns
    /// f32
    fn axis(&self, code: u16) -> f32 {
        let Some(info) = self.abs.get(&code) else { return 0.0 };
        let range = (info.max - info.min) as f32;
        if range <= 0.0 {
            return 0.0;
        }
        if self.is_trigger_axis(code) {
            ((info.value - info.min) as f32 / range).clamp(0.0, 1.0)
        } else {
            let center = (info.max + info.min) as f32 / 2.0;
            ((info.value as f32 - center) / (range / 2.0)).clamp(-1.0, 1.0)
        }
    }

    /// Helper Method: Button value
    ///
    /// # Arguments
    /// * `code` - button code
    ///
    /// # Returns
    /// 1.0 pressed, else 0.0
    fn key(&self, code: u16) -> f32 {
        if self.keys.contains(&code) { 1.0 } else { 0.0 }
    }

    /// Helper Method: Standard, XInput layout value of a Fream control
    ///
    /// # Arguments
    /// * `control` - &str
    ///
    /// # Returns
    /// f32
    fn standard_control(&self, control: &str) -> f32 {
        let pos = |v: f32| v.max(0.0);
        let neg = |v: f32| (-v).max(0.0);
        let trigger = |axis: Option<u16>, btn: u16| -> f32 {
            let a = axis.map(|c| self.axis(c)).unwrap_or(0.0);
            a.max(self.key(btn))
        };
        match control {
            "a" => self.key(BTN_SOUTH),
            "b" => self.key(BTN_EAST),
            "x" => self.key(BTN_NORTH),
            "y" => self.key(BTN_WEST),
            "l1" => self.key(BTN_TL),
            "r1" => self.key(BTN_TR),
            "l2" => trigger(self.layout.left_trigger, BTN_TL2),
            "r2" => trigger(self.layout.right_trigger, BTN_TR2),
            "back" => self.key(BTN_SELECT),
            "start" => self.key(BTN_START),
            "guide" => self.key(BTN_MODE),
            "l3" => self.key(BTN_THUMBL),
            "r3" => self.key(BTN_THUMBR),
            "dpadUp" => self.key(BTN_DPAD_UP).max(if self.axis(ABS_HAT0Y) < -0.5 { 1.0 } else { 0.0 }),
            "dpadDown" => self.key(BTN_DPAD_DOWN).max(if self.axis(ABS_HAT0Y) > 0.5 { 1.0 } else { 0.0 }),
            "dpadLeft" => self.key(BTN_DPAD_LEFT).max(if self.axis(ABS_HAT0X) < -0.5 { 1.0 } else { 0.0 }),
            "dpadRight" => self.key(BTN_DPAD_RIGHT).max(if self.axis(ABS_HAT0X) > 0.5 { 1.0 } else { 0.0 }),
            "lsLeft" => neg(self.axis(ABS_X)),
            "lsRight" => pos(self.axis(ABS_X)),
            "lsUp" => neg(self.axis(ABS_Y)),
            "lsDown" => pos(self.axis(ABS_Y)),
            "rsLeft" => neg(self.axis(self.layout.right_x)),
            "rsRight" => pos(self.axis(self.layout.right_x)),
            "rsUp" => neg(self.axis(self.layout.right_y)),
            "rsDown" => pos(self.axis(self.layout.right_y)),
            _ => 0.0,
        }
    }

    /// Helper Method: Value of a mapped source
    ///
    /// # Arguments
    /// * `src` - button or axis
    ///
    /// # Returns
    /// Value 0.0 to 1.0 or -1.0 to 1.0
    fn source_value(&self, src: &NativeSource) -> f32 {
        match src {
            NativeSource::Button { code } => self.key(*code),
            NativeSource::Axis { code, dir } => (self.axis(*code) * (*dir as f32)).max(0.0),
        }
    }

    /// Helper Method: Value per control, mapping overrides applied
    ///
    /// # Arguments
    /// * `overrides` - mapping of the user, None for default
    ///
    /// # Returns
    /// Map control to value
    fn controls(&self, overrides: Option<&HashMap<String, Option<NativeSource>>>) -> HashMap<String, f32> {
        CONTROLS
            .iter()
            .map(|c| {
                let v = match overrides.and_then(|o| o.get(*c)) {
                    Some(Some(src)) => self.source_value(src),
                    // explicitly unbound
                    Some(None) => 0.0,
                    None => self.standard_control(c),
                };
                (c.to_string(), v.clamp(0.0, 1.0))
            })
            .collect()
    }
}

/// Button or axis a control is mapped to
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NativeSource {
    Button { code: u16 },
    Axis { code: u16, dir: i8 },
}

/// Which pad plays which player and the mapping
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativePadConfig {
    /// Index = player - 1. Value: controller id, `kbm`, keyboard + mouse, handled by the frontend or "", free
    #[serde(default)]
    pub slots: Vec<String>,
    /// Controller ids that are never forwarded
    #[serde(default)]
    pub disabled: Vec<String>,
    /// Per controller id: Fream control -> source, `null` = unbound. Missing controls use the standard layout
    #[serde(default)]
    pub bindings: HashMap<String, HashMap<String, Option<NativeSource>>>,
    #[serde(default = "default_deadzone")]
    pub deadzone: f32,
}

/// Helper Method: Serde default dead zone
///
/// # Returns
/// 0.15
fn default_deadzone() -> f32 {
    0.15
}

/// Axis value for the mapping UI
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeAxisSnapshot {
    pub code: u16,
    pub value: f32,
}

/// Pad state for the mapping UI
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativePadSnapshot {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub active: bool,
    /// 0-based player index this controller is forwarded as, None = not forwarded right now
    pub player: Option<u32>,
    pub pressed: Vec<u16>,
    pub axes: Vec<NativeAxisSnapshot>,
    /// Current value, 0..1 of every Fream control with this controller's bindings applied
    pub controls: HashMap<String, f32>,
}

/// Pads, config and forwarding of the app
struct Manager_ {
    devices: Arc<Mutex<HashMap<String, Device>>>,
    config: Arc<Mutex<NativePadConfig>>,
    /// (app, target peer) while forwarding is on
    forwarding: Arc<Mutex<Option<(AppHandle, String)>>>,
    activity_counter: Arc<AtomicU64>,
}

static MANAGER: OnceLock<Manager_> = OnceLock::new();

/// Helper Method: Pad manager, started on first use
///
/// # Returns
/// Manager_
fn manager() -> &'static Manager_ {
    MANAGER.get_or_init(|| {
        let m = Manager_ {
            devices: Arc::new(Mutex::new(HashMap::new())),
            config: Arc::new(Mutex::new(NativePadConfig { deadzone: default_deadzone(), ..Default::default() })),
            forwarding: Arc::new(Mutex::new(None)),
            activity_counter: Arc::new(AtomicU64::new(1)),
        };
        spawn_scanner(m.devices.clone(), m.activity_counter.clone());
        spawn_forwarder(m.devices.clone(), m.config.clone(), m.forwarding.clone());
        m
    })
}

// Device discovery & reading

/// Helper Method: Bit set in a sysfs capability file
///
/// # Arguments
/// * `path` - capability file
/// * `bit` - bit number
///
/// # Returns
/// true if set
fn caps_bit(path: &std::path::Path, bit: u16) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else { return false };
    let words: Vec<&str> = text.split_whitespace().collect();
    let idx = (bit / 64) as usize;
    if idx >= words.len() {
        return false;
    }
    u64::from_str_radix(words[words.len() - 1 - idx], 16)
        .map(|w| (w >> (bit % 64)) & 1 == 1)
        .unwrap_or(false)
}

/// Helper Method: Trimmed text of a file
///
/// # Arguments
/// * `path` - file
///
/// # Returns
/// Text, empty if missing
fn read_trim(path: std::path::PathBuf) -> String {
    std::fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Helper Method: Range of an axis with EVIOCGABS
///
/// # Arguments
/// * `fd` - device file
/// * `code` - axis code
///
/// # Returns
/// AbsInfo, None if it fails
fn query_absinfo(fd: i32, code: u16) -> Option<AbsInfo> {
    /// Kernel input_absinfo
    #[repr(C)]
    #[derive(Default)]
    struct InputAbsinfo {
        value: i32,
        minimum: i32,
        maximum: i32,
        fuzz: i32,
        flat: i32,
        resolution: i32,
    }
    let mut info = InputAbsinfo::default();
    // EVIOCGABS(code) = _IOR('E', 0x40 + code, struct input_absinfo)
    let req: libc::c_ulong = (2 << 30) | ((std::mem::size_of::<InputAbsinfo>() as libc::c_ulong) << 16)
        | ((b'E' as libc::c_ulong) << 8)
        | (0x40 + code as libc::c_ulong);
    let rc = unsafe { libc::ioctl(fd, req as _, &mut info as *mut InputAbsinfo) };
    (rc >= 0).then_some(AbsInfo { value: info.value, min: info.minimum, max: info.maximum })
}

/// Controllers are grabbed: only Fream reads them, see `set_exclusive`
static EXCLUSIVE: AtomicBool = AtomicBool::new(false);

/// Helper Method: Grabs or releases an event device with EVIOCGRAB
///
/// # Arguments
/// * `fd` - device file
/// * `on` - true grabs, false releases
fn grab(fd: i32, on: bool) {
    // EVIOCGRAB = _IOW('E', 0x90, int)
    let req: libc::c_ulong = (1 << 30) | ((std::mem::size_of::<libc::c_int>() as libc::c_ulong) << 16)
        | ((b'E' as libc::c_ulong) << 8)
        | 0x90;
    let rc = unsafe { libc::ioctl(fd, req as _, if on { 1 as libc::c_int } else { 0 }) };
    if rc < 0 && on {
        eprintln!("[NATIVE-PAD] could not grab a controller: {}", std::io::Error::last_os_error());
    }
}

/// Only Fream reads the controllers, the in-game overlay is open: other programs reading the event devices, the
/// game, get nothing until it is released. Programs reading the controller's raw HID device are not affected
///
/// # Arguments
/// * `on` - true grabs every controller and the ones connected later, false releases them
pub(crate) fn set_exclusive(on: bool) {
    // Called every few milliseconds by the overlay watcher: no lock while nothing changes
    if EXCLUSIVE.load(Ordering::Relaxed) == on {
        return;
    }
    let Some(m) = MANAGER.get() else {
        EXCLUSIVE.store(on, Ordering::Relaxed);
        return;
    };
    // The lock keeps every listed device open, a reader removes its device before its file is closed, and the
    // scanner reads the flag under it
    let Ok(devs) = m.devices.lock() else { return };
    if EXCLUSIVE.swap(on, Ordering::Relaxed) == on {
        return;
    }
    for dev in devs.values() {
        grab(dev.fd, on);
    }
}

/// Helper Method: Scans for new pads every few seconds
///
/// # Arguments
/// * `devices` - known pads
/// * `counter` - change counter for the UI
fn spawn_scanner(devices: Arc<Mutex<HashMap<String, Device>>>, counter: Arc<AtomicU64>) {
    std::thread::Builder::new()
        .name("native-pad-scan".into())
        .spawn(move || {
            let open_nodes: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
            let mut denied_logged: HashSet<String> = HashSet::new();
            loop {
                if let Ok(entries) = std::fs::read_dir("/sys/class/input") {
                    for entry in entries.flatten() {
                        let node_name = entry.file_name().to_string_lossy().to_string();
                        if !node_name.starts_with("event") {
                            continue;
                        }
                        let node = format!("/dev/input/{}", node_name);
                        if open_nodes.lock().map(|s| s.contains(&node)).unwrap_or(true) {
                            continue;
                        }
                        let dev_dir = entry.path().join("device");
                        if !caps_bit(&dev_dir.join("capabilities/key"), BTN_SOUTH)
                            || !caps_bit(&dev_dir.join("capabilities/abs"), ABS_X)
                        {
                            continue;
                        }
                        let name = read_trim(dev_dir.join("name"));
                        // Fream's own virtual controllers, Remote Play host on the same machine
                        if name.starts_with("Microsoft X-Box 360 pad (") || name.contains("Fream Virtual") {
                            continue;
                        }
                        let file = match File::open(&node) {
                            Ok(f) => f,
                            Err(e) => {
                                if denied_logged.insert(node.clone()) {
                                    eprintln!("[NATIVE-PAD] cannot open {} ({}): {}", node, name, e);
                                }
                                continue;
                            }
                        };
                        let uniq = read_trim(dev_dir.join("uniq"));
                        let phys = read_trim(dev_dir.join("phys"));
                        let id = format!(
                            "{}#{}",
                            name,
                            if !uniq.is_empty() { uniq } else if !phys.is_empty() { phys } else { node.clone() }
                        );

                        let fd = file.as_raw_fd();
                        let mut abs = HashMap::new();
                        for code in [ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ, ABS_GAS, ABS_BRAKE, ABS_HAT0X, ABS_HAT0Y] {
                            if caps_bit(&dev_dir.join("capabilities/abs"), code) {
                                if let Some(info) = query_absinfo(fd, code) {
                                    abs.insert(code, info);
                                }
                            }
                        }
                        let has = |c: u16| abs.contains_key(&c);
                        let layout = if has(ABS_RX) && has(ABS_RY) {
                            // xpad-style: right stick RX/RY, triggers Z/RZ, or gas/brake
                            Layout {
                                right_x: ABS_RX,
                                right_y: ABS_RY,
                                left_trigger: if has(ABS_Z) { Some(ABS_Z) } else if has(ABS_BRAKE) { Some(ABS_BRAKE) } else { None },
                                right_trigger: if has(ABS_RZ) { Some(ABS_RZ) } else if has(ABS_GAS) { Some(ABS_GAS) } else { None },
                            }
                        } else {
                            // HID-style, e.g. some Bluetooth pads: right stick Z/RZ, triggers brake/gas
                            Layout {
                                right_x: ABS_Z,
                                right_y: ABS_RZ,
                                left_trigger: has(ABS_BRAKE).then_some(ABS_BRAKE),
                                right_trigger: has(ABS_GAS).then_some(ABS_GAS),
                            }
                        };
                        let mut device = Device {
                            id: id.clone(),
                            name: name.clone(),
                            keys: HashSet::new(),
                            abs,
                            layout: layout.clone(),
                            baseline: HashMap::new(),
                            activity_seq: None,
                            fd,
                        };
                        device.baseline = device.abs.keys().map(|c| (*c, device.axis(*c))).collect();
                        println!("[NATIVE-PAD] connected '{}' ({}) layout={:?}", name, node, layout);

                        if let Ok(mut devs) = devices.lock() {
                            // Under the lock: `set_exclusive` cannot change in between
                            if EXCLUSIVE.load(Ordering::Relaxed) {
                                grab(fd, true);
                            }
                            devs.insert(id.clone(), device);
                        }
                        if let Ok(mut s) = open_nodes.lock() {
                            s.insert(node.clone());
                        }
                        spawn_reader(file, node, id, devices.clone(), open_nodes.clone(), counter.clone());
                    }
                }
                std::thread::sleep(Duration::from_millis(1000));
            }
        })
        .ok();
}

/// Helper Method: Reads events of one pad until it is gone
///
/// # Arguments
/// * `file` - event device
/// * `node` - device path
/// * `id` - pad id
/// * `devices` - known pads
/// * `open_nodes` - open device paths
/// * `counter` - change counter for the UI
fn spawn_reader(
    mut file: File,
    node: String,
    id: String,
    devices: Arc<Mutex<HashMap<String, Device>>>,
    open_nodes: Arc<Mutex<HashSet<String>>>,
    counter: Arc<AtomicU64>,
) {
    std::thread::Builder::new()
        .name("native-pad-read".into())
        .spawn(move || {
            // struct input_event on 64-bit Linux: timeval, 16 + type u16 + code u16 + value i32 = 24 bytes
            const EV_SIZE: usize = 24;
            let mut buf = [0u8; EV_SIZE * 64];
            loop {
                let n = match file.read(&mut buf) {
                    Ok(n) if n >= EV_SIZE => n,
                    // unplugged
                    _ => break,
                };
                let Ok(mut devs) = devices.lock() else { break };
                let Some(dev) = devs.get_mut(&id) else { break };
                for ev in buf[..n - n % EV_SIZE].chunks_exact(EV_SIZE) {
                    let ty = u16::from_ne_bytes([ev[16], ev[17]]);
                    let code = u16::from_ne_bytes([ev[18], ev[19]]);
                    let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                    match ty {
                        EV_KEY => {
                            if value != 0 {
                                dev.keys.insert(code);
                                if value == 1 && dev.activity_seq.is_none() {
                                    dev.activity_seq = Some(counter.fetch_add(1, Ordering::Relaxed));
                                }
                            } else {
                                dev.keys.remove(&code);
                            }
                        }
                        EV_ABS => {
                            if let Some(info) = dev.abs.get_mut(&code) {
                                info.value = value;
                            }
                            if dev.activity_seq.is_none() {
                                let moved = (dev.axis(code) - dev.baseline.get(&code).copied().unwrap_or(0.0)).abs();
                                if moved > 0.5 {
                                    dev.activity_seq = Some(counter.fetch_add(1, Ordering::Relaxed));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            println!("[NATIVE-PAD] disconnected {} ({})", id, node);
            if let Ok(mut devs) = devices.lock() {
                devs.remove(&id);
            }
            if let Ok(mut s) = open_nodes.lock() {
                s.remove(&node);
            }
        })
        .ok();
}

// Players & forwarding

/// Helper Method: Controller id -> 0-based player index
///
/// # Arguments
/// * `devs` - &HashMap<String, Device>
/// * `cfg` - &NativePadConfig
///
/// # Returns
/// HashMap<String, u32>
fn resolve_players(devs: &HashMap<String, Device>, cfg: &NativePadConfig) -> HashMap<String, u32> {
    let mut out: HashMap<String, u32> = HashMap::new();
    let mut taken: HashSet<u32> = HashSet::new();
    let enabled = |id: &str| !cfg.disabled.iter().any(|d| d == id);
    for (i, slot) in cfg.slots.iter().enumerate() {
        if slot == "kbm" {
            taken.insert(i as u32);
        } else if !slot.is_empty() && devs.contains_key(slot) && enabled(slot) {
            taken.insert(i as u32);
            out.insert(slot.clone(), i as u32);
        }
    }
    let mut auto: Vec<&Device> = devs
        .values()
        .filter(|d| !out.contains_key(&d.id) && enabled(&d.id) && d.activity_seq.is_some())
        // explicitly assigned, but slot taken -> not auto
        .filter(|d| !cfg.slots.iter().any(|s| s == &d.id))
        .collect();
    auto.sort_by_key(|d| d.activity_seq);
    let mut next = 0u32;
    for d in auto {
        while taken.contains(&next) {
            next += 1;
        }
        taken.insert(next);
        out.insert(d.id.clone(), next);
    }
    out
}

/// Helper Method: Pad state for the host
///
/// # Arguments
/// * `controls` - value per control
/// * `deadzone` - dead zone of the sticks
///
/// # Returns
/// RemoteInputPayload
fn build_payload(controls: &HashMap<String, f32>, deadzone: f32) -> RemoteInputPayload {
    let c = |k: &str| controls.get(k).copied().unwrap_or(0.0);
    let mut buttons = 0u32;
    for (name, bit) in BUTTON_BITS {
        if c(name) >= 0.5 {
            buttons |= 1 << bit;
        }
    }
    let dz = deadzone.clamp(0.0, 0.9);
    let stick = |v: f32| {
        let a = v.abs();
        if a <= dz {
            0.0
        } else {
            let s = v.signum() * (a - dz) / (1.0 - dz);
            (s * 10000.0).round() / 10000.0
        }
    };
    let trig = |v: f32| if v < 0.02 { 0.0 } else { (v * 10000.0).round() / 10000.0 };
    RemoteInputPayload {
        buttons,
        lx: stick(c("lsRight") - c("lsLeft")),
        ly: stick(c("lsDown") - c("lsUp")),
        rx: stick(c("rsRight") - c("rsLeft")),
        ry: stick(c("rsDown") - c("rsUp")),
        lt: trig(c("l2")),
        rt: trig(c("r2")),
        ..Default::default()
    }
}

/// Helper Method: Sends the pads to the host while remote play runs
///
/// # Arguments
/// * `devices` - known pads
/// * `config` - pad config
/// * `forwarding` - app and host while active
fn spawn_forwarder(
    devices: Arc<Mutex<HashMap<String, Device>>>,
    config: Arc<Mutex<NativePadConfig>>,
    forwarding: Arc<Mutex<Option<(AppHandle, String)>>>,
) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(4));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Last sent per player: (packet, time), used for change detection, keep-alive and release
        let mut sent: HashMap<u32, ([u8; 28], Instant)> = HashMap::new();
        let mut last_target: Option<(AppHandle, String)> = None;
        // Diagnostics: last logged controller -> player assignment
        let mut last_assignment: Option<Vec<(String, u32)>> = None;
        loop {
            tick.tick().await;
            let target = forwarding.lock().ok().and_then(|g| g.clone());
            let target_changed = target.as_ref().map(|(_, t)| t) != last_target.as_ref().map(|(_, t)| t);
            if target_changed {
                match &target {
                    Some((_, peer)) => rp_log!("[RP-INPUT] controller forwarding to {} started", peer),
                    None => rp_log!("[RP-INPUT] controller forwarding stopped"),
                }
                last_assignment = None;
            }

            // Forwarding stopped or target changed: release everything we pressed on the old target
            if let Some((app, old)) = &last_target {
                if target.as_ref().map(|(_, t)| t != old).unwrap_or(true) && !sent.is_empty() {
                    let neutral = RemoteInputPayload::default().to_compact_binary();
                    let mgr = app.state::<CallManager>().stream_manager();
                    for player in sent.keys() {
                        mgr.send_compact_input_bytes(old, *player as u8, &neutral).await;
                    }
                    sent.clear();
                }
            }
            last_target = target.clone();
            let Some((app, peer)) = target else { continue };

            let packets: Vec<(u32, [u8; 28])> = {
                let (Ok(devs), Ok(cfg)) = (devices.lock(), config.lock()) else { continue };
                let players = resolve_players(&devs, &cfg);
                let mut assignment: Vec<(String, u32)> = players.iter().map(|(id, p)| (id.clone(), *p)).collect();
                assignment.push((format!("devices:{}", devs.len()), u32::MAX));
                assignment.sort();
                if last_assignment.as_ref() != Some(&assignment) {
                    rp_log!("[RP-INPUT] controllers -> host: {}", describe_assignment(&devs, &cfg, &players));
                    last_assignment = Some(assignment);
                }
                players
                    .iter()
                    .filter_map(|(id, player)| {
                        let dev = devs.get(id)?;
                        let controls = dev.controls(cfg.bindings.get(id));
                        Some((*player, build_payload(&controls, cfg.deadzone).to_compact_binary()))
                    })
                    .collect()
            };

            let mgr = app.state::<CallManager>().stream_manager();
            let now = Instant::now();
            let active: HashSet<u32> = packets.iter().map(|(p, _)| *p).collect();
            for (player, bytes) in packets {
                let due = match sent.get(&player) {
                    Some((last, at)) => *last != bytes || now.duration_since(*at) >= Duration::from_millis(50),
                    None => true,
                };
                if due {
                    mgr.send_compact_input_bytes(&peer, player as u8, &bytes).await;
                    sent.insert(player, (bytes, now));
                }
            }
            // Players whose controller went away, unplugged, disabled, reassigned: release once
            let gone: Vec<u32> = sent.keys().copied().filter(|p| !active.contains(p)).collect();
            if !gone.is_empty() {
                let neutral = RemoteInputPayload::default().to_compact_binary();
                for player in gone {
                    mgr.send_compact_input_bytes(&peer, player as u8, &neutral).await;
                    sent.remove(&player);
                }
            }
        }
    });
}

/// Helper Method: One line for the session log: every controller and its player, or why it is not forwarded
///
/// # Arguments
/// * `devs` - &HashMap<String, Device>
/// * `cfg` - &NativePadConfig
/// * `players` - &HashMap<String, u32>
///
/// # Returns
/// String
fn describe_assignment(devs: &HashMap<String, Device>, cfg: &NativePadConfig, players: &HashMap<String, u32>) -> String {
    if devs.is_empty() {
        return format!("no controller found (slots={:?})", cfg.slots);
    }
    let mut parts: Vec<String> = devs
        .values()
        .map(|d| {
            let state = match players.get(&d.id) {
                Some(p) => format!("player {}", p + 1),
                None if cfg.disabled.iter().any(|x| x == &d.id) => "not forwarded: disabled in the settings".to_string(),
                None if cfg.slots.iter().any(|s| s == &d.id) => "not forwarded: its player slot is taken".to_string(),
                None => "not forwarded yet: waits for the first button press".to_string(),
            };
            format!("'{}' ({}) = {}", d.name, d.id, state)
        })
        .collect();
    parts.sort();
    format!("{} | slots={:?}", parts.join("; "), cfg.slots)
}

// Tauri commands

/// Pads with their values for the UI
///
/// # Returns
/// List of pads
#[tauri::command]
pub fn native_pads_snapshot() -> Vec<NativePadSnapshot> {
    let m = manager();
    let (Ok(devs), Ok(cfg)) = (m.devices.lock(), m.config.lock()) else { return Vec::new() };
    let players = resolve_players(&devs, &cfg);
    let mut list: Vec<NativePadSnapshot> = devs
        .values()
        .map(|d| {
            let mut pressed: Vec<u16> = d.keys.iter().copied().collect();
            pressed.sort_unstable();
            let mut axes: Vec<NativeAxisSnapshot> =
                d.abs.keys().map(|c| NativeAxisSnapshot { code: *c, value: d.axis(*c) }).collect();
            axes.sort_by_key(|a| a.code);
            NativePadSnapshot {
                id: d.id.clone(),
                name: d.name.clone(),
                enabled: !cfg.disabled.iter().any(|x| x == &d.id),
                active: d.activity_seq.is_some(),
                player: players.get(&d.id).copied(),
                pressed,
                axes,
                controls: d.controls(cfg.bindings.get(&d.id)),
            }
        })
        .collect();
    list.sort_by(|a, b| a.player.unwrap_or(u32::MAX).cmp(&b.player.unwrap_or(u32::MAX)).then(a.name.cmp(&b.name)));
    list
}

/// Controller navigation of Fream's windows, `ui_nav`: every control's value, the maximum over all enabled
/// controllers, bindings applied. `None` while forwarding to a stream, the controllers belong to the game or
/// without controllers
///
/// # Returns
/// Option<HashMap<String, f32>>
pub(crate) fn merged_ui_controls() -> Option<HashMap<String, f32>> {
    let m = manager();
    if m.forwarding.lock().map(|f| f.is_some()).unwrap_or(true) {
        return None;
    }
    let (Ok(devs), Ok(cfg)) = (m.devices.lock(), m.config.lock()) else { return None };
    let mut merged: HashMap<String, f32> = HashMap::new();
    // Only controllers used since they were opened: a Bluetooth controller reported its sticks as 0, = fully left/up
    // on a 0..65535 axis until its first report, measured 2026-11-13: endless "up"/"left" moves
    let used = |d: &&Device| d.activity_seq.is_some() && !cfg.disabled.iter().any(|x| x == &d.id);
    for dev in devs.values().filter(used) {
        for (control, value) in dev.controls(cfg.bindings.get(&dev.id)) {
            let slot = merged.entry(control).or_insert(0.0);
            *slot = slot.max(value);
        }
    }
    (!merged.is_empty()).then_some(merged)
}

/// Sets player slots and mapping
///
/// # Arguments
/// * `config` - new config
#[tauri::command]
pub fn native_pads_set_config(config: NativePadConfig) {
    if let Ok(mut c) = manager().config.lock() {
        *c = config;
    }
}

/// Starts, target = the streaming peer or stops, `None` forwarding the controllers to the host
///
/// # Arguments
/// * `app` - AppHandle
/// * `target_user_id` - Option<String>
#[tauri::command]
pub fn native_pads_set_forwarding(app: AppHandle, target_user_id: Option<String>, _state: State<'_, CallManager>) {
    if let Ok(mut f) = manager().forwarding.lock() {
        *f = target_user_id.filter(|t| !t.is_empty()).map(|t| (app, t));
    }
}


