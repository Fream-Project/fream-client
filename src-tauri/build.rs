use std::path::{Path, PathBuf};
use std::process::Command;

/// Tauri build steps
fn main() {
    build_vkfps_layer();
    tauri_build::build();
}

/// Helper Method: Compiles the frame time layer, `vkfps/fream_vkfps.c` for x86_64 and x86 and lets the app embed both
/// (`$OUT_DIR/vkfps_libs.rs`, see `system::vkfps`). A build machine without a C compiler, Vulkan headers or 32-bit
/// support still builds Fream: the missing library is embedded empty and that architecture gets no FPS
fn build_vkfps_layer() {
    let src = Path::new("vkfps/fream_vkfps.c");
    println!("cargo:rerun-if-changed={}", src.display());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let mut lines = Vec::new();
    for (bits, name) in [("64", "X86_64"), ("32", "X86")] {
        let lib = out.join(format!("libfream_vkfps_{bits}.so"));
        let ok = Command::new(&cc)
            .args([&format!("-m{bits}"), "-O2", "-shared", "-fPIC", "-fvisibility=hidden", "-o"])
            .arg(&lib)
            .arg(src)
            .arg("-lpthread")
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            lines.push(format!("pub const {name}: &[u8] = include_bytes!({:?});", lib.display().to_string()));
        } else {
            println!("cargo:warning=frame time layer ({bits}-bit) not built: no FPS for {bits}-bit games");
            lines.push(format!("pub const {name}: &[u8] = &[];"));
        }
    }
    std::fs::write(out.join("vkfps_libs.rs"), lines.join("\n") + "\n").unwrap();
}
