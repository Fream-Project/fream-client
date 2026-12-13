//! Unit tests for `src/library/run.rs`, included there as child module `tests`, so private items are reachable

use super::{
    detect_archive_type, orphaned_wine_clients, prefix_is_set_up, parse_gamescope_display, parse_gamescope_node, parse_gamescope_xwayland, wine_role, WineRole,
};
use std::path::Path;

/// Parses gamescope node line
#[test]
fn parses_gamescope_node_line() {
    let colored = "[gamescope] [\x1b[0;34mInfo\x1b[0m]  \x1b[0;37mpipewire:\x1b[0m stream available on node ID: 108";
    assert_eq!(parse_gamescope_node(colored), Some(108));
    assert_eq!(parse_gamescope_node("[gamescope] [Info]  pipewire: stream available on node ID: 99"), Some(99));
    assert_eq!(parse_gamescope_node("[gamescope] [Info]  pipewire: stream state changed: paused"), None);
    let display = "[gamescope] [\x1b[0;34mInfo\x1b[0m]  \x1b[0;37mwlserver:\x1b[0m Running compositor on wayland display 'gamescope-1'";
    assert_eq!(parse_gamescope_display(display).as_deref(), Some("gamescope-1"));
    assert_eq!(parse_gamescope_display("nothing"), None);
}

/// Parses gamescope xwayland line
#[test]
fn parses_gamescope_xwayland_line() {
    let colored = "[gamescope] [\x1b[0;34mInfo\x1b[0m]  \x1b[0;37mwlserver:\x1b[0m [xwayland/server.c:108] Starting Xwayland on :2";
    assert_eq!(parse_gamescope_xwayland(colored).as_deref(), Some(":2"));
    assert_eq!(parse_gamescope_xwayland("[gamescope] [Info]  wlserver: Starting Xwayland on :13").as_deref(), Some(":13"));
    assert_eq!(parse_gamescope_xwayland("Starting Xwayland on "), None);
    assert_eq!(parse_gamescope_xwayland("nothing"), None);
}

/// Wine roles by executable name
#[test]
fn wine_roles_by_executable_name() {
    assert_eq!(wine_role("wineserver"), WineRole::Server);
    for client in ["wine", "wine64", "wine-preloader", "wine64-preloader"] {
        assert_eq!(wine_role(client), WineRole::Client, "{}", client);
    }
    // Proton's script, gamescope and the like are never treated as Wine programs
    for other in ["python3", "gamescope", "gamescopereaper", "sh", "pressure-vessel-wrap"] {
        assert_eq!(wine_role(other), WineRole::Other, "{}", other);
    }
}

/// No orphans for a prefix nobody uses
#[test]
fn no_orphans_for_a_prefix_nobody_uses() {
    assert!(orphaned_wine_clients(Path::new("/nonexistent/fream-test-prefix")).is_empty());
    // Too short to be a real prefix: never matched against running processes
    assert!(orphaned_wine_clients(Path::new("/")).is_empty());
}

/// Downloaded runtimes keep their file extension
#[test]
fn downloaded_runtimes_keep_their_file_extension() {
    assert_eq!(detect_archive_type(Some("GE-Proton10-6.tar.gz")), ".tar.gz");
    assert_eq!(detect_archive_type(Some("proton.TGZ")), ".tar.gz");
    assert_eq!(detect_archive_type(Some("emulator-v0.0.34.tar.xz")), ".tar.xz");
    assert_eq!(detect_archive_type(Some("firmware.zip")), ".zip");
    assert_eq!(detect_archive_type(Some("emulator.AppImage")), ".AppImage");
    // An uploaded firmware is no archive: it keeps its own extension, copied by the plan, not unpacked
    assert_eq!(detect_archive_type(Some("PS3UPDAT.PUP")), ".PUP");
    assert_eq!(detect_archive_type(Some("prod.keys")), ".keys");
    assert_eq!(detect_archive_type(Some("BIOS")), "");
    assert_eq!(detect_archive_type(Some(".hidden")), "");
    assert_eq!(detect_archive_type(None), ".tar.gz");
}

/// A prefix counts as set up once it has content, an empty or missing one runs ON_GAME_INSTALL on the next start
#[test]
fn a_prefix_counts_as_set_up_once_it_has_content() {
    let dir = std::env::temp_dir().join(format!("fream-prefix-set-up-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!prefix_is_set_up(&dir), "missing");
    std::fs::create_dir_all(&dir).unwrap();
    assert!(!prefix_is_set_up(&dir), "empty");
    std::fs::create_dir_all(dir.join("fream-firmware")).unwrap();
    assert!(prefix_is_set_up(&dir), "a half set up prefix counts, so a failed install has to remove it");
    let _ = std::fs::remove_dir_all(&dir);
}
