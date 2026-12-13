//! Stream session log, Remote Play and screen sharing in a call
//!
//! One file per session and device under `<storage>/Client/logs/stream/`, see `system::client_dir`, e.g
//! `2026-11-10_20-15-03_viewer_ab12cd34.log`, Remote Play or `_share-viewer_ab12cd34.log`. Everything that
//! matters for diagnosing a session goes there with millisecond timestamps: connection mode changes, codec /
//! bitrate / quality changes, pipeline restarts, stalls, with the stage that caused them and periodic stats
//! All `rp_log!` lines are also printed to stdout like before. Outside a session, or while no storage folder is
//! set up, nothing is written to a file

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

/// `println!` + append to the current stream session log, if a session is active
macro_rules! rp_log {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        println!("{}", line);
        $crate::streaming::log::write(&line);
    }};
}

const KEEP_FILES: usize = 40;

/// Open session log file
struct Current {
    file: File,
    /// Screen sharing log, `share-host:<id>` / `share-viewer:<id>`, `None` for a Remote Play session, which
    /// always takes precedence
    share_key: Option<String>,
}

static CURRENT: Mutex<Option<Current>> = Mutex::new(None);

/// Folder of the session logs
///
/// # Returns
/// PathBuf, None without home
pub fn log_dir() -> Option<PathBuf> {
    crate::system::client_dir::logs_dir("stream")
}

/// Helper Method: Local time text
///
/// # Arguments
/// * `fmt_file` - format for file names
///
/// # Returns
/// Time text
fn local_time(fmt_file: bool) -> String {
    unsafe {
        let mut tv: libc::timeval = std::mem::zeroed();
        libc::gettimeofday(&mut tv, std::ptr::null_mut());
        let t = tv.tv_sec;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        if fmt_file {
            format!(
                "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
                tm.tm_year + 1900,
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min,
                tm.tm_sec
            )
        } else {
            format!("{:02}:{:02}:{:02}.{:03}", tm.tm_hour, tm.tm_min, tm.tm_sec, tv.tv_usec / 1000)
        }
    }
}

/// Starts a new log file for a Remote Play session, closes a previous one. `role` = `host` | `viewer`.
///
/// # Arguments
/// * `role` - &str
/// * `session_id` - &str
/// * `details` - &str
pub fn begin_session(role: &str, session_id: &str, details: &str) {
    crate::streaming::input_diag::begin_session(role);
    open_log(role, session_id, details, None);
}

/// Screen sharing in a call: starts a log for `role`, `share-host` | `share-viewer` unless a log is already
/// open, a Remote Play session, or this very share, calling it again for the same share changes nothing
///
/// # Arguments
/// * `role` - &str
/// * `session_id` - &str
/// * `details` - &str
pub fn begin_share_session(role: &str, session_id: &str, details: &str) {
    let key = format!("{}:{}", role, session_id);
    if CURRENT.lock().map(|g| g.is_some()).unwrap_or(true) {
        return;
    }
    crate::streaming::input_diag::begin_session(role);
    open_log(role, session_id, details, Some(key));
}

/// Ends the screen sharing log of `role`, nothing happens if another log is open
///
/// # Arguments
/// * `role` - &str
/// * `reason` - &str
pub fn end_share_session(role: &str, reason: &str) {
    let ours = CURRENT
        .lock()
        .map(|g| g.as_ref().and_then(|c| c.share_key.as_deref()).map(|k| k.starts_with(&format!("{}:", role))).unwrap_or(false))
        .unwrap_or(false);
    if ours {
        end_session(reason);
    }
}

/// Helper Method: Opens a new session log, a remote play log wins over screen sharing
///
/// # Arguments
/// * `role` - host or viewer
/// * `session_id` - session
/// * `details` - first line
/// * `share_key` - screen sharing key, None for remote play
fn open_log(role: &str, session_id: &str, details: &str, share_key: Option<String>) {
    let Some(dir) = log_dir() else {
        *CURRENT.lock().unwrap() = None;
        println!("[RP-LOG] no storage folder set up: session log only on stdout");
        return;
    };
    prune(&dir);
    let short: String = session_id.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
    let path = dir.join(format!("{}_{}_{}.log", local_time(true), role, short));
    let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) else {
        *CURRENT.lock().unwrap() = None;
        return;
    };
    {
        let mut guard = CURRENT.lock().unwrap();
        *guard = Some(Current { file, share_key });
    }
    write(&format!(
        "=== Fream stream log: role={} session={} version={} ===",
        role,
        session_id,
        env!("CARGO_PKG_VERSION")
    ));
    if !details.is_empty() {
        write(details);
    }
    println!("[RP-LOG] writing session log to {}", path.display());
}

/// Writes the end line and closes the log
///
/// # Arguments
/// * `reason` - why it ended
pub fn end_session(reason: &str) {
    crate::streaming::input_diag::end_session();
    write(&format!("=== session ended: {} ===", reason));
    *CURRENT.lock().unwrap() = None;
}

/// Writes a line to the open log
///
/// # Arguments
/// * `line` - text
pub fn write(line: &str) {
    let Ok(mut guard) = CURRENT.lock() else { return };
    if let Some(cur) = guard.as_mut() {
        let _ = writeln!(cur.file, "{} {}", local_time(false), line);
    }
}

/// Helper Method: Keeps only the newest log files
///
/// # Arguments
/// * `dir` - log folder
fn prune(dir: &PathBuf) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut logs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e == "log").unwrap_or(false))
        .collect();
    if logs.len() < KEEP_FILES {
        return;
    }
    logs.sort();
    for p in &logs[..logs.len() + 1 - KEEP_FILES] {
        let _ = std::fs::remove_file(p);
    }
}

/// Frontend events, render stalls, setting changes go into the same session log
///
/// # Arguments
/// * `line` - String
#[tauri::command]
pub fn stream_log_event(line: String) {
    let clean: String = line.chars().filter(|c| !c.is_control()).take(600).collect();
    write(&format!("[UI] {}", clean));
}

/// Opens the log folder in the file manager
///
/// # Returns
/// Result<String, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn open_stream_log_dir() -> Result<String, String> {
    let dir = log_dir().ok_or_else(|| "ERR_NO_STORAGE_FOLDER".to_string())?;
    let shown = dir.display().to_string();
    tokio::task::spawn_blocking(move || crate::system::open::open_folder(&dir))
        .await
        .map_err(|e| e.to_string())??;
    Ok(shown)
}
