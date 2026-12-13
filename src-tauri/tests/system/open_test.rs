//! Unit tests for `src/system/open.rs`, included there as child module `tests`, so private items are reachable

use super::*;
use std::path::Path;

/// File uri encodes spaces and special characters
#[test]
fn file_uri_encodes_spaces_and_special_characters() {
    assert_eq!(
        file_uri(Path::new("/home/deck/Games/Fream Client/localhost_8080/abc")),
        "file:///home/deck/Games/Fream%20Client/localhost_8080/abc"
    );
    assert_eq!(file_uri(Path::new("/tmp/a#b%c&ü")), "file:///tmp/a%23b%25c%26%C3%BC");
}

/// Opener reports failure and success
#[test]
fn opener_reports_failure_and_success() {
    // `false` exits with 1 at once, `true` with 0
    assert!(run_opener("false", &[], std::ffi::OsStr::new("x")).is_err());
    assert!(run_opener("true", &[], std::ffi::OsStr::new("x")).is_ok());
    assert!(run_opener("fream-no-such-program", &[], std::ffi::OsStr::new("x")).is_err());
}

/// Manual check inside the AppImage environment, or a copy of it: host openers must find the SYSTEM
/// `xdg-open` and inherit nothing that points into the AppImage
/// `APPDIR= <AppImage env> cargo test host_opener_env -- --ignored --nocapture`
#[test]
#[ignore]
fn host_opener_env_is_clean() {
    let appdir = std::env::var("APPDIR").expect("run with the AppImage environment (APPDIR)");
    let out = crate::system::host_env::command("sh")
        .args(["-c", "echo \"xdg-open=$(command -v xdg-open)\"; echo \"LD_LIBRARY_PATH=$LD_LIBRARY_PATH\"; echo \"GDK_BACKEND=$GDK_BACKEND\"; echo \"GTK_THEME=$GTK_THEME\"; echo \"PATH=$PATH\""])
        .output()
        .expect("sh");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    eprintln!("{}", text);
    assert!(!text.contains(&appdir), "AppImage paths leak into host programs");
    assert!(text.contains("GDK_BACKEND=\n") && text.contains("GTK_THEME=\n"));
}

/// Manual check: opens `FREAM_TEST_OPEN_DIR` in the file manager, a window appears
/// `FREAM_TEST_OPEN_DIR=<dir> cargo test opens_folder_live -- --ignored --nocapture`
#[test]
#[ignore]
fn opens_folder_live() {
    let dir = std::env::var("FREAM_TEST_OPEN_DIR").expect("FREAM_TEST_OPEN_DIR");
    let uri = file_uri(Path::new(&dir));
    eprintln!("FileManager1: {:?}", show_folder_dbus(&uri));
    open_folder(Path::new(&dir)).expect("open_folder");
}
