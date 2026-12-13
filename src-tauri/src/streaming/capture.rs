//! Host: starts the capture helper `fream-capture` and keeps the XDG portal restore token, screen sharing
//!
//! Sources: Remote Play captures the PipeWire node of the game's headless gamescope directly (no portal, no
//! dialog, frames in exactly the viewer's size), screen sharing in a call picks a monitor/window via the portal
//! Every new screen share asks for the monitor/window again, the user may want another one, only restarting
//! the capture of a RUNNING share, codec switch reuses the current selection via the restore token

use std::fs::OpenOptions;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// Path where the XDG Desktop Portal `restore_token` of the current screen share is kept, a codec switch restarts the
/// capture on the same monitor/window without a dialog
///
/// # Returns
/// PathBuf
pub(crate) fn portal_restore_token_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
            PathBuf::from(home).join(".config")
        });
    let dir = base.join("fream");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("portal_restore_token.txt")
}

/// Saved portal token
///
/// # Returns
/// Token, None if none
pub fn load_portal_restore_token() -> Option<String> {
    std::fs::read_to_string(portal_restore_token_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Saves the portal token
///
/// # Arguments
/// * `token` - token
pub fn save_portal_restore_token(token: &str) {
    let trimmed = token.trim();
    if !trimmed.is_empty() {
        let _ = std::fs::write(portal_restore_token_path(), trimmed);
    }
}

/// Log file for the capture helper's errors, stderr: `<storage>/Client/logs/capture/capture-helper.log`
/// (`None` while no storage folder is set up)
///
/// # Returns
/// Option<PathBuf>
pub fn portal_helper_log_path() -> Option<PathBuf> {
    crate::system::client_dir::logs_dir("capture").map(|dir| dir.join("capture-helper.log"))
}

/// Stderr target of the capture helper
///
/// # Returns
/// Stdio
pub(crate) fn portal_helper_log() -> Stdio {
    let Some(path) = portal_helper_log_path() else {
        return Stdio::null();
    };
    // Keep it small: start over once it exceeds 1 MB
    if std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(f) => Stdio::from(f),
        Err(_) => Stdio::null(),
    }
}

/// Helper Method: GStreamer registry cache for the system GStreamer: `~/.cache/fream/gst-registry-system-<arch>.bin`.
///
/// # Returns
/// PathBuf
fn system_gst_registry_path() -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".cache"));
    let dir = base.join("fream");
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("gst-registry-system-{}.bin", std::env::consts::ARCH))
}

/// Reads the helper's first stdout line, status line, byte by byte so no video data is consumed
///
/// # Arguments
/// * `stdout` - &mut std::process::ChildStdout
///
/// # Returns
/// String
pub(crate) fn read_helper_line(stdout: &mut std::process::ChildStdout) -> String {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while stdout.read(&mut byte).unwrap_or(0) == 1 {
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
    }
    String::from_utf8_lossy(&line).trim().to_string()
}

/// Location of the Rust capture helper: `FREAM_CAPTURE_BIN`, next to the Fream executable, bundled sidecar,
/// or, in development builds, the helper crate's own target directory
///
/// # Returns
/// Option<PathBuf>
pub(crate) fn capture_helper_binary() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("FREAM_CAPTURE_BIN") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())) {
        let p = dir.join("fream-capture");
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(debug_assertions)]
    {
        let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fream-capture/target");
        for profile in ["release", "debug"] {
            let p = crate_dir.join(profile).join("fream-capture");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// How the capture helper is started, see [`start_capture_helper`]
#[derive(Clone, Copy)]
enum HelperEnv {
    /// `fream-capture` with the system's GStreamer, AppImage only
    System(&'static SystemGstreamer),
    /// `fream-capture` with the GStreamer it was shipped with, AppImage or simply the system's, no AppImage
    Bundled,
}

/// A GStreamer installation of the host system that can capture PipeWire screencasts
struct SystemGstreamer {
    /// Directory with `libgstreamer-1.0.so.0`, put first in `LD_LIBRARY_PATH`
    libdir: PathBuf,
    /// Plugin registry cache used for it
    registry: PathBuf,
}

/// Helper Method: Inside an AppImage: the system's GStreamer if it has the PipeWire plugin, `pipewiresrc`, else `None`.
/// Outside an AppImage `fream-capture` uses the system's GStreamer anyway. `FREAM_CAPTURE_GST=bundled` turns
/// this off, for debugging
///
/// # Returns
/// Option<&SystemGstreamer>
fn system_gstreamer_for_bundled_helper() -> Option<&'static SystemGstreamer> {
    static CACHE: std::sync::OnceLock<Option<SystemGstreamer>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            let appdir = std::env::var("APPDIR").ok().filter(|d| !d.is_empty())?;
            if std::env::var("FREAM_CAPTURE_GST").is_ok_and(|v| v.eq_ignore_ascii_case("bundled")) {
                rp_log!("[RP-DIAG] FREAM_CAPTURE_GST=bundled: not using the system GStreamer for fream-capture");
                return None;
            }
            let found = find_system_gstreamer_libdir(std::path::Path::new(appdir.trim_end_matches('/')));
            match &found {
                Some(dir) => rp_log!("[RP-DIAG] system GStreamer with PipeWire plugin found in {}", dir.display()),
                None => rp_log!(
                    "[RP-DIAG] no system GStreamer with PipeWire plugin (pipewiresrc) found: fream-capture uses the bundled one"
                ),
            }
            let libdir = found?;
            let registry = system_gst_registry_path();
            Some(SystemGstreamer { libdir, registry })
        })
        .as_ref()
}

/// Helper Method: Library directories where the system's `libgstreamer-1.0.so.0` may live: what the dynamic linker cache
/// knows first, `ldconfig -p`, then the usual locations, Debian/Ubuntu multiarch, Fedora/openSUSE lib64, Arch/SteamOS
/// lib
///
/// # Returns
/// Vec<PathBuf>
fn system_lib_dir_candidates() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for ldconfig in ["ldconfig", "/sbin/ldconfig", "/usr/sbin/ldconfig"] {
        let Ok(out) = crate::system::host_env::command(ldconfig).arg("-p").stdin(Stdio::null()).stderr(Stdio::null()).output()
        else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let line = line.trim();
            if !line.starts_with("libgstreamer-1.0.so.0 ") {
                continue;
            }
            if let Some(dir) = line.rsplit_once("=> ").and_then(|(_, p)| PathBuf::from(p.trim()).parent().map(|d| d.to_path_buf())) {
                dirs.push(dir);
            }
        }
        break;
    }
    let arch = std::env::consts::ARCH;
    for d in [format!("/usr/lib/{arch}-linux-gnu"), "/usr/lib64".into(), "/usr/lib".into(), format!("/lib/{arch}-linux-gnu"), "/lib64".into()] {
        dirs.push(PathBuf::from(d));
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

/// Helper Method: GStreamer plugin folder of the system
///
/// # Arguments
/// * `appdir` - AppImage folder
///
/// # Returns
/// Path, None if not found
fn find_system_gstreamer_libdir(appdir: &std::path::Path) -> Option<PathBuf> {
    system_lib_dir_candidates().into_iter().find(|dir| {
        !dir.starts_with(appdir)
            && is_native_elf(&dir.join("libgstreamer-1.0.so.0"))
            && dir.join("gstreamer-1.0").join("libgstpipewire.so").is_file()
    })
}

/// Helper Method: True if `path` is an ELF shared object for this process' architecture, skips 32-bit multilib copies
///
/// # Arguments
/// * `path` - &std::path::Path
///
/// # Returns
/// bool
fn is_native_elf(path: &std::path::Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut h = [0u8; 20];
    if f.read_exact(&mut h).is_err() || &h[..4] != b"\x7fELF" {
        return false;
    }
    let class_ok = h[4] == if cfg!(target_pointer_width = "64") { 2 } else { 1 };
    let machine = if h[5] == 2 { u16::from_be_bytes([h[18], h[19]]) } else { u16::from_le_bytes([h[18], h[19]]) };
    let expected: Option<u16> = match std::env::consts::ARCH {
        "x86_64" => Some(62),
        "x86" => Some(3),
        "aarch64" => Some(183),
        "arm" => Some(40),
        "riscv64" => Some(243),
        _ => None,
    };
    class_ok && expected.is_none_or(|m| m == machine)
}

/// What the capture helper records
#[derive(Clone, Copy, Debug)]
pub enum CaptureSource {
    /// Screen sharing: a monitor/window chosen via the XDG ScreenCast portal. `reuse_selection` = take the
    /// current share's selection again, restore token, no dialog, `false` = the user picks anew
    Portal { reuse_selection: bool },
    /// Remote Play: the PipeWire video node of the game's headless gamescope and its frame rate, 0 = unlimited
    Node { node_id: u32, max_fps: u32 },
}

/// A running capture helper
pub struct CaptureHelper {
    pub child: std::process::Child,
    pub stdin: std::process::ChildStdin,
    pub stdout: std::process::ChildStdout,
    pub node_id: u32,
    /// Codec the helper ACTUALLY encodes, `jpeg` | `h264`, can differ from the requested one when no
    /// H.264 encoder works on this system
    pub codec: &'static str,
}

/// Starts `fream-capture` for `source`, `codec` = `jpeg` | `h264`, `h264_qp` > 0 = H.264 in constant-quality mode
/// The helper falls back to MJPEG when no H.264 encoder works, see `CaptureHelper::codec`
///
/// # Arguments
/// * `source` - CaptureSource
/// * `initial_bitrate_kbps` - u32
/// * `target_width` - u32
/// * `target_height` - u32
/// * `codec` - &str
/// * `h264_qp` - u32
/// * `res_cap` - Option<(u32, u32)>
///
/// # Returns
/// Result<CaptureHelper, String>
///
/// # Errors
/// Err with the reason when it fails
pub fn start_capture_helper(
    source: CaptureSource,
    initial_bitrate_kbps: u32,
    target_width: u32,
    target_height: u32,
    codec: &str,
    h264_qp: u32,
    res_cap: Option<(u32, u32)>,
) -> Result<CaptureHelper, String> {
    let bin = capture_helper_binary().ok_or_else(|| "capture helper fream-capture not found".to_string())?;
    let restore_token = match source {
        CaptureSource::Portal { reuse_selection: true } => load_portal_restore_token().unwrap_or_default(),
        CaptureSource::Portal { reuse_selection: false } => String::new(),
        CaptureSource::Node { .. } => String::new(),
    };
    rp_log!(
        "[RP-DIAG] capture: starting for {:?} (restore_token_present={}, target={}x{}, codec={})",
        source,
        !restore_token.is_empty(),
        target_width,
        target_height,
        codec
    );

    let spawn = |env: HelperEnv| {
        let mut cmd = match env {
            // Fream's own bundled GStreamer: keep the AppImage environment
            HelperEnv::Bundled => Command::new(&bin),
            // The system's GStreamer: the AppImage environment, bundled plugin paths,  must not leak in
            HelperEnv::System(sys) => {
                let mut c = crate::system::host_env::command(&bin);
                // LD_LIBRARY_PATH beats fream-capture's RUNPATH, $ORIGIN/../lib, so the system's libgstreamer,
                // libpipewire, GLib,  are loaded instead of the bundled ones, own registry file: the bundled
                // GStreamer, WebKit must not share its plugin cache with a different GStreamer version
                c.env_remove("GST_REGISTRY")
                    .env_remove("GST_REGISTRY_1_0")
                    .env("LD_LIBRARY_PATH", &sys.libdir)
                    .env("GST_REGISTRY_1_0", &sys.registry)
                    .env("GST_REGISTRY", &sys.registry);
                c
            }
        };
        if let CaptureSource::Node { node_id, max_fps } = source {
            cmd.env("FREAM_PIPEWIRE_NODE", node_id.to_string()).env("FREAM_MAX_FPS", max_fps.to_string());
        } else {
            cmd.env_remove("FREAM_PIPEWIRE_NODE").env_remove("FREAM_MAX_FPS");
        }
        cmd.env("FREAM_INIT_KBPS", initial_bitrate_kbps.to_string())
            .env("FREAM_TARGET_W", target_width.max(640).to_string())
            .env("FREAM_TARGET_H", target_height.max(360).to_string())
            .env("FREAM_SOURCE_TYPES", "3")
            .env("FREAM_RESTORE_TOKEN", &restore_token)
            .env("FREAM_CODEC", if codec == "h264" { "h264" } else { "jpeg" })
            .env("FREAM_H264_QP", h264_qp.min(51).to_string())
            .env("FREAM_RES_CAP", res_cap.map(|(w, h)| format!("{}x{}", w, h)).unwrap_or_default())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(portal_helper_log())
            .spawn()
    };

    // Inside an AppImage first with the SYSTEM's GStreamer (its PipeWire plugin must match both the running
    // PipeWire and the GStreamer core, a bundled copy only matches systems with the same versions), then with
    // the bundled GStreamer, a cancelled portal dialog is final, no second dialog
    let mut envs = Vec::new();
    if let Some(sys) = system_gstreamer_for_bundled_helper() {
        envs.push(HelperEnv::System(sys));
    }
    envs.push(HelperEnv::Bundled);
    let mut last_error = "capture helper could not be started".to_string();
    for env in envs {
        let label = match env {
            HelperEnv::System(sys) => format!("system GStreamer from {}", sys.libdir.display()),
            HelperEnv::Bundled => "bundled GStreamer".to_string(),
        };
        let mut child = match spawn(env) {
            Ok(c) => c,
            Err(e) => {
                rp_log!("[RP-DIAG] fream-capture ({}, {}) could not be started: {}", bin.display(), label, e);
                last_error = e.to_string();
                continue;
            }
        };
        let (Some(stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            continue;
        };
        let line = read_helper_line(&mut stdout);
        if line.is_empty() || line.starts_with("ERR:GStreamer") {
            let _ = child.kill();
            let _ = child.wait();
            rp_log!("[RP-DIAG] fream-capture ({}, {}) unusable ({:?})", bin.display(), label, line);
            last_error = format!("capture helper unusable ({})", line);
            continue;
        }
        if let Some(reason) = line.strip_prefix("ERR:") {
            let _ = child.kill();
            let _ = child.wait();
            rp_log!("[RP-DIAG] capture FAILED ({:?}): {}", source, reason);
            return Err(reason.to_string());
        }

        let mut node_id: Option<u32> = None;
        let mut used_codec: &'static str = "jpeg";
        for field in line.split_whitespace() {
            if let Some(rest) = field.strip_prefix("NODE_ID:") {
                node_id = rest.parse().ok();
            } else if let Some(tok) = field.strip_prefix("TOKEN:") {
                save_portal_restore_token(tok);
            } else if let Some(c) = field.strip_prefix("CODEC:") {
                used_codec = if c.starts_with("h264") { "h264" } else { "jpeg" };
                rp_log!("[RP-DIAG] capture helper: fream-capture ({}), video codec = {} (requested {})", label, c, codec);
            }
        }
        let Some(node_id) = node_id else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("unexpected capture helper output: {}", line));
        };
        return Ok(CaptureHelper { child, stdin, stdout, node_id, codec: used_codec });
    }
    Err(last_error)
}

/// Kills the capture processes
///
/// # Arguments
/// * `pids` - tracked pids
pub fn kill_tracked_stream_pids(pids: &Arc<Mutex<Vec<u32>>>) {
    if let Ok(mut guard) = pids.lock() {
        for pid in guard.drain(..) {
            if pid > 0 {
                unsafe {
                    let _ = libc::kill(pid as i32, libc::SIGKILL);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/streaming/capture_test.rs"]
mod tests;
