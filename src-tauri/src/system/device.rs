//! This machine's identity towards the server: a device ID generated once and a display name
//!
//! Stored in the app's config folder, `device.json`, not in the storage folder for games: that one can move
//! between machines on an SD card, one ID per machine, the same for every Fream user and server, it is a random
//! UUID, no hardware identifier. Save archives that are kept per device, see `library::save_path` and Remote Play
//! address the device by it, the server stores it with the name, `/api/devices/heartbeat`

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const FILE: &str = "device.json";

/// Device id and name as stored
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct StoredDevice {
    id: String,
    /// Name set by the user, `None` = the host name
    #[serde(default)]
    custom_name: Option<String>,
}

/// Id and shown name of this device
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceIdentity {
    pub id: String,
    pub name: String,
    /// The name was set by the user, else it is the host name
    pub custom_name: bool,
}

static CONFIG_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static CACHE: Mutex<Option<StoredDevice>> = Mutex::new(None);

/// Called once at start with the app's config folder
///
/// # Arguments
/// * `config_dir` - PathBuf
pub fn init(config_dir: PathBuf) {
    if let Ok(mut dir) = CONFIG_DIR.lock() {
        *dir = Some(config_dir);
    }
}

/// This machine's host name, `/etc/hostname`, else `gethostname`
///
/// # Returns
/// Option<String>
pub fn hostname() -> Option<String> {
    let from_file = std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    from_file.or_else(|| {
        let mut buf = [0u8; 256];
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
        if rc != 0 {
            return None;
        }
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let name = String::from_utf8_lossy(&buf[..len]).trim().to_string();
        (!name.is_empty()).then_some(name)
    })
}

/// Helper Method: Reads `dir/device.json`, creating it with a new ID if it is missing or broken
///
/// # Arguments
/// * `dir` - &Path
///
/// # Returns
/// StoredDevice
fn load_or_create(dir: &Path) -> StoredDevice {
    let path = dir.join(FILE);
    if let Some(stored) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<StoredDevice>(&text).ok())
        .filter(|d| uuid::Uuid::parse_str(&d.id).is_ok())
    {
        return stored;
    }
    let created = StoredDevice { id: uuid::Uuid::new_v4().to_string(), custom_name: None };
    save(dir, &created);
    created
}

/// Helper Method: Writes the device file, errors ignored
///
/// # Arguments
/// * `dir` - config folder
/// * `device` - device
fn save(dir: &Path, device: &StoredDevice) {
    let _ = std::fs::create_dir_all(dir);
    if let Ok(text) = serde_json::to_string_pretty(device) {
        if let Err(e) = crate::library::storage::write_atomic(&dir.join(FILE), text.as_bytes()) {
            eprintln!("[Device] cannot store {}: {}", dir.join(FILE).display(), e);
        }
    }
}

/// Helper Method: Stored device, created once
///
/// # Returns
/// StoredDevice
fn stored() -> StoredDevice {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(device) = cache.as_ref() {
        return device.clone();
    }
    let dir = CONFIG_DIR.lock().ok().and_then(|d| d.clone());
    let device = match dir {
        Some(dir) => load_or_create(&dir),
        // Not initialised, tests, or before setup: an ID for this run only
        None => StoredDevice { id: uuid::Uuid::new_v4().to_string(), custom_name: None },
    };
    *cache = Some(device.clone());
    device
}

/// Helper Method: Shown name, custom or host name
///
/// # Arguments
/// * `device` - device
///
/// # Returns
/// DeviceIdentity
fn identity_of(device: &StoredDevice) -> DeviceIdentity {
    match device.custom_name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => DeviceIdentity { id: device.id.clone(), name: name.to_string(), custom_name: true },
        None => DeviceIdentity {
            id: device.id.clone(),
            name: hostname().unwrap_or_else(|| "Fream Device".to_string()),
            custom_name: false,
        },
    }
}

/// Identity of this device
///
/// # Returns
/// DeviceIdentity
pub fn identity() -> DeviceIdentity {
    identity_of(&stored())
}

/// Sets the user's name for this device, empty = back to the host name
///
/// # Arguments
/// * `name` - Option<&str>
///
/// # Returns
/// DeviceIdentity
pub fn set_name(name: Option<&str>) -> DeviceIdentity {
    let mut device = stored();
    device.custom_name = name.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    if let Some(dir) = CONFIG_DIR.lock().ok().and_then(|d| d.clone()) {
        save(&dir, &device);
    }
    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some(device.clone());
    }
    identity_of(&device)
}

/// Identity of this device
///
/// # Returns
/// DeviceIdentity
#[tauri::command]
pub fn get_device_identity() -> DeviceIdentity {
    identity()
}

/// Sets or clears the custom name
///
/// # Arguments
/// * `name` - name, None for the host name
///
/// # Returns
/// DeviceIdentity
#[tauri::command]
pub fn set_device_name(name: Option<String>) -> DeviceIdentity {
    set_name(name.as_deref())
}

#[cfg(test)]
#[path = "../../tests/system/device_test.rs"]
mod tests;
