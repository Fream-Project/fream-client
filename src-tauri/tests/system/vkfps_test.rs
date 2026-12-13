//! Unit tests for `src/system/vkfps.rs`, included there as child module `tests`, so private items are reachable

use super::*;

/// Manifests are valid JSON with distinct names
#[test]
fn manifests_are_valid_json_with_distinct_names() {
    let lib = std::path::Path::new("/home/deck/.cache/fream/vkfps/libfream_vkfps_x86_64.so");
    let a: serde_json::Value = serde_json::from_str(&manifest(lib, "x86_64")).expect("valid JSON");
    let b: serde_json::Value = serde_json::from_str(&manifest(lib, "x86")).expect("valid JSON");
    // The loader stops at the first manifest of a name, also with the wrong bit-type: names must differ
    assert_ne!(a["layer"]["name"], b["layer"]["name"]);
    assert_eq!(a["layer"]["library_path"], lib.display().to_string());
    assert_eq!(a["layer"]["enable_environment"][ENABLE_ENV], "1");
    assert_eq!(a["layer"]["functions"]["vkGetInstanceProcAddr"], "fream_GetInstanceProcAddr");
}

/// Both architectures are embedded
#[test]
fn both_architectures_are_embedded() {
    // build.rs compiles the layer, on this development machine both must exist, ELF 64 / ELF 32
    assert!(libs::X86_64.starts_with(b"\x7fELF\x02"), "64-bit layer missing");
    assert!(libs::X86.starts_with(b"\x7fELF\x01"), "32-bit layer missing");
}

/// Game env switches the layer on
#[test]
fn game_env_switches_the_layer_on() {
    let env = game_env(std::path::Path::new("/tmp/vkfps"));
    assert!(env.iter().any(|(k, v)| k == "VK_ADD_IMPLICIT_LAYER_PATH" && v.starts_with("/tmp/vkfps")));
    assert!(env.contains(&(ENABLE_ENV.to_string(), "1".to_string())));
}

/// Manual: writes the layer files like a game start does. `cargo test vkfps_install_live -- --ignored --nocapture`
#[test]
#[ignore]
fn vkfps_install_live() {
    let dir = install().expect("installed");
    eprintln!("{}", dir.display());
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        eprintln!("  {}", e.file_name().to_string_lossy());
    }
}
