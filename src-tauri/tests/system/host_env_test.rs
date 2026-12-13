//! Unit tests for `src/system/host_env.rs`, included there as child module `tests`, so private items are reachable

use super::*;
use std::collections::HashMap;

/// Strips appimage entries and keeps user entries
#[test]
fn strips_appimage_entries_and_keeps_user_entries() {
    let env: HashMap<&str, &str> = HashMap::from([
        ("PATH", "/tmp/.mount_x/usr/bin/:/tmp/.mount_x/usr/sbin/:/home/deck/bin:/usr/bin"),
        ("LD_LIBRARY_PATH", "/tmp/.mount_x/usr/lib/:/tmp/.mount_x/lib64/:"),
        ("PYTHONHOME", "/tmp/.mount_x/usr/"),
        ("PYTHONPATH", "/tmp/.mount_x/usr/share/pyshared/:"),
        ("XDG_DATA_DIRS", "/tmp/.mount_x/usr/share:/usr/share"),
        ("GSETTINGS_SCHEMA_DIR", "/tmp/.mount_x//usr/share/glib-2.0/schemas"),
        ("PYTHONDONTWRITEBYTECODE", "1"),
        ("GDK_BACKEND", "x11"),
        ("GTK_THEME", "Adwaita:"),
        ("HOME", "/home/deck"),
    ]);
    let out = compute_overrides(Some("/tmp/.mount_x"), |k| env.get(k).map(|v| v.to_string()));
    let get = |k: &str| out.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    assert_eq!(get("PATH"), Some(Some("/home/deck/bin:/usr/bin".to_string())));
    assert_eq!(get("LD_LIBRARY_PATH"), Some(None));
    assert_eq!(get("PYTHONHOME"), Some(None));
    assert_eq!(get("PYTHONPATH"), Some(None));
    assert_eq!(get("XDG_DATA_DIRS"), Some(Some("/usr/share".to_string())));
    assert_eq!(get("GSETTINGS_SCHEMA_DIR"), Some(None));
    assert_eq!(get("PYTHONDONTWRITEBYTECODE"), Some(None));
    assert_eq!(get("GDK_BACKEND"), Some(None));
    assert_eq!(get("GTK_THEME"), Some(None));
    assert_eq!(get("HOME"), None);
}

/// User python home outside appimage is kept
#[test]
fn user_python_home_outside_appimage_is_kept() {
    let env: HashMap<&str, &str> = HashMap::from([("PYTHONHOME", "/opt/python"), ("PATH", "/usr/bin")]);
    let out = compute_overrides(Some("/tmp/.mount_x"), |k| env.get(k).map(|v| v.to_string()));
    assert!(out.is_empty());
}

/// Path never becomes empty
#[test]
fn path_never_becomes_empty() {
    let env: HashMap<&str, &str> = HashMap::from([("PATH", "/tmp/.mount_x/usr/bin/")]);
    let out = compute_overrides(Some("/tmp/.mount_x"), |k| env.get(k).map(|v| v.to_string()));
    assert!(out.iter().any(|(k, v)| k == "PATH" && v.as_deref().is_some_and(|p| p.contains("/usr/bin"))));
}
