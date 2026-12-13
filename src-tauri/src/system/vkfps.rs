//! Fream's frame time layer for the in-game overlay's FPS, Vulkan implicit layer, source `vkfps/fream_vkfps.c`
//!
//! The libraries, x86_64 and x86 are compiled by `build.rs` and embedded, at a game start with overlay they are
//! written to `~/.cache/fream/vkfps/` with one manifest per architecture (different layer names: the loader stops
//! at the first manifest of a name, also when its library has the wrong bit-type - measured), the game gets
//! `VK_ADD_IMPLICIT_LAYER_PATH` and `FREAM_VKFPS=1`, the layer's enable switch, everything else on the system
//! never loads it. The layer sends one message per present into the queue read by `system::perf`.

use std::path::PathBuf;

mod libs {
    include!(concat!(env!("OUT_DIR"), "/vkfps_libs.rs"));
}

/// System V message queue of the layer, "FRM1", must match `FREAM_VKFPS_KEY` in the C source
pub const QUEUE_KEY: libc::key_t = 0x4652_4d31;
/// The layer's enable variable, manifest `enable_environment`
pub const ENABLE_ENV: &str = "FREAM_VKFPS";

/// Writes the layer files, if changed and returns their directory
///
/// # Returns
/// Option<PathBuf>
pub fn install() -> Option<PathBuf> {
    let dir = cache_dir()?.join("fream").join("vkfps");
    std::fs::create_dir_all(&dir).ok()?;
    let mut any = false;
    for (bytes, arch) in [(libs::X86_64, "x86_64"), (libs::X86, "x86")] {
        if bytes.is_empty() {
            continue;
        }
        let lib = dir.join(format!("libfream_vkfps_{arch}.so"));
        write_if_changed(&lib, bytes)?;
        write_if_changed(&dir.join(format!("FreamFrametime.{arch}.json")), manifest(&lib, arch).as_bytes())?;
        any = true;
    }
    any.then_some(dir)
}

/// Environment for the game: the layer's directory added to the loader's implicit layers, and switched on
///
/// # Arguments
/// * `dir` - &std::path::Path
///
/// # Returns
/// Vec<(String, String)>
pub fn game_env(dir: &std::path::Path) -> Vec<(String, String)> {
    let mut path = dir.display().to_string();
    if let Ok(existing) = std::env::var("VK_ADD_IMPLICIT_LAYER_PATH") {
        if !existing.is_empty() {
            path = format!("{path}:{existing}");
        }
    }
    vec![("VK_ADD_IMPLICIT_LAYER_PATH".to_string(), path), (ENABLE_ENV.to_string(), "1".to_string())]
}

/// Vulkan layer manifest
///
/// # Arguments
/// * `lib` - &std::path::Path
/// * `arch` - &str
///
/// # Returns
/// String
pub(crate) fn manifest(lib: &std::path::Path, arch: &str) -> String {
    let path = serde_json::to_string(&lib.display().to_string()).unwrap_or_default();
    format!(
        r#"{{
  "file_format_version": "1.0.0",
  "layer": {{
    "name": "VK_LAYER_FREAM_frametime_{arch}",
    "type": "GLOBAL",
    "library_path": {path},
    "api_version": "1.3.0",
    "implementation_version": "1",
    "description": "Fream: frame times for the in-game overlay",
    "functions": {{ "vkGetInstanceProcAddr": "fream_GetInstanceProcAddr", "vkGetDeviceProcAddr": "fream_GetDeviceProcAddr" }},
    "enable_environment": {{ "{ENABLE_ENV}": "1" }},
    "disable_environment": {{ "FREAM_VKFPS_DISABLE": "1" }}
  }}
}}
"#
    )
}

/// Helper Method: Writes a file if its content changed
///
/// # Arguments
/// * `path` - file
/// * `bytes` - content
///
/// # Returns
/// Some when written or same
fn write_if_changed(path: &std::path::Path, bytes: &[u8]) -> Option<()> {
    if std::fs::read(path).ok().as_deref() == Some(bytes) {
        return Some(());
    }
    // Write next to it and rename: a game loading the old file meanwhile never sees half a library
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).ok()?;
    std::fs::rename(&tmp, path).ok()
}

/// Helper Method: Cache folder of the layer
///
/// # Returns
/// PathBuf, None without home
fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
}

#[cfg(test)]
#[path = "../../tests/system/vkfps_test.rs"]
mod tests;
