//! Level "native", phase 9c: a plugin's own program, one per platform, shipped in its client part
//!
//! Started only on request of the plugin, after the user accepted that version, from the plugin's cached and
//! checksum-verified file, with its own data folder as working directory, it talks JSON lines: one JSON value per
//! line on stdin, from the plugin and stdout, to the plugin, event `fream://plugin-native`, stderr goes to
//! `<data>/stderr.log`. All helpers end with the client

use super::{cache_root, safe_relative, server_key, valid_id, valid_version_key};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};

const MAX_LINE: usize = 1024 * 1024;

/// Running native helper of a plugin
struct Helper {
    child: Child,
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
}

/// Native helpers of the client plugins
#[derive(Default)]
pub struct NativeHost {
    helpers: Mutex<HashMap<String, Helper>>,
}

impl NativeHost {
    /// Ends every helper, client exit
    pub fn stop_all(&self) {
        if let Ok(mut helpers) = self.helpers.lock() {
            for (_, mut h) in helpers.drain() {
                let _ = h.child.start_kill();
            }
        }
    }
}

/// Line of a helper for the UI
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct NativeEvent {
    id: String,
    line: Option<String>,
    exited: bool,
}

/// `<os>-<arch>` of this client, as plugin.json names the programs, e.g. linux-x86_64
///
/// # Returns
/// String
#[tauri::command]
pub fn plugin_native_platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        other => other,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

/// Starts the plugin's program, no-op if it runs. `sha256`: the server's checksum of exactly this file
///
/// # Arguments
/// * `app` - AppHandle<R>
/// * `host` - State<, NativeHost>
/// * `server` - String
/// * `id` - String
/// * `version_key` - String
/// * `file` - String
/// * `sha256` - String
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn plugin_native_start<R: Runtime>(
    app: AppHandle<R>,
    host: State<'_, NativeHost>,
    server: String,
    id: String,
    version_key: String,
    file: String,
    sha256: String,
) -> Result<(), String> {
    if !valid_id(&id) || !valid_version_key(&version_key) || !safe_relative(&file) {
        return Err("invalid plugin, version or program path".into());
    }
    {
        let mut helpers = host.helpers.lock().map_err(|_| "lock")?;
        if let Some(h) = helpers.get_mut(&id) {
            if matches!(h.child.try_wait(), Ok(None)) {
                return Ok(());
            }
            helpers.remove(&id);
        }
    }
    let root = cache_root(&app).ok_or("no data folder")?;
    let srv = server_key(&server);
    let version_dir = root.join(&srv).join(&id).join(&version_key);
    if !version_dir.join(".complete").is_file() {
        return Err("plugin version not downloaded".into());
    }
    let program = version_dir.join(&file);
    let bytes = std::fs::read(&program).map_err(|_| format!("program {file} missing"))?;
    let actual: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if !actual.eq_ignore_ascii_case(sha256.trim()) {
        return Err("program checksum does not match the server's: refused".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    let data_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugin-data")
        .join(&srv)
        .join(&id);
    std::fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
    let stderr = std::fs::File::create(data_dir.join("stderr.log")).map_err(|e| e.to_string())?;

    let mut child = crate::system::host_env::async_command(&program)
        .current_dir(&data_dir)
        .env("FREAM_PLUGIN_ID", &id)
        .env("FREAM_PLUGIN_DATA", &data_dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(stderr)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot start {file}: {e}"))?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;

    let emitter = app.clone();
    let plugin = id.clone();
    tauri::async_runtime::spawn(async move {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if line.len() > MAX_LINE {
                        // too long: dropped
                        continue;
                    }
                    let text = line.trim_end_matches(['\n', '\r']).to_string();
                    if !text.is_empty() {
                        let _ = emitter.emit("fream://plugin-native", NativeEvent { id: plugin.clone(), line: Some(text), exited: false });
                    }
                }
            }
        }
        let _ = emitter.emit("fream://plugin-native", NativeEvent { id: plugin, line: None, exited: true });
    });

    host.helpers
        .lock()
        .map_err(|_| "lock")?
        .insert(id, Helper { child, stdin: Arc::new(tokio::sync::Mutex::new(stdin)) });
    Ok(())
}

/// Sends one line, a JSON value to the program
///
/// # Arguments
/// * `host` - State<, NativeHost>
/// * `id` - String
/// * `line` - String
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn plugin_native_send(host: State<'_, NativeHost>, id: String, line: String) -> Result<(), String> {
    if line.len() > MAX_LINE || line.contains('\n') || line.contains('\r') {
        return Err("one line of at most 1 MB".into());
    }
    let stdin = {
        let helpers = host.helpers.lock().map_err(|_| "lock")?;
        helpers.get(&id).map(|h| h.stdin.clone()).ok_or("program not running")?
    };
    let mut stdin = stdin.lock().await;
    stdin.write_all(line.as_bytes()).await.map_err(|e| e.to_string())?;
    stdin.write_all(b"\n").await.map_err(|e| e.to_string())?;
    stdin.flush().await.map_err(|e| e.to_string())
}

/// Ends the program, plugin stopped, switched off or declined
///
/// # Arguments
/// * `host` - State<, NativeHost>
/// * `id` - String
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub fn plugin_native_stop(host: State<'_, NativeHost>, id: String) -> Result<(), String> {
    if let Some(mut h) = host.helpers.lock().map_err(|_| "lock")?.remove(&id) {
        let _ = h.child.start_kill();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Platform names match plugin JSON
    #[test]
    fn platform_names_match_plugin_json() {
        let p = plugin_native_platform();
        assert!(["linux", "windows", "macos"].iter().any(|os| p.starts_with(os)), "{p}");
        assert!(p.ends_with("x86_64") || p.ends_with("aarch64"), "{p}");
    }
}
