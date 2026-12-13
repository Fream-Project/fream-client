//! Remote Play input diagnostics, host and viewer, written into the session log
//!
//! Every stage an input passes counts into named counters (`viewer.ws_pad`, `viewer.tx_pad_direct`,
//! `host.rx_pad_pressed`, `host.drop_mode_off`, ). Every 5 s the counters of that interval are logged as one
//! `[RP-INPUT-STATS]` line, or once "no input activity" while nothing happens, so a session log shows exactly
//! where inputs stop: never read on the viewer, not sent, no connection, not received, dropped by the host, or
//! received but the game does not react, the first occurrence of notable events is logged once per session
//! (`once`). Two host probes log on change: which window of the headless gamescope has the input focus
//! (keyboard/mouse only reach that one, many games also ignore controllers without focus), and which processes
//! have the virtual controller open, a game that never opens it cannot see it
//!
//! Outside a Remote Play session nothing is counted or started

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

const STATS_INTERVAL: Duration = Duration::from_secs(5);
const FOCUS_POLL: Duration = Duration::from_secs(2);
const PAD_READERS_POLL: Duration = Duration::from_secs(5);

/// Counters of the running session
struct State {
    /// `host` | `viewer`, empty outside a session
    role: String,
    counters: BTreeMap<&'static str, u64>,
    once: BTreeSet<String>,
    idle_logged: bool,
}

static STATE: Mutex<State> =
    Mutex::new(State { role: String::new(), counters: BTreeMap::new(), once: BTreeSet::new(), idle_logged: false });
/// Bumped on every session start/end: background threads of an older session stop
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Helper Method: Generation of the session
///
/// # Returns
/// u64 generation
fn current_generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

/// Starts counting for a session
///
/// # Arguments
/// * `role` - host or viewer
pub fn begin_session(role: &str) {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    {
        let mut st = STATE.lock().unwrap();
        st.role = role.to_string();
        st.counters.clear();
        st.once.clear();
        st.idle_logged = false;
    }
    let _ = std::thread::Builder::new().name("rp-input-stats".into()).spawn(move || loop {
        std::thread::sleep(STATS_INTERVAL);
        if current_generation() != generation {
            return;
        }
        flush();
    });
}

/// Writes the last line and stops counting
pub fn end_session() {
    flush();
    GENERATION.fetch_add(1, Ordering::SeqCst);
    let mut st = STATE.lock().unwrap();
    st.role.clear();
    st.counters.clear();
    st.once.clear();
}

/// Adds to a counter
///
/// # Arguments
/// * `key` - counter
/// * `n` - amount
pub fn add(key: &'static str, n: u64) {
    let Ok(mut st) = STATE.lock() else { return };
    if st.role.is_empty() {
        return;
    }
    *st.counters.entry(key).or_insert(0) += n;
}

/// Adds one to a counter
///
/// # Arguments
/// * `key` - counter
pub fn count(key: &'static str) {
    add(key, 1);
}

/// Logs `line()` the first time `key` occurs in this session
///
/// # Arguments
/// * `key` - &str
/// * `line` - impl FnOnce() -> String
pub fn once(key: &str, line: impl FnOnce() -> String) {
    let first = {
        let Ok(mut st) = STATE.lock() else { return };
        !st.role.is_empty() && st.once.insert(key.to_string())
    };
    if first {
        rp_log!("{}", line());
    }
}

/// One stats line from the counters, sorted by name, e.g. `host.rx_pad=250 host.rx_pad_pressed=12`.
///
/// # Arguments
/// * `counters` - &BTreeMap<&str, u64>
///
/// # Returns
/// String
pub(crate) fn format_counters(counters: &BTreeMap<&'static str, u64>) -> String {
    counters.iter().map(|(k, v)| format!("{}={}", k, v)).collect::<Vec<_>>().join(" ")
}

/// Helper Method: Writes the counters as one log line
fn flush() {
    let (role, line, idle_first) = {
        let Ok(mut st) = STATE.lock() else { return };
        if st.role.is_empty() {
            return;
        }
        if st.counters.is_empty() {
            let first = !st.idle_logged;
            st.idle_logged = true;
            (st.role.clone(), None, first)
        } else {
            let line = format_counters(&st.counters);
            st.counters.clear();
            st.idle_logged = false;
            (st.role.clone(), Some(line), false)
        }
    };
    match line {
        Some(line) => rp_log!("[RP-INPUT-STATS] {} (last 5 s): {}", role, line),
        None if idle_first => rp_log!("[RP-INPUT-STATS] {}: no input activity (logged again once something happens)", role),
        None => {}
    }
}

// Host probe: input focus inside the headless gamescope

/// Host: logs which window of gamescope's Xwayland `display` has the input focus, whenever it changes
///
/// # Arguments
/// * `display` - String
pub fn watch_game_focus(display: String) {
    let generation = current_generation();
    let _ = std::thread::Builder::new().name("rp-focus-probe".into()).spawn(move || {
        let mut last = String::new();
        let mut conn: Option<(x11rb::rust_connection::RustConnection, usize)> = None;
        while current_generation() == generation {
            if conn.is_none() {
                conn = x11rb::connect(Some(&display)).ok();
            }
            let text = match &conn {
                Some((c, screen)) => match describe_focus(c, *screen) {
                    Ok(t) => t,
                    Err(e) => {
                        conn = None;
                        format!("X11 query failed: {}", e)
                    }
                },
                None => "cannot connect to the X display".to_string(),
            };
            if text != last {
                rp_log!("[RP-INPUT] game focus on {}: {}", display, text);
                last = text;
            }
            std::thread::sleep(FOCUS_POLL);
        }
    });
}

/// Helper Method: Focused window for the log
///
/// # Arguments
/// * `conn` - X11 connection
/// * `screen` - screen number
///
/// # Returns
/// Window text
///
/// # Errors
/// Err when X11 fails
fn describe_focus(conn: &impl x11rb::connection::Connection, screen: usize) -> Result<String, String> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, MapState};
    let err = |e: &dyn std::fmt::Display| e.to_string();
    let root = conn.setup().roots[screen].root;

    let focus = conn.get_input_focus().map_err(|e| err(&e))?.reply().map_err(|e| err(&e))?.focus;
    let focus_text = match focus {
        0 => "none".to_string(),
        1 => "pointer root".to_string(),
        w if w == root => "root window (no game window focused)".to_string(),
        w => {
            let top = top_level_of(conn, root, w).unwrap_or(w);
            format!("{:#x} {}", w, window_label(conn, top))
        }
    };

    // gamescope announces its own focus decision on the root window
    let mut gs = Vec::new();
    for name in ["GAMESCOPE_FOCUSED_WINDOW", "GAMESCOPE_FOCUSED_APP"] {
        let Ok(Ok(atom)) = conn.intern_atom(true, name.as_bytes()).map(|c| c.reply()) else { continue };
        if atom.atom == 0 {
            continue;
        }
        if let Ok(Ok(prop)) = conn.get_property(false, root, atom.atom, AtomEnum::CARDINAL, 0, 1).map(|c| c.reply()) {
            if let Some(v) = prop.value32().and_then(|mut it| it.next()) {
                gs.push(format!("{}={:#x}", name, v));
            }
        }
    }

    let children = conn.query_tree(root).map_err(|e| err(&e))?.reply().map_err(|e| err(&e))?.children;
    let mut windows = Vec::new();
    for w in children {
        let Ok(Ok(attrs)) = conn.get_window_attributes(w).map(|c| c.reply()) else { continue };
        if attrs.map_state != MapState::VIEWABLE {
            continue;
        }
        let geo = conn
            .get_geometry(w)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|g| format!("{}x{}", g.width, g.height))
            .unwrap_or_default();
        windows.push(format!("{:#x} {} {}", w, window_label(conn, w), geo));
    }
    Ok(format!(
        "input focus={} | {} | visible windows: [{}]",
        focus_text,
        if gs.is_empty() { "no gamescope focus atoms".to_string() } else { gs.join(" ") },
        windows.join(", ")
    ))
}

/// Helper Method: The child of `root` that contains `w`, Wine focuses inner windows
///
/// # Arguments
/// * `conn` - &impl x11rb::connection::Connection
/// * `root` - u32
/// * `w` - u32
///
/// # Returns
/// Option<u32>
fn top_level_of(conn: &impl x11rb::connection::Connection, root: u32, mut w: u32) -> Option<u32> {
    use x11rb::protocol::xproto::ConnectionExt as _;
    for _ in 0..32 {
        let tree = conn.query_tree(w).ok()?.reply().ok()?;
        if tree.parent == root || tree.parent == 0 {
            return Some(w);
        }
        w = tree.parent;
    }
    None
}

/// Helper Method: `"class" "title"` of a window, empty strings if unset
///
/// # Arguments
/// * `conn` - &impl x11rb::connection::Connection
/// * `w` - u32
///
/// # Returns
/// String
fn window_label(conn: &impl x11rb::connection::Connection, w: u32) -> String {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    let prop = |atom: AtomEnum| -> String {
        conn.get_property(false, w, atom, AtomEnum::STRING, 0, 256)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|p| p.value)
            .unwrap_or_default()
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect::<Vec<_>>()
            .join("/")
    };
    format!("class=\"{}\" title=\"{}\"", prop(AtomEnum::WM_CLASS), prop(AtomEnum::WM_NAME))
}

// Host probe: who reads the virtual controller

/// Host: logs which processes have the virtual controller `label`, event node `node` open, whenever that
/// changes, no reader = the game never opened the controller
///
/// # Arguments
/// * `label` - String
/// * `node` - PathBuf
pub fn watch_pad_readers(label: String, node: PathBuf) {
    let generation = current_generation();
    if STATE.lock().map(|st| st.role.is_empty()).unwrap_or(true) {
        return;
    }
    let _ = std::thread::Builder::new().name("rp-pad-probe".into()).spawn(move || {
        let mut last: Option<Vec<String>> = None;
        while current_generation() == generation {
            if !node.exists() {
                // The device is gone, session over / controller removed
                if last.is_some() {
                    return;
                }
            } else {
                let readers = processes_with_open(&node);
                if last.as_ref() != Some(&readers) {
                    if readers.is_empty() {
                        rp_log!("[RP-INPUT] virtual controller '{}' ({}): no process has it open", label, node.display());
                    } else {
                        rp_log!(
                            "[RP-INPUT] virtual controller '{}' ({}) opened by: {}",
                            label,
                            node.display(),
                            readers.join(", ")
                        );
                    }
                    last = Some(readers);
                }
            }
            std::thread::sleep(PAD_READERS_POLL);
        }
    });
}

/// `pid (comm)` of every process, of this user with `node` open
///
/// # Arguments
/// * `node` - &Path
///
/// # Returns
/// Vec<String>
pub(crate) fn processes_with_open(node: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else { return out };
    for entry in procs.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().filter(|s| s.bytes().all(|b| b.is_ascii_digit())) else { continue };
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else { continue };
        let open = fds.flatten().any(|fd| std::fs::read_link(fd.path()).map(|t| t == node).unwrap_or(false));
        if open {
            let comm = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
            out.push(format!("{} ({})", pid, comm.trim()));
        }
    }
    out.sort();
    out
}

#[cfg(test)]
#[path = "../../tests/streaming/input_diag_test.rs"]
mod tests;
