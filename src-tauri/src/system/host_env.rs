//! Environment for programs Fream starts from the HOST system, `host_env.rs`
//!
//! When Fream runs as an AppImage, its launcher, AppRun points a number of variables INTO the AppImage so
//! Fream finds its bundled libraries: `LD_LIBRARY_PATH`, `PATH`, `PYTHONHOME`, `PYTHONPATH`, GStreamer/GTK
//! module paths,  Every child process inherits them, for system programs and games that is wrong:
//!
//! * Proton is a Python script, with `PYTHONHOME=<AppImage>/usr` the system Python fails with
//!   `Fatal Python error: Failed to import encodings module`, every Proton game exits immediately
//! * `nmcli`, Wine, gamescope,  may load the AppImage's, older libraries instead of their own
//!
//! [`command`] / [`async_command`] create a `Command` with that AppImage environment removed: entries that
//! point into the AppImage, `$APPDIR` are dropped from path lists, the user's own entries are kept, and
//! single-value variables that point into it are unset, outside an AppImage this changes nothing
//! Only Fream's OWN bundled helpers, e.g. the `fream-capture` sidecar must keep the AppImage environment

use std::ffi::OsStr;
use std::sync::OnceLock;

/// `:`-separated lists: AppImage entries are removed, the rest is kept
const PATH_LISTS: &[&str] = &[
    "PATH",
    "LD_LIBRARY_PATH",
    "XDG_DATA_DIRS",
    "PYTHONPATH",
    "PERLLIB",
    "QT_PLUGIN_PATH",
    "GI_TYPELIB_PATH",
    "GIO_EXTRA_MODULES",
    "GTK_PATH",
    "GST_PLUGIN_PATH",
    "GST_PLUGIN_PATH_1_0",
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_SYSTEM_PATH_1_0",
];

/// Single values: unset when they point into the AppImage
const SINGLE_VALUES: &[&str] = &[
    "PYTHONHOME",
    "GSETTINGS_SCHEMA_DIR",
    "GTK_EXE_PREFIX",
    "GTK_DATA_PREFIX",
    "GTK_IM_MODULE_FILE",
    "GDK_PIXBUF_MODULE_FILE",
    "GST_PLUGIN_SCANNER",
    "GST_PLUGIN_SCANNER_1_0",
    "GST_PTP_HELPER",
    "GST_PTP_HELPER_1_0",
];

/// Variables the AppImage launcher sets unconditionally, not paths, removed as well, the GTK hook forces
/// `GDK_BACKEND=x11` and an Adwaita `GTK_THEME` for Fream itself, a file manager or browser started from
/// Fream must not inherit them, a value the user had set was already overwritten by the hook
const LAUNCHER_ONLY: &[&str] =
    &["PYTHONDONTWRITEBYTECODE", "GST_REGISTRY_REUSE_PLUGIN_SCANNER", "GDK_BACKEND", "GTK_THEME"];

/// Helper Method: `(name, Some(value))` = set, `(name, None)` = remove. Empty outside an AppImage
///
/// # Returns
/// &[(String, Option<String>)]
fn overrides() -> &'static [(String, Option<String>)] {
    static CACHE: OnceLock<Vec<(String, Option<String>)>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let appdir = std::env::var("APPDIR").ok().filter(|d| !d.is_empty());
        let in_appimage = appdir.is_some() || std::env::var_os("APPIMAGE").is_some();
        if !in_appimage {
            return Vec::new();
        }
        compute_overrides(appdir.as_deref(), |k| std::env::var(k).ok())
    })
}

/// Helper Method: Env vars to reset for host programs started from the AppImage
///
/// # Arguments
/// * `appdir` - AppImage folder
/// * `get` - env reader
///
/// # Returns
/// Name and value, None to remove
fn compute_overrides(appdir: Option<&str>, get: impl Fn(&str) -> Option<String>) -> Vec<(String, Option<String>)> {
    // Without APPDIR we cannot tell which entries are the AppImage's, then only the launcher variables go
    let inside = |v: &str| appdir.is_some_and(|d| v.starts_with(d.trim_end_matches('/')));
    let mut out = Vec::new();
    for &name in PATH_LISTS {
        let Some(value) = get(name) else { continue };
        let kept: Vec<&str> = value.split(':').filter(|e| !e.is_empty() && !inside(e)).collect();
        let joined = kept.join(":");
        if joined != value {
            out.push((name.to_string(), (!joined.is_empty()).then_some(joined)));
        }
    }
    for &name in SINGLE_VALUES {
        if get(name).is_some_and(|v| v.is_empty() || inside(&v)) {
            out.push((name.to_string(), None));
        }
    }
    for &name in LAUNCHER_ONLY {
        if get(name).is_some() {
            out.push((name.to_string(), None));
        }
    }
    // PATH must never end up empty for programs started by name
    if out.iter().any(|(k, v)| k == "PATH" && v.is_none()) {
        out.retain(|(k, _)| k != "PATH");
        out.push(("PATH".to_string(), Some("/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".to_string())));
    }
    out
}

/// A `std::process::Command` for a program of the host system, see module docs
///
/// # Arguments
/// * `program` - impl AsRef<OsStr>
///
/// # Returns
/// std::process::Command
pub fn command(program: impl AsRef<OsStr>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    for (k, v) in overrides() {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    cmd
}

/// A `tokio::process::Command` for a program of the host system, games, Proton, gamescope,
///
/// # Arguments
/// * `program` - impl AsRef<OsStr>
///
/// # Returns
/// tokio::process::Command
pub fn async_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(program);
    for (k, v) in overrides() {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    cmd
}

#[cfg(test)]
#[path = "../../tests/system/host_env_test.rs"]
mod tests;
