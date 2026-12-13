//! Opens folders in the file manager and URLs in the browser of the HOST system
//!
//! The `opener` crate started `xdg-open` with Fream's own environment and ignored the result. Inside the
//! AppImage that environment points into the AppImage: `PATH` picks the AppImage's bundled `xdg-open`, and
//! `LD_LIBRARY_PATH` makes the started file manager load Fream's libraries (measured 2026-11-13: Dolphin then
//! loads the AppImage's `libQt6Core` and `libglib`, the bundled glib needs GLIBC 2.43). On systems whose
//! libraries differ from the build machine, SteamOS/KDE, older distributions the file manager fails, and
//! nothing happened for the user
//!
//! Folders: `org.freedesktop.FileManager1.ShowFolders` over D-Bus first (Nautilus, Dolphin, Nemo, Thunar,
//! Caja, the file manager is started by D-Bus activation with its own clean environment), then the system's
//! `xdg-open` / `gio open` with the AppImage environment removed, `host_env`
//! URLs: the system's `xdg-open`, clean environment, then the desktop portal, `OpenURI`

use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

/// How long a D-Bus call may take, activating a file manager can be slow on first start
const DBUS_TIMEOUT: Duration = Duration::from_secs(8);
/// An opener still running after this is assumed to have opened the target, some stay in the foreground
const OPENER_WAIT: Duration = Duration::from_secs(3);

/// `file://` URI of an absolute path, percent-encoded, `/` kept
///
/// # Arguments
/// * `path` - &Path
///
/// # Returns
/// String
pub fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// Opens `dir` in the user's file manager. Blocking, call from a worker thread
///
/// # Arguments
/// * `dir` - &Path
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
pub fn open_folder(dir: &Path) -> Result<(), String> {
    let uri = file_uri(dir);
    let dbus_err = match with_timeout(move || show_folder_dbus(&uri)) {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };
    let mut errors = vec![format!("FileManager1: {}", dbus_err)];
    for (program, args) in [("xdg-open", vec![]), ("gio", vec!["open"])] {
        match run_opener(program, &args, dir.as_os_str()) {
            Ok(()) => return Ok(()),
            Err(e) => errors.push(format!("{}: {}", program, e)),
        }
    }
    eprintln!("[open] could not open {}: {}", dir.display(), errors.join("; "));
    Err(format!("ERR_OPEN_FOLDER_FAILED: {}", errors.join("; ")))
}

/// Opens `url`, http/https/mailto  in the user's default application. Blocking
///
/// # Arguments
/// * `url` - &str
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
pub fn open_url(url: &str) -> Result<(), String> {
    let mut errors = Vec::new();
    match run_opener("xdg-open", &[], std::ffi::OsStr::new(url)) {
        Ok(()) => return Ok(()),
        Err(e) => errors.push(format!("xdg-open: {}", e)),
    }
    let u = url.to_string();
    match with_timeout(move || open_uri_portal(&u)) {
        Ok(()) => return Ok(()),
        Err(e) => errors.push(format!("portal: {}", e)),
    }
    eprintln!("[open] could not open {}: {}", url, errors.join("; "));
    Err(format!("ERR_OPEN_URL_FAILED: {}", errors.join("; ")))
}

/// Helper Method: Runs an opener with a timeout
///
/// # Arguments
/// * `f` - opener
///
/// # Returns
/// Result of the opener
///
/// # Errors
/// Err on timeout
fn with_timeout(f: impl FnOnce() -> Result<(), String> + Send + 'static) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(DBUS_TIMEOUT) {
        Ok(r) => r,
        Err(_) => Err("no answer".to_string()),
    }
}

/// Helper Method: Shows a folder with the FileManager1 D-Bus interface
///
/// # Arguments
/// * `uri` - file URI
///
/// # Returns
/// Ok when shown
///
/// # Errors
/// Err when D-Bus fails
fn show_folder_dbus(uri: &str) -> Result<(), String> {
    let conn = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    conn.call_method(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        Some("org.freedesktop.FileManager1"),
        "ShowFolders",
        &(vec![uri], ""),
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Helper Method: Opens a URL with the OpenURI portal
///
/// # Arguments
/// * `url` - URL
///
/// # Returns
/// Ok when opened
///
/// # Errors
/// Err when the portal fails
fn open_uri_portal(url: &str) -> Result<(), String> {
    let conn = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    let options: std::collections::HashMap<&str, zbus::zvariant::Value> = std::collections::HashMap::new();
    conn.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.OpenURI"),
        "OpenURI",
        &("", url, options),
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Helper Method: Runs a host opener program, succeeds when it exits with 0 or is still running after `OPENER_WAIT`.
///
/// # Arguments
/// * `program` - &str
/// * `args` - &[&str]
/// * `target` - &std::ffi::OsStr
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
fn run_opener(program: &str, args: &[&str], target: &std::ffi::OsStr) -> Result<(), String> {
    let mut child = crate::system::host_env::command(program)
        .args(args)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + OPENER_WAIT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let mut msg = String::new();
                if let Some(mut err) = child.stderr.take() {
                    let _ = err.read_to_string(&mut msg);
                }
                let msg: String = msg.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
                return Err(format!("{} {}", status, msg).trim().to_string());
            }
            Ok(None) if std::time::Instant::now() >= deadline => {
                // Still running, the opened program stayed attached: fine, keep draining its stderr, a full pipe
                // would block it and reap it when it ends
                std::thread::spawn(move || {
                    if let Some(mut err) = child.stderr.take() {
                        let _ = std::io::copy(&mut err, &mut std::io::sink());
                    }
                    let _ = child.wait();
                });
                return Ok(());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/system/open_test.rs"]
mod tests;
