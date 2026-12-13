//! Wi-Fi low-latency mode and Wi-Fi status for Remote Play, `wifi_tuning.rs`
//!
//! Background, measured with real sessions: latency spikes every few minutes were caused by periodic Wi-Fi
//! background scans, for the duration of a Remote Play session we therefore, on BOTH devices:
//!
//! * lock the active Wi-Fi connection to the current access point BSSID, NetworkManager then runs no
//!   periodic scans and sets no wpa_supplicant `bgscan`
//! * disable Wi-Fi power saving, `802-11-wireless.powersave = disable`
//!
//! The band is never changed: whoever wants 5 GHz only sets that in their own Wi-Fi settings, on 2.4 GHz
//! usually only 15 to 40 Mbit/s, the stream viewer just shows a warning
//!
//! The changed profile is applied with `nmcli device reapply`, no disconnect, only if NetworkManager refuses
//! that, the connection is re-activated once, short reconnect, done BEFORE the P2P tunnel is set up, the
//! same at session end. The profile is only changed in memory, `nmcli connection modify --temporary`, the
//! original values are persisted in `~/.config/fream/remote_play_wifi_restore.json` so a crash is repaired
//! on the next app start
//!
//! Fallbacks during the session: when the Wi-Fi stays disconnected (e.g. the 5 GHz AP vanished because of
//! a DFS radar event) or the signal stays very weak, user walked away, the lock is released so the device
//! can roam to any access point / band again
//!
//! Portability: changing the connection requires NetworkManager, `nmcli` and polkit permission to modify
//! connections, without them nothing is changed, the reason is logged and the UI only shows the band /
//! signal warning. The live status, [`get_remote_play_wifi_status`] needs no external tools at all: it
//! reads the frequency via nl80211, kernel netlink and the signal from `/proc/net/wireless`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long the Wi-Fi may be not-connected during a session before the fallback restores roaming
const DISCONNECT_FALLBACK_AFTER: Duration = Duration::from_secs(5);
/// Signal below which, for [`WEAK_FALLBACK_AFTER`] the lock is released so the device may roam
const WEAK_SIGNAL_RELEASE_DBM: i32 = -80;
const WEAK_FALLBACK_AFTER: Duration = Duration::from_secs(10);
/// Signal below which the UI warns about a weak Wi-Fi link
const WEAK_SIGNAL_WARN_DBM: i32 = -75;
const MONITOR_POLL: Duration = Duration::from_secs(1);
/// Upper bound for one `nmcli connection up`, association + DHCP
const ACTIVATION_TIMEOUT_SECS: &str = "20";


// Optimisation state shown in the UI

/// What the low-latency mode is currently doing, `optimization` in [`WifiStatus`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Optimization {
    /// No session yet / session ended
    Off,
    /// BSSID locked, power save off
    Active,
    /// Lock released by a fallback, disconnect / weak signal, the device may roam
    Released,
    /// The device has no connected Wi-Fi, wired, or not connected
    NotWifi,
    /// `nmcli` is not installed, only NetworkManager is supported for changing the connection
    NoNetworkManager,
    /// NetworkManager refused the change, polkit: the user can allow it once
    NotAuthorized,
    /// Anything else went wrong, see log
    Failed,
}

impl Optimization {
    /// Helper Method: Name for the UI
    ///
    /// # Returns
    /// Name of the state
    fn as_str(self) -> &'static str {
        match self {
            Optimization::Off => "off",
            Optimization::Active => "active",
            Optimization::Released => "released",
            Optimization::NotWifi => "not_wifi",
            Optimization::NoNetworkManager => "no_network_manager",
            Optimization::NotAuthorized => "not_authorized",
            Optimization::Failed => "failed",
        }
    }
}

static OPTIMIZATION: Mutex<Optimization> = Mutex::new(Optimization::Off);
/// Last band reported by [`get_remote_play_wifi_status`] (for logging band changes once)
static LAST_BAND: Mutex<Option<&'static str>> = Mutex::new(None);

/// Helper Method: Stores the state for the UI
///
/// # Arguments
/// * `o` - state
fn set_optimization(o: Optimization) {
    *OPTIMIZATION.lock().unwrap() = o;
}

// External tools

/// Helper Method: A command for a system tool: fixed locale, parsable output, no stdin, and without the AppImage's
/// library environment, see `system::host_env`
///
/// # Arguments
/// * `program` - &str
///
/// # Returns
/// Command
fn sys_command(program: &str) -> Command {
    let mut cmd = crate::system::host_env::command(program);
    cmd.env("LC_ALL", "C").stdin(Stdio::null());
    cmd
}

/// Why a nmcli call failed
#[derive(Debug)]
enum NmError {
    /// `nmcli` could not be started, not installed
    Missing(String),
    /// `nmcli` ran but failed
    Failed { code: Option<i32>, stdout: String, stderr: String },
}

impl NmError {
    /// Helper Method: polkit refused
    ///
    /// # Returns
    /// true if not authorized
    fn not_authorized(&self) -> bool {
        match self {
            NmError::Failed { stderr, stdout, .. } => {
                let s = format!("{} {}", stderr, stdout).to_ascii_lowercase();
                s.contains("not authorized") || s.contains("insufficient privileges")
            }
            NmError::Missing(_) => false,
        }
    }

    /// Helper Method: State shown for this error
    ///
    /// # Returns
    /// Optimization
    fn optimization(&self) -> Optimization {
        match self {
            NmError::Missing(_) => Optimization::NoNetworkManager,
            e if e.not_authorized() => Optimization::NotAuthorized,
            _ => Optimization::Failed,
        }
    }
}

impl std::fmt::Display for NmError {
    /// Readable text of the error
    ///
    /// # Arguments
    /// * `f` - formatter
    ///
    /// # Returns
    /// fmt::Result
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NmError::Missing(e) => write!(f, "nmcli not available ({})", e),
            NmError::Failed { code, stdout, stderr } => write!(
                f,
                "nmcli exit code {} stderr='{}' stdout='{}'",
                code.map(|c| c.to_string()).unwrap_or_else(|| "signal".to_string()),
                stderr,
                stdout.chars().take(300).collect::<String>()
            ),
        }
    }
}

/// Helper Method: Runs `nmcli`, returns stdout, only the final newline stripped: `-g` prints empty values as empty lines
///
/// # Arguments
/// * `args` - &[&str]
///
/// # Returns
/// Result<String, NmError>
///
/// # Errors
/// Err with the reason when it fails
fn nmcli(args: &[&str]) -> Result<String, NmError> {
    let out = sys_command("nmcli").args(args).output().map_err(|e| NmError::Missing(e.to_string()))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(NmError::Failed {
            code: out.status.code(),
            stdout,
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

/// Helper Method: Like [`nmcli`] but logs a failure, returns the error for classification
///
/// # Arguments
/// * `args` - &[&str]
///
/// # Returns
/// Result<String, NmError>
///
/// # Errors
/// Err with the reason when it fails
fn nmcli_logged(args: &[&str]) -> Result<String, NmError> {
    nmcli(args).inspect_err(|e| rp_log!("[RP-WIFI] nmcli {:?} failed: {}", args, e))
}

/// Helper Method: Undoes nmcli's terse-mode escaping, `\:` -> `:`, `\\` -> `\`
///
/// # Arguments
/// * `v` - &str
///
/// # Returns
/// String
fn unescape_terse(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Helper Method: Splits one line of `nmcli -t` output at unescaped colons
///
/// # Arguments
/// * `line` - &str
///
/// # Returns
/// Vec<String>
fn split_terse(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ':' => fields.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    fields.push(cur);
    fields
}

// Link information, tool-independent where possible

/// Minimal nl80211, kernel Wi-Fi netlink client: the current frequency of an interface, without `iw`.
mod nl80211 {
    use std::ffi::CString;

    const NETLINK_GENERIC: i32 = 16;
    const GENL_ID_CTRL: u16 = 0x10;
    const CTRL_CMD_GETFAMILY: u8 = 3;
    const CTRL_ATTR_FAMILY_ID: u16 = 1;
    const CTRL_ATTR_FAMILY_NAME: u16 = 2;
    const NL80211_CMD_GET_INTERFACE: u8 = 5;
    const NL80211_ATTR_IFINDEX: u16 = 3;
    const NL80211_ATTR_WIPHY_FREQ: u16 = 38;
    const NL80211_ATTR_SSID: u16 = 52;
    const NLM_F_REQUEST: u16 = 1;
    const NLMSG_ERROR: u16 = 2;
    const NLMSG_HDR: usize = 16;
    const GENL_HDR: usize = 4;

    /// Netlink socket, closed when dropped
    struct Sock(i32);

    impl Drop for Sock {
        /// Closes the socket
        fn drop(&mut self) {
            unsafe { libc::close(self.0) };
        }
    }

    /// Helper Method: Opens a generic netlink socket
    ///
    /// # Returns
    /// Sock, None if it fails
    fn open() -> Option<Sock> {
        let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, NETLINK_GENERIC) };
        if fd < 0 {
            return None;
        }
        let sock = Sock(fd);
        // Never block the caller for long
        let tv = libc::timeval { tv_sec: 0, tv_usec: 500_000 };
        unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                &tv as *const libc::timeval as *const libc::c_void,
                std::mem::size_of::<libc::timeval>() as libc::socklen_t,
            )
        };
        Some(sock)
    }

    /// Helper Method: Netlink alignment
    ///
    /// # Arguments
    /// * `n` - length
    ///
    /// # Returns
    /// Length rounded up to 4
    fn align4(n: usize) -> usize {
        (n + 3) & !3
    }

    /// Helper Method: Appends a netlink attribute
    ///
    /// # Arguments
    /// * `buf` - message
    /// * `ty` - attribute type
    /// * `data` - value
    fn push_attr(buf: &mut Vec<u8>, ty: u16, data: &[u8]) {
        buf.extend_from_slice(&((4 + data.len()) as u16).to_ne_bytes());
        buf.extend_from_slice(&ty.to_ne_bytes());
        buf.extend_from_slice(data);
        buf.resize(align4(buf.len()), 0);
    }

    /// Helper Method: Sends one generic-netlink request and returns the attribute payload of the, single reply
    ///
    /// # Arguments
    /// * `sock` - &Sock
    /// * `msg_type` - u16
    /// * `cmd` - u8
    /// * `version` - u8
    /// * `attrs` - &[u8]
    /// * `seq` - u32
    ///
    /// # Returns
    /// Option<Vec<u8>>
    fn request(sock: &Sock, msg_type: u16, cmd: u8, version: u8, attrs: &[u8], seq: u32) -> Option<Vec<u8>> {
        let mut msg = Vec::with_capacity(NLMSG_HDR + GENL_HDR + attrs.len());
        msg.extend_from_slice(&((NLMSG_HDR + GENL_HDR + attrs.len()) as u32).to_ne_bytes());
        msg.extend_from_slice(&msg_type.to_ne_bytes());
        msg.extend_from_slice(&NLM_F_REQUEST.to_ne_bytes());
        msg.extend_from_slice(&seq.to_ne_bytes());
        msg.extend_from_slice(&0u32.to_ne_bytes());
        msg.extend_from_slice(&[cmd, version, 0, 0]);
        msg.extend_from_slice(attrs);

        let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        let sent = unsafe {
            libc::sendto(
                sock.0,
                msg.as_ptr() as *const libc::c_void,
                msg.len(),
                0,
                &addr as *const libc::sockaddr_nl as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        };
        if sent < 0 {
            return None;
        }
        let mut buf = vec![0u8; 32 * 1024];
        let n = unsafe { libc::recv(sock.0, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
        if n < (NLMSG_HDR + GENL_HDR) as isize {
            return None;
        }
        buf.truncate(n as usize);
        if u16::from_ne_bytes([buf[4], buf[5]]) == NLMSG_ERROR {
            return None;
        }
        let len = (u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize).min(buf.len());
        Some(buf[NLMSG_HDR + GENL_HDR..len].to_vec())
    }

    /// Helper Method: Attributes of a netlink message
    ///
    /// # Arguments
    /// * `data` - payload
    ///
    /// # Returns
    /// Type and value per attribute
    fn attrs(data: &[u8]) -> Vec<(u16, &[u8])> {
        let mut out = Vec::new();
        let mut i = 0;
        while i + 4 <= data.len() {
            let len = u16::from_ne_bytes([data[i], data[i + 1]]) as usize;
            let ty = u16::from_ne_bytes([data[i + 2], data[i + 3]]) & 0x3fff;
            if len < 4 || i + len > data.len() {
                break;
            }
            out.push((ty, &data[i + 4..i + len]));
            i += align4(len);
        }
        out
    }

    /// Wi-Fi interface data from nl80211
    pub struct Iface {
        /// Operating frequency, only present while associated
        pub freq_mhz: Option<u32>,
        pub ssid: Option<String>,
    }

    /// Frequency and signal of an interface
    ///
    /// # Arguments
    /// * `dev` - device name
    ///
    /// # Returns
    /// Iface, None if no Wi-Fi
    pub fn interface(dev: &str) -> Option<Iface> {
        let name = CString::new(dev).ok()?;
        let ifindex = unsafe { libc::if_nametoindex(name.as_ptr()) };
        if ifindex == 0 {
            return None;
        }
        let sock = open()?;
        let mut a = Vec::new();
        push_attr(&mut a, CTRL_ATTR_FAMILY_NAME, b"nl80211\0");
        let fam = request(&sock, GENL_ID_CTRL, CTRL_CMD_GETFAMILY, 1, &a, 1)?;
        let family = attrs(&fam)
            .into_iter()
            .find(|(t, v)| *t == CTRL_ATTR_FAMILY_ID && v.len() >= 2)
            .map(|(_, v)| u16::from_ne_bytes([v[0], v[1]]))?;

        let mut a = Vec::new();
        push_attr(&mut a, NL80211_ATTR_IFINDEX, &ifindex.to_ne_bytes());
        let resp = request(&sock, family, NL80211_CMD_GET_INTERFACE, 0, &a, 2)?;
        let mut iface = Iface { freq_mhz: None, ssid: None };
        for (t, v) in attrs(&resp) {
            match t {
                NL80211_ATTR_WIPHY_FREQ if v.len() >= 4 => {
                    iface.freq_mhz = Some(u32::from_ne_bytes([v[0], v[1], v[2], v[3]]))
                }
                NL80211_ATTR_SSID => iface.ssid = Some(String::from_utf8_lossy(v).into_owned()),
                _ => {}
            }
        }
        Some(iface)
    }
}

/// Helper Method: Wi-Fi interfaces of this machine, cfg80211 devices, from sysfs, works without any tool
///
/// # Returns
/// Vec<String>
fn wifi_devices() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir("/sys/class/net") else {
        return Vec::new();
    };
    let mut devs: Vec<String> = dir
        .flatten()
        .filter(|e| e.path().join("phy80211").exists() || e.path().join("wireless").exists())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    devs.sort();
    devs
}

/// Helper Method: Signal level, dBm of `device` from `/proc/net/wireless`, kernel, no tool needed
///
/// # Arguments
/// * `device` - &str
///
/// # Returns
/// Option<i32>
fn proc_signal_dbm(device: &str) -> Option<i32> {
    parse_proc_wireless(&std::fs::read_to_string("/proc/net/wireless").ok()?, device)
}

/// Helper Method: Signal of a device from /proc/net/wireless
///
/// # Arguments
/// * `text` - file content
/// * `device` - device name
///
/// # Returns
/// Signal in dBm, None if missing
fn parse_proc_wireless(text: &str, device: &str) -> Option<i32> {
    text.lines().find_map(|line| {
        let (name, rest) = line.trim_start().split_once(':')?;
        if name != device {
            return None;
        }
        // status, link quality, level, noise
        let level: f32 = rest.split_whitespace().nth(2)?.trim_end_matches('.').parse().ok()?;
        (level < 0.0).then_some(level as i32)
    })
}

/// Helper Method: Band of a frequency
///
/// # Arguments
/// * `freq_mhz` - frequency
///
/// # Returns
/// 2.4, 5 or 6, None if unknown
fn band_of(freq_mhz: u32) -> Option<&'static str> {
    match freq_mhz {
        2400..=2500 => Some("2.4"),
        4900..=5900 => Some("5"),
        5925..=7125 => Some("6"),
        _ => None,
    }
}

/// Band, signal and access point of the link
#[derive(Debug, Default, Clone)]
struct LinkInfo {
    freq_mhz: Option<u32>,
    signal_dbm: Option<i32>,
    bssid: Option<String>,
    tx_mbit: Option<f32>,
}

impl LinkInfo {
    /// Helper Method: Link info for the log
    ///
    /// # Returns
    /// Readable text
    fn describe(&self) -> String {
        let band = self.freq_mhz.and_then(band_of).map(|b| format!("{} GHz", b)).unwrap_or_else(|| "unknown band".into());
        format!(
            "{} ({} MHz), signal {}, tx {}, AP {}",
            band,
            self.freq_mhz.map(|f| f.to_string()).unwrap_or_else(|| "?".into()),
            self.signal_dbm.map(|s| format!("{} dBm", s)).unwrap_or_else(|| "?".into()),
            self.tx_mbit.map(|t| format!("{:.0} Mbit/s", t)).unwrap_or_else(|| "?".into()),
            self.bssid.as_deref().unwrap_or("?")
        )
    }
}

/// Helper Method: Parses `iw dev <dev> link`.
///
/// # Arguments
/// * `text` - &str
///
/// # Returns
/// LinkInfo
fn parse_iw_link(text: &str) -> LinkInfo {
    let mut info = LinkInfo::default();
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("Connected to ") {
            info.bssid = rest.split_whitespace().next().filter(|m| m.len() == 17).map(|m| m.to_ascii_uppercase());
        } else if let Some(rest) = line.strip_prefix("freq:") {
            info.freq_mhz = rest.trim().split(|c: char| !c.is_ascii_digit()).next().and_then(|v| v.parse().ok());
        } else if let Some(rest) = line.strip_prefix("signal:") {
            info.signal_dbm = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        } else if let Some(rest) = line.strip_prefix("tx bitrate:") {
            info.tx_mbit = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        }
    }
    info
}

/// Helper Method: Full link information: kernel first, `iw` for BSSID / tx rate when installed, `nmcli` as last resort
///
/// # Arguments
/// * `device` - &str
///
/// # Returns
/// LinkInfo
fn link_info(device: &str) -> LinkInfo {
    let mut info = LinkInfo {
        freq_mhz: nl80211::interface(device).and_then(|i| i.freq_mhz),
        signal_dbm: proc_signal_dbm(device),
        ..Default::default()
    };
    if let Ok(out) = sys_command("iw").args(["dev", device, "link"]).output() {
        let iw = parse_iw_link(&String::from_utf8_lossy(&out.stdout));
        info.bssid = iw.bssid;
        info.tx_mbit = iw.tx_mbit;
        info.freq_mhz = info.freq_mhz.or(iw.freq_mhz);
        info.signal_dbm = info.signal_dbm.or(iw.signal_dbm);
    }
    if info.bssid.is_none() || info.freq_mhz.is_none() {
        // The access point in use, from NetworkManager's, cached scan list
        if let Ok(out) = nmcli(&["-t", "-f", "IN-USE,BSSID,FREQ", "device", "wifi", "list", "ifname", device, "--rescan", "no"]) {
            if let Some(f) = out.lines().map(split_terse).find(|f| f.len() >= 3 && f[0] == "*") {
                info.bssid = info.bssid.or_else(|| Some(f[1].to_ascii_uppercase()));
                info.freq_mhz = info.freq_mhz.or_else(|| parse_mhz(&f[2]));
            }
        }
    }
    info
}

/// Helper Method: Number of a MHz value
///
/// # Arguments
/// * `v` - text like 5180 MHz
///
/// # Returns
/// MHz, None if invalid
fn parse_mhz(v: &str) -> Option<u32> {
    v.split_whitespace().next()?.parse().ok()
}

// Live status for the UI, no external tools

/// Wi-Fi state for the UI
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WifiStatus {
    /// A Wi-Fi interface is associated, this device streams over Wi-Fi
    pub wifi: bool,
    pub device: Option<String>,
    /// `2.4` | `5` | `6`
    pub band: Option<String>,
    pub freq_mhz: Option<u32>,
    pub signal_dbm: Option<i32>,
    /// Signal below the warning threshold
    pub weak: bool,
    /// See [`Optimization::as_str`].
    pub optimization: String,
}

/// Helper Method: Wi-Fi state of this device
///
/// # Returns
/// WifiStatus
fn current_status() -> WifiStatus {
    let optimization = OPTIMIZATION.lock().unwrap().as_str().to_string();
    let associated = wifi_devices().into_iter().find_map(|dev| {
        let freq = nl80211::interface(&dev).and_then(|i| i.freq_mhz)?;
        Some((dev, freq))
    });
    let Some((device, freq)) = associated else {
        return WifiStatus { optimization, ..Default::default() };
    };
    let signal = proc_signal_dbm(&device);
    WifiStatus {
        wifi: true,
        band: band_of(freq).map(str::to_string),
        freq_mhz: Some(freq),
        signal_dbm: signal,
        weak: signal.is_some_and(|s| s < WEAK_SIGNAL_WARN_DBM),
        device: Some(device),
        optimization,
    }
}

/// Live Wi-Fi status of THIS device, band, signal, what the low-latency mode is doing, cheap: no
/// processes are started, so the stream viewer can poll it, band changes are written to the session log
///
/// # Returns
/// WifiStatus
#[tauri::command]
pub fn get_remote_play_wifi_status() -> WifiStatus {
    let status = current_status();
    let band = status.band.as_deref().and_then(|b| match b {
        "2.4" => Some("2.4"),
        "5" => Some("5"),
        "6" => Some("6"),
        _ => None,
    });
    let mut last = LAST_BAND.lock().unwrap();
    if *last != band {
        if last.is_some() || band.is_some() {
            rp_log!(
                "[RP-WIFI] band now {} ({} MHz, signal {}){}",
                band.map(|b| format!("{} GHz", b)).unwrap_or_else(|| "none (not on Wi-Fi)".into()),
                status.freq_mhz.unwrap_or(0),
                status.signal_dbm.map(|s| format!("{} dBm", s)).unwrap_or_else(|| "?".into()),
                if band == Some("2.4") { " — 2.4 GHz limits throughput to roughly 15–40 Mbit/s" } else { "" }
            );
        }
        *last = band;
    }
    status
}

// Allowing the change once, polkit rule

/// Installs, via `pkexec`, one admin prompt a polkit rule that lets the CURRENT user modify/activate
/// NetworkManager connections without a password, so the low-latency mode works from the next session on
/// Writes both the modern JavaScript rule and the legacy `.pkla` file, polkit < 0.106
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn allow_wifi_tuning() -> Result<(), String> {
    tokio::task::spawn_blocking(install_polkit_rule).await.map_err(|e| e.to_string())?
}

/// Helper Method: Installs a polkit rule so the user may change Wi-Fi profiles
///
/// # Returns
/// Ok when installed
///
/// # Errors
/// Err when the user name or pkexec fails
fn install_polkit_rule() -> Result<(), String> {
    let user = current_user_name().ok_or("could not determine the user name")?;
    if user == "root" || !user.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return Err(format!("unsupported user name '{}'", user));
    }
    let actions = [
        "org.freedesktop.NetworkManager.settings.modify.system",
        "org.freedesktop.NetworkManager.settings.modify.own",
        "org.freedesktop.NetworkManager.network-control",
    ];
    let js_actions = actions.iter().map(|a| format!("action.id == \"{}\"", a)).collect::<Vec<_>>().join(" ||\n         ");
    let js = format!(
        "// Written by Fream: lets '{user}' adjust Wi-Fi connections for the Remote Play low-latency mode\n\
         // (BSSID lock, power save) without a password, delete this file to revoke.\n\
         polkit.addRule(function(action, subject) {{\n    \
         if (subject.user == \"{user}\" &&\n        ({js_actions})) {{\n        \
         return polkit.Result.YES;\n    }}\n}});\n"
    );
    let pkla = format!(
        "# Written by Fream (Remote Play low-latency Wi-Fi). Delete this file to revoke.\n\
         [Fream Wi-Fi low-latency mode]\nIdentity=unix-user:{user}\nAction={}\nResultAny=yes\nResultInactive=yes\nResultActive=yes\n",
        actions.join(";")
    );
    let script = format!(
        "set -e\n\
         mkdir -p /etc/polkit-1/rules.d\n\
         cat > /etc/polkit-1/rules.d/49-fream-wifi.rules <<'FREAM_EOF'\n{js}FREAM_EOF\n\
         chmod 644 /etc/polkit-1/rules.d/49-fream-wifi.rules\n\
         if [ -d /etc/polkit-1/localauthority ]; then\n  \
         mkdir -p /etc/polkit-1/localauthority/50-local.d\n  \
         cat > /etc/polkit-1/localauthority/50-local.d/49-fream-wifi.pkla <<'FREAM_EOF'\n{pkla}FREAM_EOF\n  \
         chmod 644 /etc/polkit-1/localauthority/50-local.d/49-fream-wifi.pkla\n\
         fi\n"
    );
    let out = sys_command("pkexec")
        .args(["sh", "-c", &script])
        .output()
        .map_err(|e| format!("pkexec not available: {}", e))?;
    if out.status.success() {
        rp_log!("[RP-WIFI] polkit rule installed for user '{}': low-latency Wi-Fi works from the next session on", user);
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        rp_log!("[RP-WIFI] installing the polkit rule failed (exit {:?}): {}", out.status.code(), err);
        // 126/127: the admin prompt was dismissed or no polkit agent is running
        Err(if err.is_empty() { format!("pkexec exit code {:?}", out.status.code()) } else { err })
    }
}

/// Helper Method: Name of the user running the app
///
/// # Returns
/// Name, None if unknown
fn current_user_name() -> Option<String> {
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_name.is_null() {
            return std::ffi::CStr::from_ptr((*pw).pw_name).to_str().ok().map(str::to_string);
        }
    }
    std::env::var("USER").ok()
}

// The session guard

/// Profile changes to undo after streaming
#[derive(Debug, Clone, Serialize, Deserialize)]
struct WifiTuningState {
    device: String,
    con_uuid: String,
    con_name: String,
    /// Original `802-11-wireless.bssid` of the profile, usually empty
    orig_bssid: String,
    /// Original `802-11-wireless.powersave` of the profile, usually `default`
    orig_powersave: String,
}

/// RAII guard: while alive, the Wi-Fi connection is locked to its current access point, no background scans
/// with power saving off, dropping restores the original profile values
pub struct WifiLowLatencyGuard {
    state: WifiTuningState,
    stop: Arc<AtomicBool>,
    /// Set by the monitor thread once a fallback has restored the original settings
    released: Arc<AtomicBool>,
    monitor: Option<JoinHandle<()>>,
}

/// Helper Method: File that keeps the changes across crashes
///
/// # Returns
/// PathBuf of the file
fn restore_file_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
            PathBuf::from(home).join(".config")
        });
    let dir = base.join("fream");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("remote_play_wifi_restore.json")
}

/// Helper Method: The connected Wi-Fi device and its active connection: `Ok(Some((device, con_uuid)))`, `Ok(None)` when
/// NetworkManager reports no connected Wi-Fi
///
/// # Returns
/// Result<Option<(String, String)>, NmError>
///
/// # Errors
/// Err with the reason when it fails
fn connected_wifi() -> Result<Option<(String, String)>, NmError> {
    let out = nmcli(&["-t", "-f", "DEVICE,TYPE,STATE,CON-UUID", "device", "status"])?;
    Ok(out.lines().find_map(|line| {
        let f = split_terse(line);
        (f.len() >= 4 && f[1] == "wifi" && f[2] == "connected" && !f[3].is_empty()).then(|| (f[0].clone(), f[3].clone()))
    }))
}

/// Helper Method: Effective power-save state as reported by the driver, for logging only
///
/// # Arguments
/// * `device` - &str
///
/// # Returns
/// String
fn power_save_state(device: &str) -> String {
    sys_command("iw")
        .args(["dev", device, "get", "power_save"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "power save unknown".to_string())
}

/// Helper Method: NetworkManager device state code, 100 = connected
///
/// # Arguments
/// * `device` - &str
///
/// # Returns
/// Option<u32>
fn device_state_code(device: &str) -> Option<u32> {
    nmcli(&["-g", "GENERAL.STATE", "device", "show", device]).ok()?.split_whitespace().next()?.parse().ok()
}

/// Helper Method: Profile is active on a device
///
/// # Arguments
/// * `device` - device
/// * `con_uuid` - profile
///
/// # Returns
/// true if active
fn is_connection_active_on(device: &str, con_uuid: &str) -> bool {
    matches!(connected_wifi(), Ok(Some((d, u))) if d == device && u == con_uuid)
}

/// Helper Method: Activates a profile
///
/// # Arguments
/// * `con_uuid` - profile
///
/// # Returns
/// true if it came up
fn activate(con_uuid: &str) -> bool {
    nmcli_logged(&["--wait", ACTIVATION_TIMEOUT_SECS, "connection", "up", "uuid", con_uuid]).is_ok()
}

/// Helper Method: Makes the changed profile effective: `device reapply`, no disconnect if NetworkManager supports it for
/// these settings, otherwise one re-activation, short reconnect. Returns `None` on failure, else how it
/// was applied, for the log
///
/// # Arguments
/// * `device` - &str
/// * `con_uuid` - &str
///
/// # Returns
/// Option<&str>
fn apply_profile(device: &str, con_uuid: &str) -> Option<&'static str> {
    match nmcli(&["device", "reapply", device]) {
        Ok(_) => Some("applied without reconnect"),
        Err(e) => {
            rp_log!("[RP-WIFI] reapply not possible ({}), reconnecting once instead", e);
            activate(con_uuid).then_some("applied with one reconnect")
        }
    }
}

/// Helper Method: Locks a profile to one access point
///
/// # Arguments
/// * `con_uuid` - profile
/// * `bssid` - access point
///
/// # Returns
/// Old value to restore
///
/// # Errors
/// NmError when nmcli fails
fn lock_profile(con_uuid: &str, bssid: &str) -> Result<String, NmError> {
    nmcli_logged(&[
        "connection",
        "modify",
        "--temporary",
        "uuid",
        con_uuid,
        "802-11-wireless.bssid",
        bssid,
        "802-11-wireless.powersave",
        "disable",
    ])
}

/// Helper Method: Writes the original values back into the profile, does NOT reconnect
///
/// # Arguments
/// * `state` - &WifiTuningState
///
/// # Returns
/// bool
fn restore_profile(state: &WifiTuningState) -> bool {
    let ok = nmcli_logged(&[
        "connection",
        "modify",
        "uuid",
        &state.con_uuid,
        "802-11-wireless.bssid",
        &state.orig_bssid,
        "802-11-wireless.powersave",
        &state.orig_powersave,
    ])
    .is_ok();
    if ok {
        let _ = std::fs::remove_file(restore_file_path());
    }
    ok
}

impl WifiLowLatencyGuard {
    /// Locks the connected Wi-Fi to its current access point and disables power saving. Returns `None`, and changes
    /// nothing when there is no connected Wi-Fi, no NetworkManager or no permission, the reason is logged and
    /// reported via [`get_remote_play_wifi_status`]. Blocking, may reconnect once, see [`apply_profile`], call from
    /// `spawn_blocking`, before the P2P tunnel is set up
    ///
    /// # Returns
    /// Option<Self>
    pub fn engage() -> Option<Self> {
        // Never stack: repair leftovers from a crashed session first
        restore_pending_wifi_tuning();
        *LAST_BAND.lock().unwrap() = None;

        let wifi_devs = wifi_devices();
        let (device, con_uuid) = match connected_wifi() {
            Ok(Some(found)) => found,
            Ok(None) => {
                rp_log!(
                    "[RP-WIFI] NetworkManager reports no connected Wi-Fi (Wi-Fi interfaces: {:?}): leaving network settings untouched",
                    wifi_devs
                );
                set_optimization(Optimization::NotWifi);
                return None;
            }
            Err(e) => {
                let associated: Vec<String> = wifi_devs.iter().map(|d| format!("{}: {}", d, link_info(d).describe())).collect();
                rp_log!(
                    "[RP-WIFI] Cannot use NetworkManager ({}). Wi-Fi interfaces: {:?}. Low-latency mode unavailable, settings untouched",
                    e,
                    associated
                );
                set_optimization(e.optimization());
                return None;
            }
        };

        let link = link_info(&device);
        rp_log!("[RP-WIFI] {} connected: {}", device, link.describe());
        let Some(current_bssid) = link.bssid.clone() else {
            rp_log!("[RP-WIFI] {}: could not determine the access point BSSID, leaving Wi-Fi untouched", device);
            set_optimization(Optimization::Failed);
            return None;
        };

        let profile = match nmcli_logged(&[
            "-g",
            "connection.id,802-11-wireless.bssid,802-11-wireless.powersave",
            "connection",
            "show",
            "uuid",
            &con_uuid,
        ]) {
            Ok(out) => out,
            Err(e) => {
                set_optimization(e.optimization());
                return None;
            }
        };
        let lines: Vec<&str> = profile.lines().collect();
        if lines.len() < 3 {
            rp_log!("[RP-WIFI] Could not read Wi-Fi profile {}: {:?}", con_uuid, profile);
            set_optimization(Optimization::Failed);
            return None;
        }
        let state = WifiTuningState {
            device: device.clone(),
            con_uuid: con_uuid.clone(),
            con_name: unescape_terse(lines[0]),
            orig_bssid: unescape_terse(lines[1]),
            orig_powersave: lines[2].trim().to_string(),
        };
        rp_log!(
            "[RP-WIFI] profile '{}': original bssid='{}' powersave='{}' ({})",
            state.con_name,
            state.orig_bssid,
            state.orig_powersave,
            power_save_state(&device)
        );

        // Persist BEFORE touching anything, so a crash in between is still repaired on the next start
        match serde_json::to_string(&state) {
            Ok(json) => {
                if let Err(e) = std::fs::write(restore_file_path(), json) {
                    rp_log!("[RP-WIFI] WARNING: could not persist Wi-Fi restore state: {}", e);
                }
            }
            Err(e) => rp_log!("[RP-WIFI] WARNING: could not serialize Wi-Fi restore state: {}", e),
        }

        // In-memory only: never written to disk, so even a reboot after a crash returns to the original
        if let Err(e) = lock_profile(&con_uuid, &current_bssid) {
            let _ = std::fs::remove_file(restore_file_path());
            if e.not_authorized() {
                rp_log!("[RP-WIFI] NetworkManager does not allow this user to change the connection (polkit): the user can allow it once in the stream menu");
            }
            set_optimization(e.optimization());
            return None;
        }

        let started = Instant::now();
        let Some(how) = apply_profile(&device, &con_uuid) else {
            rp_log!("[RP-WIFI] Applying the BSSID lock failed, restoring original Wi-Fi settings");
            restore_profile(&state);
            apply_profile(&device, &con_uuid);
            set_optimization(Optimization::Failed);
            return None;
        };
        rp_log!(
            "[RP-WIFI] Low-latency Wi-Fi active after {} ms, {} (background scans off, {}): {}",
            started.elapsed().as_millis(),
            how,
            power_save_state(&device),
            link_info(&device).describe()
        );
        set_optimization(Optimization::Active);

        let stop = Arc::new(AtomicBool::new(false));
        let released = Arc::new(AtomicBool::new(false));
        let monitor = {
            let stop = stop.clone();
            let released = released.clone();
            let state = state.clone();
            std::thread::Builder::new()
                .name("rp-wifi-monitor".into())
                .spawn(move || monitor_loop(state, stop, released))
                .ok()
        };

        Some(Self { state, stop, released, monitor })
    }
}

/// Helper Method: Fallbacks: restores roaming when the Wi-Fi stays disconnected or the signal stays very weak
///
/// # Arguments
/// * `state` - WifiTuningState
/// * `stop` - Arc<AtomicBool>
/// * `released` - Arc<AtomicBool>
fn monitor_loop(state: WifiTuningState, stop: Arc<AtomicBool>, released: Arc<AtomicBool>) {
    let mut down_since: Option<Instant> = None;
    let mut weak_since: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(MONITOR_POLL);
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let connected = device_state_code(&state.device) == Some(100) && is_connection_active_on(&state.device, &state.con_uuid);
        let reason = if connected {
            down_since = None;
            match proc_signal_dbm(&state.device) {
                Some(s) if s < WEAK_SIGNAL_RELEASE_DBM => {
                    let since = *weak_since.get_or_insert_with(Instant::now);
                    (since.elapsed() >= WEAK_FALLBACK_AFTER).then(|| format!("signal stayed below {} dBm ({} dBm)", WEAK_SIGNAL_RELEASE_DBM, s))
                }
                _ => {
                    weak_since = None;
                    None
                }
            }
        } else {
            weak_since = None;
            let since = *down_since.get_or_insert_with(Instant::now);
            (since.elapsed() >= DISCONNECT_FALLBACK_AFTER).then(|| "the Wi-Fi lost its connection".to_string())
        };
        if let Some(reason) = reason {
            rp_log!("[RP-WIFI] {} on {}: releasing the access point lock so the device can roam (fallback)", reason, state.device);
            if restore_profile(&state) {
                released.store(true, Ordering::Relaxed);
                set_optimization(Optimization::Released);
                // Reconnect with the unlocked profile, any access point / band
                let _ = nmcli(&["device", "connect", &state.device]);
                rp_log!("[RP-WIFI] after fallback: {}", link_info(&state.device).describe());
            }
            return;
        }
    }
}

impl Drop for WifiLowLatencyGuard {
    /// Stops the monitor and restores the profile
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.monitor.take() {
            let _ = h.join();
        }
        set_optimization(Optimization::Off);
        if self.released.load(Ordering::Relaxed) {
            rp_log!("[RP-WIFI] Session ended; Wi-Fi settings were already restored by the fallback");
            return;
        }
        let was_active = is_connection_active_on(&self.state.device, &self.state.con_uuid);
        if restore_profile(&self.state) {
            let how = if was_active { apply_profile(&self.state.device, &self.state.con_uuid) } else { None };
            rp_log!(
                "[RP-WIFI] Original Wi-Fi settings restored{} (bssid='{}', powersave='{}', {})",
                how.map(|h| format!(", {}", h)).unwrap_or_default(),
                self.state.orig_bssid,
                self.state.orig_powersave,
                power_save_state(&self.state.device)
            );
        }
    }
}

/// Restores Wi-Fi settings left behind by a Remote Play session that never ended cleanly, crash, kill
/// Safe to call any time, does nothing if there is no pending restore state
pub fn restore_pending_wifi_tuning() {
    let path = restore_file_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return;
    };
    match serde_json::from_str::<WifiTuningState>(&raw) {
        Ok(state) => {
            rp_log!("[RP-WIFI] Found pending Wi-Fi restore state from a previous session, restoring...");
            let was_active = is_connection_active_on(&state.device, &state.con_uuid);
            if restore_profile(&state) && was_active {
                apply_profile(&state.device, &state.con_uuid);
            }
        }
        Err(e) => rp_log!("[RP-WIFI] Discarding unreadable Wi-Fi restore state: {}", e),
    }
    let _ = std::fs::remove_file(&path);
}

#[cfg(test)]
#[path = "../../tests/system/wifi_tuning_test.rs"]
mod tests;
