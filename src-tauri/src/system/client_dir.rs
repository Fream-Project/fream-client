//! The client's own folder inside the storage folder the user set up: `<storage>/Client/`.
//!
//! Everything the client writes about itself lives there instead of somewhere in the system, logs sorted by
//! kind: `Client/logs/stream/`, `Client/logs/capture/`,  The storage folder is only known to the UI
//! (picked in the settings), which reports it with `set_client_storage_root` at start and on every change
//! Until then nothing is written to a file, log lines still go to stdout

use std::path::PathBuf;
use std::sync::RwLock;

pub const CLIENT_DIR: &str = "Client";

static STORAGE_ROOT: RwLock<Option<PathBuf>> = RwLock::new(None);

/// `<storage>/Client`, or `None` while no storage folder is set up
///
/// # Returns
/// Option<PathBuf>
pub fn client_dir() -> Option<PathBuf> {
    STORAGE_ROOT.read().ok()?.as_ref().map(|root| root.join(CLIENT_DIR))
}

/// `<storage>/Client/logs/<kind>`, created, or `None` while no storage folder is set up
///
/// # Arguments
/// * `kind` - &str
///
/// # Returns
/// Option<PathBuf>
pub fn logs_dir(kind: &str) -> Option<PathBuf> {
    let dir = client_dir()?.join("logs").join(kind);
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Remembers the storage root
///
/// # Arguments
/// * `base_path` - storage root
pub fn set_storage_root(base_path: &str) {
    let trimmed = base_path.trim();
    let root = (!trimmed.is_empty()).then(|| PathBuf::from(trimmed));
    if let Ok(mut guard) = STORAGE_ROOT.write() {
        *guard = root;
    }
}

/// The UI reports the storage folder, empty = none set up
///
/// # Arguments
/// * `base_path` - String
#[tauri::command]
pub fn set_client_storage_root(base_path: String) {
    set_storage_root(&base_path);
}

#[cfg(test)]
#[path = "../../tests/system/client_dir_test.rs"]
mod tests;
