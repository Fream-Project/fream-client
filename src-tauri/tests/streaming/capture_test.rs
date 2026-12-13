//! Unit tests for `src/streaming/capture.rs`, included there as child module `tests`, so private items are reachable

use super::*;

/// Native elf detection
#[test]
fn native_elf_detection() {
    assert!(is_native_elf(&std::env::current_exe().unwrap()));
    assert!(!is_native_elf(std::path::Path::new("/etc/hostname")));
    assert!(!is_native_elf(std::path::Path::new("/nonexistent/libgstreamer-1.0.so.0")));
}

/// System gstreamer lookup skips appdir
#[test]
fn system_gstreamer_lookup_skips_appdir() {
    // Whatever this machine has: the result must contain the PipeWire plugin and never lie inside APPDIR
    if let Some(dir) = find_system_gstreamer_libdir(std::path::Path::new("/tmp/.mount_none")) {
        assert!(dir.join("gstreamer-1.0/libgstpipewire.so").is_file());
        assert!(find_system_gstreamer_libdir(&dir).is_none_or(|d| !d.starts_with(&dir)));
        eprintln!("system GStreamer: {}", dir.display());
    }
}
