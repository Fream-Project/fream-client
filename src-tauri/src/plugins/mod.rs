//! Client parts of server plugins, phase 9a
//!
//! The client downloads a plugin's client part, `/api/plugins/<id>/client.zip` once per version into
//! `<app local data>/plugins/<server>/<id>/<version key>/` and serves it through the `fream-plugin` scheme:
//! `fream-plugin://localhost/<server>/<id>/<version key>/<file>` (Windows: `http://fream-plugin.localhost/`)
//! Plugin pages run in sandboxed iframes without the app's origin, so they cannot call Tauri commands, they talk to
//! the client only through the `postMessage` bridge of the frontend. Their network access is limited by a
//! Content-Security-Policy built from the `network` list of their `plugin.json`.

pub mod native;

use base64::Engine;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager, Runtime};

pub const SCHEME: &str = "fream-plugin";
/// Room for the zip headers on top of the files, the server limits the files only
const ZIP_OVERHEAD_BYTES: u64 = 1024 * 1024;

/// `<app local data>/plugins`
///
/// # Arguments
/// * `app` - &AppHandle<R>
///
/// # Returns
/// Option<PathBuf>
pub fn cache_root<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    app.path().app_local_data_dir().ok().map(|d| d.join("plugins"))
}

/// Folder name for a server, its URL hashed: no characters a path cannot hold
///
/// # Arguments
/// * `server` - &str
///
/// # Returns
/// String
pub fn server_key(server: &str) -> String {
    let digest = Sha256::digest(server.trim().trim_end_matches('/').as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Plugin id is valid
///
/// # Arguments
/// * `id` - plugin id
///
/// # Returns
/// true for lowercase letters, digits and dashes
pub fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    (2..=40).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Version key is valid
///
/// # Arguments
/// * `key` - version key
///
/// # Returns
/// true for letters, digits, dots and dashes up to 80
pub fn valid_version_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 80 && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
}

/// Helper Method: Server key is valid
///
/// # Arguments
/// * `key` - server key
///
/// # Returns
/// true for 16 hex digits
fn valid_server_key(key: &str) -> bool {
    key.len() == 16 && key.bytes().all(|c| c.is_ascii_hexdigit())
}

/// A relative file path inside a plugin folder: no `..`, no absolute paths, no backslashes
///
/// # Arguments
/// * `path` - &str
///
/// # Returns
/// bool
pub fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// Client plugin in the cache
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CachedPlugin {
    pub id: String,
    pub version_key: String,
    /// Path below the scheme root: `<server>/<id>/<version key>`.
    pub base: String,
}

/// Helper Method: Fully downloaded versions of a plugin
///
/// # Arguments
/// * `dir` - plugin folder
///
/// # Returns
/// List of version keys
fn complete_versions(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.path().join(".complete").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|k| valid_version_key(k))
        .collect()
}

/// `--safe-mode`, or FREAM_SAFE_MODE=1: the client starts without ui plugins, to recover from a broken one
///
/// # Returns
/// bool
#[tauri::command]
pub fn client_safe_mode() -> bool {
    std::env::args().any(|a| a == "--safe-mode")
        || std::env::var("FREAM_SAFE_MODE").map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false)
}

/// Versions of plugins of this server that are completely in the cache
///
/// # Arguments
/// * `app` - AppHandle<R>
/// * `server` - String
///
/// # Returns
/// Vec<CachedPlugin>
#[tauri::command]
pub fn plugin_cached<R: Runtime>(app: AppHandle<R>, server: String) -> Vec<CachedPlugin> {
    let Some(root) = cache_root(&app) else { return Vec::new() };
    let srv = server_key(&server);
    let Ok(entries) = fs::read_dir(root.join(&srv)) else { return Vec::new() };
    let mut result = Vec::new();
    for entry in entries.flatten() {
        let Ok(id) = entry.file_name().into_string() else { continue };
        if !valid_id(&id) {
            continue;
        }
        for key in complete_versions(&entry.path()) {
            result.push(CachedPlugin { base: format!("{srv}/{id}/{key}"), id: id.clone(), version_key: key });
        }
    }
    result.sort_by(|a, b| a.id.cmp(&b.id));
    result
}

/// Download progress of a plugin for the UI
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Progress {
    id: String,
    received: u64,
    total: u64,
}

/// Downloads and unpacks a plugin version, `fream://plugin-progress` while loading, older versions are removed
///
/// # Arguments
/// * `app` - AppHandle<R>
/// * `server` - String
/// * `token` - String
/// * `id` - String
/// * `version_key` - String
/// * `max_bytes` - u64 largest client part, the setting `plugin_client_max_mb` of the server
///
/// # Returns
/// Result<CachedPlugin, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn plugin_install<R: Runtime>(
    app: AppHandle<R>,
    server: String,
    token: String,
    id: String,
    version_key: String,
    max_bytes: u64,
) -> Result<CachedPlugin, String> {
    if !valid_id(&id) || !valid_version_key(&version_key) {
        return Err("invalid plugin id or version".into());
    }
    let root = cache_root(&app).ok_or("no data folder")?;
    let srv = server_key(&server);
    let plugin_dir = root.join(&srv).join(&id);
    let target = plugin_dir.join(&version_key);
    if target.join(".complete").is_file() {
        return Ok(CachedPlugin { base: format!("{srv}/{id}/{version_key}"), id, version_key });
    }
    fs::create_dir_all(&plugin_dir).map_err(|e| e.to_string())?;

    let url = format!("{}/api/plugins/{}/client.zip", server.trim_end_matches('/'), id);
    let mut response = reqwest::Client::new()
        .get(&url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let total = response.content_length().unwrap_or(0);
    let max_download = max_bytes + ZIP_OVERHEAD_BYTES;
    if total > max_download {
        return Err("client part too large".into());
    }
    let mut bytes: Vec<u8> = Vec::with_capacity(total as usize);
    let mut last_emit = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > max_download {
            return Err("client part too large".into());
        }
        let received = bytes.len() as u64;
        if received - last_emit > 64 * 1024 || received == total {
            last_emit = received;
            let _ = app.emit("fream://plugin-progress", Progress { id: id.clone(), received, total });
        }
    }
    let _ = app.emit("fream://plugin-progress", Progress { id: id.clone(), received: bytes.len() as u64, total: bytes.len() as u64 });

    let tmp = plugin_dir.join(format!(".{version_key}.tmp"));
    let _ = fs::remove_dir_all(&tmp);
    unpack(&bytes, &tmp, max_bytes)?;
    let _ = fs::remove_dir_all(&target);
    fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
    fs::File::create(target.join(".complete")).map_err(|e| e.to_string())?;
    // Only the current version stays
    for old in complete_versions(&plugin_dir) {
        if old != version_key {
            let _ = fs::remove_dir_all(plugin_dir.join(old));
        }
    }
    Ok(CachedPlugin { base: format!("{srv}/{id}/{version_key}"), id, version_key })
}

/// Unpacks a zip into `dir`, entries that would leave it are refused, the whole plugin is refused
///
/// # Arguments
/// * `bytes` - &[u8]
/// * `dir` - &Path
/// * `max_bytes` - u64 all unpacked files together
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
pub fn unpack(bytes: &[u8], dir: &Path, max_bytes: u64) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let name = file.name().map_err(|e| e.to_string())?.to_string();
        if file.is_dir() {
            continue;
        }
        if !safe_relative(&name) {
            let _ = fs::remove_dir_all(dir);
            return Err(format!("unsafe path in the client part: {name}"));
        }
        let out = dir.join(&name);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut data = Vec::new();
        file.by_ref().take(max_bytes + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
        total += data.len() as u64;
        if total > max_bytes {
            let _ = fs::remove_dir_all(dir);
            return Err("client part too large when unpacked".into());
        }
        fs::File::create(&out).and_then(|mut f| f.write_all(&data)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Removes every cached version of a plugin, user switched it off, or it is gone from the server
///
/// # Arguments
/// * `app` - AppHandle<R>
/// * `server` - String
/// * `id` - String
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub fn plugin_uninstall<R: Runtime>(app: AppHandle<R>, server: String, id: String) -> Result<(), String> {
    if !valid_id(&id) {
        return Err("invalid plugin id".into());
    }
    let root = cache_root(&app).ok_or("no data folder")?;
    let dir = root.join(server_key(&server)).join(&id);
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Answer of a plugin network call
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpResult {
    status: u16,
    headers: HashMap<String, String>,
    /// Body as base64, binary safe
    body: String,
}

/// HTTP for plugin pages, no CORS limits, the frontend bridge only calls it for addresses the plugin declared
///
/// # Arguments
/// * `url` - String
/// * `method` - String
/// * `headers` - HashMap<String, String>
/// * `body_base64` - Option<String>
///
/// # Returns
/// Result<HttpResult, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn plugin_http(
    url: String,
    method: String,
    headers: HashMap<String, String>,
    body_base64: Option<String>,
) -> Result<HttpResult, String> {
    let method = reqwest::Method::from_bytes(method.to_uppercase().as_bytes()).map_err(|_| "invalid method".to_string())?;
    let parsed = reqwest::Url::parse(&url).map_err(|e| e.to_string())?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err("only http(s)".into());
    }
    let mut request = reqwest::Client::new().request(method, parsed).timeout(std::time::Duration::from_secs(60));
    for (k, v) in headers {
        request = request.header(k, v);
    }
    if let Some(b) = body_base64 {
        request = request.body(base64::engine::general_purpose::STANDARD.decode(b).map_err(|e| e.to_string())?);
    }
    let response = request.send().await.map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_string(), v.to_string())))
        .collect();
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > 50 * 1024 * 1024 {
        return Err("response too large".into());
    }
    Ok(HttpResult { status, headers, body: base64::engine::general_purpose::STANDARD.encode(&bytes) })
}

/// Helper Method: Mime type of a file name
///
/// # Arguments
/// * `path` - file name
///
/// # Returns
/// Mime type
fn mime(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Content-Security-Policy of plugin pages: own files, inline code, and only the declared network addresses
///
/// # Arguments
/// * `network` - &[String]
///
/// # Returns
/// String
pub fn csp(network: &[String]) -> String {
    let own = "fream-plugin: http://fream-plugin.localhost https://fream-plugin.localhost";
    let remote = if network.iter().any(|n| n == "*") {
        "https: http: wss: ws:".to_string()
    } else {
        network
            .iter()
            .filter(|n| n.starts_with("https://") || n.starts_with("http://"))
            .map(|n| {
                let ws = n.replacen("https://", "wss://", 1).replacen("http://", "ws://", 1);
                format!("{n} {ws}")
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    format!(
        "default-src {own} 'unsafe-inline' 'unsafe-eval' data: blob:; connect-src {own} {remote}; \
         img-src {own} data: blob: {remote}; media-src {own} data: blob: {remote}; frame-src {own} {remote}; \
         font-src {own} data:; form-action 'none'"
    )
}

/// Helper Method: Hosts a plugin version may call
///
/// # Arguments
/// * `version_dir` - version folder
///
/// # Returns
/// List of hosts
fn network_of(version_dir: &Path) -> Vec<String> {
    fs::read(version_dir.join("plugin.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("network").and_then(|n| n.as_array()).cloned())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// Helper Method: Protocol answer
///
/// # Arguments
/// * `status` - HTTP status
/// * `mime` - mime type
/// * `body` - content
/// * `csp` - content security policy, None for none
///
/// # Returns
/// Response
fn respond(status: u16, mime: &str, body: Vec<u8>, csp: Option<String>) -> tauri::http::Response<Cow<'static, [u8]>> {
    let mut b = tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Access-Control-Allow-Origin", "*")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-cache");
    if let Some(csp) = csp {
        b = b.header("Content-Security-Policy", csp);
    }
    let empty: &'static [u8] = &[];
    b.body(Cow::<'static, [u8]>::Owned(body)).unwrap_or_else(|_| tauri::http::Response::new(Cow::Borrowed(empty)))
}

/// Serves `/<server>/<id>/<version>/<file>` from the cache, only complete versions
///
/// # Arguments
/// * `app` - &AppHandle<R>
/// * `path` - &str
///
/// # Returns
/// tauri::http::Response<Cow<, [u8]>>
pub fn handle_protocol<R: Runtime>(app: &AppHandle<R>, path: &str) -> tauri::http::Response<Cow<'static, [u8]>> {
    let decoded = percent_decode(path);
    let mut parts = decoded.trim_start_matches('/').splitn(4, '/');
    let (Some(srv), Some(id), Some(key), Some(file)) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return respond(404, "text/plain", b"not found".to_vec(), None);
    };
    let file = file.split(['?', '#']).next().unwrap_or("");
    if !valid_server_key(srv) || !valid_id(id) || !valid_version_key(key) || !safe_relative(file) {
        return respond(404, "text/plain", b"not found".to_vec(), None);
    }
    let Some(root) = cache_root(app) else { return respond(404, "text/plain", b"not found".to_vec(), None) };
    let version_dir = root.join(srv).join(id).join(key);
    if !version_dir.join(".complete").is_file() {
        return respond(404, "text/plain", b"not found".to_vec(), None);
    }
    match fs::read(version_dir.join(file)) {
        Ok(bytes) => {
            let m = mime(file);
            let policy = if m.starts_with("text/html") { Some(csp(&network_of(&version_dir))) } else { None };
            respond(200, m, bytes, policy)
        }
        Err(_) => respond(404, "text/plain", b"not found".to_vec(), None),
    }
}

/// Helper Method: Decodes %XX in a path
///
/// # Arguments
/// * `s` - path
///
/// # Returns
/// Decoded text
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unpacking stops at the limit the server sets
    #[test]
    fn unpacking_stops_at_the_limit_of_the_server() {
        let mut buffer = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buffer);
            zip.start_file("a.bin", zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(&[7u8; 2048]).unwrap();
            zip.finish().unwrap();
        }
        let bytes = buffer.into_inner();
        let dir = std::env::temp_dir().join(format!("fream-plugin-unpack-{}", uuid::Uuid::new_v4().simple()));
        assert!(unpack(&bytes, &dir, 1024).is_err());
        assert!(!dir.exists(), "a refused client part leaves nothing behind");
        unpack(&bytes, &dir, 4096).unwrap();
        assert_eq!(fs::read(dir.join("a.bin")).unwrap().len(), 2048);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Ids keys and paths are strict
    #[test]
    fn ids_keys_and_paths_are_strict() {
        assert!(valid_id("shop") && valid_id("my-plugin2"));
        assert!(!valid_id("a") && !valid_id("Shop") && !valid_id("../x") && !valid_id("-x") && !valid_id(&"a".repeat(41)));
        assert!(valid_version_key("v1.2.0") && valid_version_key(&"a".repeat(64)));
        assert!(!valid_version_key("") && !valid_version_key("../x") && !valid_version_key("a/b"));
        assert!(safe_relative("a.html") && safe_relative("js/app.js"));
        for bad in ["", "/etc/passwd", "../x", "a/../b", "a//b", "./a", "a\\b", "c:x"] {
            assert!(!safe_relative(bad), "{bad}");
        }
        assert_eq!(server_key("https://x.org/"), server_key("https://x.org"));
        assert_eq!(16, server_key("x").len());
    }

    /// Unpacking refuses paths that leave the folder
    #[test]
    fn unpacking_refuses_paths_that_leave_the_folder() {
        let dir = std::env::temp_dir().join(format!("fream-plugin-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut ok = Vec::new();
        {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut ok));
            w.start_file("plugin.json", zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(b"{}").unwrap();
            w.start_file("js/a.js", zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(b"1").unwrap();
            w.finish().unwrap();
        }
        unpack(&ok, &dir.join("good"), 1 << 20).unwrap();
        assert!(dir.join("good/js/a.js").is_file());

        let mut evil = Vec::new();
        {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut evil));
            w.start_file("../escape.txt", zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(b"x").unwrap();
            w.finish().unwrap();
        }
        assert!(unpack(&evil, &dir.join("evil"), 1 << 20).is_err());
        assert!(!dir.join("escape.txt").exists());
        assert!(!dir.join("evil").exists(), "nothing half unpacked stays");
        let _ = fs::remove_dir_all(&dir);
    }

    /// The policy allows only declared addresses
    #[test]
    fn the_policy_allows_only_declared_addresses() {
        let none = csp(&[]);
        assert!(!none.contains("https:") || none.contains("https://fream-plugin.localhost"));
        assert!(!none.contains("https: "));
        let one = csp(&["https://jellyfin.example".to_string()]);
        assert!(one.contains("connect-src") && one.contains("https://jellyfin.example") && one.contains("wss://jellyfin.example"));
        let all = csp(&["*".to_string()]);
        assert!(all.contains("https: http:"));
        assert!(none.contains("form-action 'none'"));
    }

    /// Percent decoding is safe
    #[test]
    fn percent_decoding_is_safe() {
        assert_eq!("a b", percent_decode("a%20b"));
        assert_eq!("../x", percent_decode("%2e%2e/x"));
        assert_eq!("%", percent_decode("%"));
        assert_eq!("%z", percent_decode("%z"));
    }
}
