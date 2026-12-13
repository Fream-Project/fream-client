//! Tests for `src/overlay/host.rs`, included there as child module `tests`

use super::*;
use std::process::Command;

/// Display file with a separate game display
#[test]
fn display_file_with_a_separate_game_display() {
    assert_eq!(
        parse_display_file(":3\n:4\n"),
        Some(GamescopeDisplays { overlay: ":3".into(), game: Some(":4".into()) })
    );
}

/// Display file with one server
#[test]
fn display_file_with_one_server() {
    // gamescope with a single Xwayland, or an older wrapper: the game shares the overlay's display
    assert_eq!(parse_display_file(":2\n\n"), Some(GamescopeDisplays { overlay: ":2".into(), game: None }));
    assert_eq!(parse_display_file(":2"), Some(GamescopeDisplays { overlay: ":2".into(), game: None }));
    assert_eq!(parse_display_file(":2\n:2\n"), Some(GamescopeDisplays { overlay: ":2".into(), game: None }));
    assert_eq!(parse_display_file(""), None);
    assert_eq!(parse_display_file("\n:4\n"), None);
}

/// The wrapper as gamescope runs it: writes both displays, then runs the game on the game's display
#[test]
fn wrapper_script_hands_the_game_its_own_display() {
    let dir = std::env::temp_dir().join(format!("fream-wrapper-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("display");

    let out = Command::new("sh")
        .args(["-c", DISPLAY_WRAPPER_SCRIPT])
        .arg(&file)
        .args(["sh", "-c", "printf '%s' \"$DISPLAY\""])
        .env("DISPLAY", ":3")
        .env("STEAM_GAME_DISPLAY_0", ":4")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), ":4", "the game runs on the second server");
    let written = std::fs::read_to_string(&file).unwrap();
    assert_eq!(parse_display_file(&written), Some(GamescopeDisplays { overlay: ":3".into(), game: Some(":4".into()) }));

    // One server only: the game keeps DISPLAY
    let _ = std::fs::remove_file(&file);
    let out = Command::new("sh")
        .args(["-c", DISPLAY_WRAPPER_SCRIPT])
        .arg(&file)
        .args(["sh", "-c", "printf '%s' \"$DISPLAY\""])
        .env("DISPLAY", ":2")
        .env_remove("STEAM_GAME_DISPLAY_0")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), ":2");
    assert_eq!(
        parse_display_file(&std::fs::read_to_string(&file).unwrap()),
        Some(GamescopeDisplays { overlay: ":2".into(), game: None })
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Manual: in a gamescope with `--xwayland-count 2`, from the second server:
/// `FREAM_TEST_X_DISPLAY=<second> FREAM_TEST_X_ROOT=<first> cargo test finds_gamescope_server_0 -- --ignored`
#[test]
#[ignore]
fn finds_gamescope_server_0() {
    let own = std::env::var("FREAM_TEST_X_DISPLAY").expect("FREAM_TEST_X_DISPLAY");
    let expected = std::env::var("FREAM_TEST_X_ROOT").expect("FREAM_TEST_X_ROOT");
    assert_eq!(crate::overlay::x11::gamescope_root_display(&own), expected);
    assert_eq!(crate::overlay::x11::gamescope_root_display(&expected), expected);
}

/// Reads the display of an xwayland command line
#[test]
fn reads_the_display_of_an_xwayland_command_line() {
    use crate::overlay::x11::parse_xwayland_display;
    assert_eq!(parse_xwayland_display(b"Xwayland\0:2\0-rootless\0-core\0-listenfd\0"), Some(":2".into()));
    assert_eq!(parse_xwayland_display(b"Xwayland\0-rootless\0:13\0"), Some(":13".into()));
    assert_eq!(parse_xwayland_display(b"Xwayland\0-rootless\0:abc\0"), None);
}
