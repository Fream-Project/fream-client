//! Cloud saves: every save entry of a game, see `save_path` is its own archive in the cloud with its own hash and
//! conflict check, a setup only synchronises the entries it has
//!
//! When: before the game starts (after the prefix exists, before the plan's `ON_GAME_START` steps, so a download
//! never overwrites what the plan prepares), after it ended, and by hand on the game page, a conflict (both sides
//! changed since the last sync) is never decided here: before the start it goes back to the caller
//! (`LaunchError::SaveConflict`), after the end the entry is marked and not uploaded until the user decides

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use reqwest::multipart;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use walkdir::WalkDir;

use crate::library::config::{ConfigStore, Scope};
use crate::library::execution::{ExecutionContext, ExecutionPlan};
use crate::library::save_path::{self, ResolvedEntry, SaveBinding, SaveEntryError, SaveEntryKind, SaveSlot};

/// Hash of "nothing saved", missing / empty folder or file: MD5 of zero bytes
pub const EMPTY_HASH: &str = "d41d8cd98f00b204e9800998ecf8427e";

/// Local sync state of one archive, key: `SaveSlot::key`, kept per game: a GLOBAL archive has one local copy per
/// game, each with its own state
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntrySyncState {
    /// Content hash at the last successful sync
    #[serde(default)]
    pub last_sync_hash: Option<String>,
    /// A conflict was not decided, no answer before the start, or found after the end: not uploaded until the
    /// user decides
    #[serde(default)]
    pub conflict_pending: bool,
}

/// The user's decision for an entry in conflict
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SaveResolution {
    /// Keep the local content and upload it
    Local,
    /// Replace the local content with the cloud's
    Cloud,
    /// Do not sync now, the conflict stays, no upload after the game
    Skip,
}

/// When saves are synced
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncPhase {
    BeforeStart,
    AfterEnd,
    Manual,
}

/// Result of syncing one entry
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum EntrySyncStatus {
    UpToDate,
    Uploaded,
    Downloaded,
    /// Not synchronised now, decision "skip".
    Skipped,
    /// Both sides changed, before the start / by hand: waits for a decision, after the end: marked, not uploaded
    #[serde(rename_all = "camelCase")]
    Conflict {
        local_hash: String,
        remote_hash: String,
        remote_modified: String,
        remote_device_name: Option<String>,
        /// Marked to be decided later, the game ended / started without a decision
        pending: bool,
    },
    /// The entry cannot be used, placeholder, path
    #[serde(rename_all = "camelCase")]
    Invalid { error: SaveEntryError },
    #[serde(rename_all = "camelCase")]
    Error { message: String },
}

/// Sync result of an entry
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntrySyncResult {
    pub entry: ResolvedEntry,
    pub status: EntrySyncStatus,
}

/// Sync result of all entries of a game
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub entries: Vec<EntrySyncResult>,
}

impl SyncReport {
    /// Entries waiting for a decision, not those marked for later
    ///
    /// # Returns
    /// Vec<&EntrySyncResult>
    pub fn open_conflicts(&self) -> Vec<&EntrySyncResult> {
        self.entries
            .iter()
            .filter(|e| matches!(e.status, EntrySyncStatus::Conflict { pending: false, .. }))
            .collect()
    }
}

/// One version of an archive as the server lists it, `/api/user/save-games`
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteVersion {
    #[serde(rename = "saveGameUUID")]
    pub id: String,
    pub binding: SaveBinding,
    #[serde(default)]
    pub share_key: Option<String>,
    pub entry_name: String,
    #[serde(default)]
    pub slot_device_id: Option<String>,
    pub kind: SaveEntryKind,
    #[serde(default)]
    pub modified: String,
    #[serde(default)]
    pub checksum: Option<String>,
    #[serde(default)]
    pub device_name: Option<String>,
}

impl RemoteVersion {
    /// Version belongs to a slot
    ///
    /// # Arguments
    /// * `slot` - slot of the entry
    ///
    /// # Returns
    /// true if same binding and key
    pub fn belongs_to(&self, slot: &SaveSlot) -> bool {
        self.binding == slot.binding
            && self.share_key == slot.share_key
            && self.entry_name == slot.entry_name
            && self.slot_device_id == slot.device_id
    }
}

/// What an upload sends besides the zip
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    pub slot: SaveSlot,
    pub kind: SaveEntryKind,
    pub checksum: String,
}

/// The server's archive store, behind a trait for the tests
#[allow(async_fn_in_trait)]
pub trait SaveCloud {
    /// Helper Method: All versions of the game's archives, GAME, GROUP of this game, all GLOBAL ones
    ///
    /// # Returns
    /// Result<Vec<RemoteVersion>, String>
    ///
    /// # Errors
    /// Err with the reason when it fails
    async fn list(&self) -> Result<Vec<RemoteVersion>, String>;
    /// Helper Method: Loads a version
    ///
    /// # Arguments
    /// * `version_id` - id of the version
    ///
    /// # Returns
    /// Zip bytes
    ///
    /// # Errors
    /// Err when the server fails
    async fn download(&self, version_id: &str) -> Result<Vec<u8>, String>;
    /// Helper Method: Uploads a new version
    ///
    /// # Arguments
    /// * `upload` - entry data
    /// * `zip` - zip bytes
    ///
    /// # Returns
    /// Ok when stored
    ///
    /// # Errors
    /// Err when the server fails
    async fn upload(&self, upload: &Upload, zip: Vec<u8>) -> Result<(), String>;
}

// Content: hash, pack, unpack

/// Helper Method: Files below a folder, sorted
///
/// # Arguments
/// * `dir` - folder
///
/// # Returns
/// Relative name and path per file
fn files_below(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut files: Vec<(String, PathBuf)> = WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .filter_map(|e| {
            let relative = e.path().strip_prefix(dir).ok()?.to_string_lossy().replace('\\', "/");
            Some((relative, e.path().to_path_buf()))
        })
        .collect();
    files.sort();
    files
}

/// Hash of an entry's content, folder: every file with its relative path, a rename is a change, missing or
/// empty: `EMPTY_HASH`.
///
/// # Arguments
/// * `path` - &Path
/// * `kind` - SaveEntryKind
///
/// # Returns
/// Result<String, String>
///
/// # Errors
/// Err with the reason when it fails
pub fn content_hash(path: &Path, kind: SaveEntryKind) -> Result<String, String> {
    match kind {
        SaveEntryKind::File => {
            if !path.is_file() {
                return Ok(EMPTY_HASH.to_string());
            }
            let mut ctx = md5::Context::new();
            let mut file = File::open(path).map_err(|e| format!("{}: {}", path.display(), e))?;
            std::io::copy(&mut file, &mut ctx).map_err(|e| format!("{}: {}", path.display(), e))?;
            Ok(format!("{:x}", ctx.compute()))
        }
        SaveEntryKind::Directory => {
            let files = if path.is_dir() { files_below(path) } else { Vec::new() };
            if files.is_empty() {
                return Ok(EMPTY_HASH.to_string());
            }
            let mut ctx = md5::Context::new();
            for (relative, file_path) in files {
                ctx.consume(relative.as_bytes());
                ctx.consume([0u8]);
                let mut file = File::open(&file_path).map_err(|e| format!("{}: {}", file_path.display(), e))?;
                ctx.consume(file.metadata().map(|m| m.len()).unwrap_or(0).to_le_bytes());
                std::io::copy(&mut file, &mut ctx).map_err(|e| format!("{}: {}", file_path.display(), e))?;
            }
            Ok(format!("{:x}", ctx.compute()))
        }
    }
}

/// Zip of an entry's content, folder: its files relative to it, file: one entry with its name
///
/// # Arguments
/// * `path` - &Path
/// * `kind` - SaveEntryKind
///
/// # Returns
/// Result<Vec<u8>, String>
///
/// # Errors
/// Err with the reason when it fails
pub fn pack(path: &Path, kind: SaveEntryKind) -> Result<Vec<u8>, String> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let files: Vec<(String, PathBuf)> = match kind {
            SaveEntryKind::File if path.is_file() => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
                vec![(name, path.to_path_buf())]
            }
            SaveEntryKind::File => Vec::new(),
            SaveEntryKind::Directory if path.is_dir() => files_below(path),
            SaveEntryKind::Directory => Vec::new(),
        };
        for (name, file_path) in files {
            zip.start_file(name, options).map_err(|e| e.to_string())?;
            let mut file = File::open(&file_path).map_err(|e| format!("{}: {}", file_path.display(), e))?;
            std::io::copy(&mut file, &mut zip).map_err(|e| e.to_string())?;
        }
        zip.finish().map_err(|e| e.to_string())?;
    }
    Ok(buffer.into_inner())
}

/// Helper Method: Path next to a target with a tag
///
/// # Arguments
/// * `target` - file or folder
/// * `tag` - name suffix
///
/// # Returns
/// PathBuf next to the target
///
/// # Errors
/// Err when it has no parent
fn sibling(target: &Path, tag: &str) -> Result<PathBuf, String> {
    let parent = target.parent().ok_or_else(|| format!("{} has no parent folder", target.display()))?;
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(parent.join(format!(".{}.fream-{}-{}", name, tag, uuid::Uuid::new_v4().simple())))
}

/// Replaces an entry's content with the zip's, written next to the target first and moved into place, so a
/// broken download never leaves half a save, a file entry replaces only that file, never its folder
///
/// # Arguments
/// * `zip_bytes` - &[u8]
/// * `target` - &Path
/// * `kind` - SaveEntryKind
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
pub fn unpack(zip_bytes: &[u8], target: &Path, kind: SaveEntryKind) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).map_err(|e| e.to_string())?;
    let parent = target.parent().ok_or_else(|| format!("{} has no parent folder", target.display()))?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {}", parent.display(), e))?;

    match kind {
        SaveEntryKind::File => {
            let mut content: Option<Vec<u8>> = None;
            for i in 0..archive.len() {
                let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
                if file.is_dir() || file.enclosed_name().is_none() {
                    continue;
                }
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                content = Some(bytes);
                break;
            }
            match content {
                // Nothing in the cloud: no file here either
                None => {
                    if target.is_file() {
                        std::fs::remove_file(target).map_err(|e| format!("{}: {}", target.display(), e))?;
                    }
                }
                Some(bytes) => {
                    let temp = sibling(target, "new")?;
                    let written = File::create(&temp).and_then(|mut f| f.write_all(&bytes).and_then(|_| f.sync_all()));
                    if let Err(e) = written {
                        let _ = std::fs::remove_file(&temp);
                        return Err(format!("{}: {}", temp.display(), e));
                    }
                    std::fs::rename(&temp, target).map_err(|e| {
                        let _ = std::fs::remove_file(&temp);
                        format!("{}: {}", target.display(), e)
                    })?;
                }
            }
            Ok(())
        }
        SaveEntryKind::Directory => {
            let fresh = sibling(target, "new")?;
            let mut extract = || -> Result<(), String> {
                std::fs::create_dir_all(&fresh).map_err(|e| format!("{}: {}", fresh.display(), e))?;
                for i in 0..archive.len() {
                    let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
                    // Names leaving the folder, "../x", "/x" are skipped
                    let Some(relative) = file.enclosed_name().map(|p| p.to_path_buf()) else { continue };
                    let out = fresh.join(relative);
                    if file.is_dir() {
                        std::fs::create_dir_all(&out).map_err(|e| format!("{}: {}", out.display(), e))?;
                        continue;
                    }
                    if let Some(p) = out.parent() {
                        std::fs::create_dir_all(p).map_err(|e| format!("{}: {}", p.display(), e))?;
                    }
                    let mut out_file = File::create(&out).map_err(|e| format!("{}: {}", out.display(), e))?;
                    std::io::copy(&mut file, &mut out_file).map_err(|e| e.to_string())?;
                }
                Ok(())
            };
            if let Err(e) = extract() {
                let _ = std::fs::remove_dir_all(&fresh);
                return Err(e);
            }
            let old = sibling(target, "old")?;
            let had_old = target.exists();
            if had_old {
                std::fs::rename(target, &old).map_err(|e| {
                    let _ = std::fs::remove_dir_all(&fresh);
                    format!("{}: {}", target.display(), e)
                })?;
            }
            if let Err(e) = std::fs::rename(&fresh, target) {
                if had_old {
                    let _ = std::fs::rename(&old, target);
                }
                let _ = std::fs::remove_dir_all(&fresh);
                return Err(format!("{}: {}", target.display(), e));
            }
            if had_old {
                if old.is_dir() {
                    let _ = std::fs::remove_dir_all(&old);
                } else {
                    let _ = std::fs::remove_file(&old);
                }
            }
            Ok(())
        }
    }
}

// Decision and sync

/// What syncing an entry has to do
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncAction {
    UpToDate,
    Upload,
    Download,
    Conflict,
}

/// What to do with one entry. `remote`: hash of the newest cloud version
///
/// # Arguments
/// * `local` - &str
/// * `last_sync` - Option<&str>
/// * `remote` - Option<&str>
/// * `resolution` - Option<SaveResolution>
///
/// # Returns
/// SyncAction
pub fn decide(local: &str, last_sync: Option<&str>, remote: Option<&str>, resolution: Option<SaveResolution>) -> SyncAction {
    match resolution {
        Some(SaveResolution::Local) => {
            return if remote == Some(local) || (remote.is_none() && local == EMPTY_HASH) {
                SyncAction::UpToDate
            } else {
                SyncAction::Upload
            };
        }
        Some(SaveResolution::Cloud) => {
            return if remote.is_none() || remote == Some(local) { SyncAction::UpToDate } else { SyncAction::Download };
        }
        Some(SaveResolution::Skip) | None => {}
    }
    let Some(remote) = remote else {
        return if local == EMPTY_HASH { SyncAction::UpToDate } else { SyncAction::Upload };
    };
    if remote == local {
        SyncAction::UpToDate
    } else if local == EMPTY_HASH || last_sync == Some(local) {
        // Nothing here yet, or unchanged here since the last sync: the cloud is newer
        SyncAction::Download
    } else if last_sync == Some(remote) {
        // Unchanged in the cloud since the last sync: this side is newer
        SyncAction::Upload
    } else {
        SyncAction::Conflict
    }
}

/// Helper Method: Newest version of a slot
///
/// # Arguments
/// * `versions` - all versions
/// * `slot` - slot
///
/// # Returns
/// Version, None if none
fn newest<'a>(versions: &'a [RemoteVersion], slot: &SaveSlot) -> Option<&'a RemoteVersion> {
    versions.iter().filter(|v| v.belongs_to(slot)).max_by(|a, b| a.modified.cmp(&b.modified))
}

/// Synchronises `entries` with the cloud and updates `state`, key: slot key. `resolutions`: by entry name
///
/// # Arguments
/// * `cloud` - &C
/// * `entries` - &[ResolvedEntry]
/// * `state` - &mut BTreeMap<String, EntrySyncState>
/// * `phase` - SyncPhase
/// * `resolutions` - &HashMap<String, SaveResolution>
///
/// # Returns
/// SyncReport
pub async fn sync_entries<C: SaveCloud>(
    cloud: &C,
    entries: &[ResolvedEntry],
    state: &mut BTreeMap<String, EntrySyncState>,
    phase: SyncPhase,
    resolutions: &HashMap<String, SaveResolution>,
) -> SyncReport {
    let mut report = SyncReport::default();
    let result = |entry: &ResolvedEntry, status| EntrySyncResult { entry: entry.clone(), status };
    if entries.iter().all(|e| e.usable().is_none()) {
        for entry in entries {
            let error = entry.error.clone().unwrap_or(SaveEntryError::NeedsExecutor);
            report.entries.push(result(entry, EntrySyncStatus::Invalid { error }));
        }
        return report;
    }
    let versions = match cloud.list().await {
        Ok(v) => v,
        Err(message) => {
            for entry in entries {
                let status = match &entry.error {
                    Some(error) => EntrySyncStatus::Invalid { error: error.clone() },
                    None => EntrySyncStatus::Error { message: message.clone() },
                };
                report.entries.push(result(entry, status));
            }
            return report;
        }
    };

    for entry in entries {
        let Some((path, slot)) = entry.usable() else {
            let error = entry.error.clone().unwrap_or(SaveEntryError::NeedsExecutor);
            report.entries.push(result(entry, EntrySyncStatus::Invalid { error }));
            continue;
        };
        let status = sync_one(cloud, entry, path, slot, &versions, state, phase, resolutions.get(&entry.name).copied()).await;
        report.entries.push(result(entry, status));
    }
    report
}

/// Helper Method: Syncs one entry, upload, restore or conflict
///
/// # Arguments
/// * `cloud` - archive store
/// * `entry` - resolved entry
/// * `path` - local path
/// * `slot` - slot
/// * `versions` - all versions
/// * `state` - local sync state
/// * `phase` - before start or after end
/// * `resolution` - choice of the user on a conflict
///
/// # Returns
/// EntrySyncStatus
#[allow(clippy::too_many_arguments)]
async fn sync_one<C: SaveCloud>(
    cloud: &C,
    entry: &ResolvedEntry,
    path: &Path,
    slot: &SaveSlot,
    versions: &[RemoteVersion],
    state: &mut BTreeMap<String, EntrySyncState>,
    phase: SyncPhase,
    resolution: Option<SaveResolution>,
) -> EntrySyncStatus {
    let key = slot.key();
    let current = state.get(&key).cloned().unwrap_or_default();
    let latest = newest(versions, slot);
    if let Some(latest) = latest {
        if latest.kind != entry.kind {
            return EntrySyncStatus::Error {
                message: format!("KIND_MISMATCH: cloud has {}, entry is {}", latest.kind.as_str(), entry.kind.as_str()),
            };
        }
    }
    let local = match content_hash(path, entry.kind) {
        Ok(hash) => hash,
        Err(message) => return EntrySyncStatus::Error { message },
    };
    let remote_hash = latest.map(|v| v.checksum.clone().unwrap_or_default());
    let conflict = |pending: bool| EntrySyncStatus::Conflict {
        local_hash: local.clone(),
        remote_hash: remote_hash.clone().unwrap_or_default(),
        remote_modified: latest.map(|v| v.modified.clone()).unwrap_or_default(),
        remote_device_name: latest.and_then(|v| v.device_name.clone()),
        pending,
    };

    // A marked conflict is only resolved by a decision, until then nothing is uploaded
    if current.conflict_pending && resolution.is_none() {
        let action = decide(&local, current.last_sync_hash.as_deref(), remote_hash.as_deref(), None);
        if action == SyncAction::UpToDate {
            state.insert(key, EntrySyncState { last_sync_hash: Some(local), conflict_pending: false });
            return EntrySyncStatus::UpToDate;
        }
        return conflict(phase == SyncPhase::AfterEnd);
    }
    if resolution == Some(SaveResolution::Skip) {
        let action = decide(&local, current.last_sync_hash.as_deref(), remote_hash.as_deref(), None);
        if action != SyncAction::UpToDate {
            state.insert(key, EntrySyncState { conflict_pending: true, ..current });
        }
        return EntrySyncStatus::Skipped;
    }

    match decide(&local, current.last_sync_hash.as_deref(), remote_hash.as_deref(), resolution) {
        SyncAction::UpToDate => {
            state.insert(key, EntrySyncState { last_sync_hash: Some(local), conflict_pending: false });
            EntrySyncStatus::UpToDate
        }
        SyncAction::Conflict => {
            if phase == SyncPhase::AfterEnd {
                state.insert(key, EntrySyncState { conflict_pending: true, ..current });
                conflict(true)
            } else {
                conflict(false)
            }
        }
        SyncAction::Upload => {
            let zip = match pack(path, entry.kind) {
                Ok(zip) => zip,
                Err(message) => return EntrySyncStatus::Error { message },
            };
            let upload = Upload { slot: slot.clone(), kind: entry.kind, checksum: local.clone() };
            match cloud.upload(&upload, zip).await {
                Ok(()) => {
                    state.insert(key, EntrySyncState { last_sync_hash: Some(local), conflict_pending: false });
                    EntrySyncStatus::Uploaded
                }
                Err(message) => EntrySyncStatus::Error { message },
            }
        }
        SyncAction::Download => {
            let Some(latest) = latest else { return EntrySyncStatus::UpToDate };
            let bytes = match cloud.download(&latest.id).await {
                Ok(bytes) => bytes,
                Err(message) => return EntrySyncStatus::Error { message },
            };
            if let Err(message) = unpack(&bytes, path, entry.kind) {
                return EntrySyncStatus::Error { message };
            }
            // The hash of what is here now, equals the cloud's checksum for archives Fream uploaded
            let now = content_hash(path, entry.kind).unwrap_or_else(|_| remote_hash.clone().unwrap_or_default());
            state.insert(key, EntrySyncState { last_sync_hash: Some(now), conflict_pending: false });
            EntrySyncStatus::Downloaded
        }
    }
}

// Server

/// Helper Method: IDs in URLs, UUIDs: anything else than letters, digits and '-' is dropped
///
/// # Arguments
/// * `value` - &str
///
/// # Returns
/// String
fn url_part(value: &str) -> String {
    value.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect()
}

/// The server's archive store for one owning game
pub struct HttpCloud {
    client: reqwest::Client,
    base_url: String,
    jwt: String,
    owning_game_id: String,
    device_id: String,
    device_name: String,
}

impl HttpCloud {
    pub fn new(server_url: &str, jwt: &str, owning_game_id: &str) -> Self {
        let identity = crate::system::device::identity();
        HttpCloud {
            client: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(300))
                .build()
                .unwrap_or_default(),
            base_url: server_url.trim_end_matches('/').to_string(),
            jwt: jwt.trim_matches('"').to_string(),
            owning_game_id: owning_game_id.to_string(),
            device_id: identity.id,
            device_name: identity.name,
        }
    }

    /// Helper Method: Adds the JWT
    ///
    /// # Arguments
    /// * `request` - request
    ///
    /// # Returns
    /// Request with header
    fn auth(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        request.header("Authorization", format!("Bearer {}", self.jwt))
    }

    /// Makes an older version the newest again, `/restore`, the next sync downloads it
    ///
    /// # Arguments
    /// * `version_id` - &str
    ///
    /// # Returns
    /// Result<(), String>
    ///
    /// # Errors
    /// Err with the reason when it fails
    pub async fn restore(&self, version_id: &str) -> Result<(), String> {
        let res = self
            .auth(self.client.post(format!(
                "{}/api/user/save-game/{}/restore?deviceId={}",
                self.base_url,
                url_part(version_id),
                url_part(&self.device_id)
            )))
            .send()
            .await
            .map_err(|e| format!("network error: {}", e))?;
        if !res.status().is_success() {
            return Err(format!("restore failed: {}", res.status()));
        }
        Ok(())
    }
}

impl SaveCloud for HttpCloud {
    /// Versions from the server
    ///
    /// # Returns
    /// List of versions
    ///
    /// # Errors
    /// Err when the server fails
    async fn list(&self) -> Result<Vec<RemoteVersion>, String> {
        let res = self
            .auth(self.client.get(format!(
                "{}/api/user/save-games?owningGameUUID={}",
                self.base_url,
                url_part(&self.owning_game_id)
            )))
            .send()
            .await
            .map_err(|e| format!("network error: {}", e))?;
        if !res.status().is_success() {
            let status = res.status();
            let body = res.text().await.unwrap_or_default();
            return Err(format!("listing cloud saves failed: {} {}", status, body));
        }
        res.json::<Vec<RemoteVersion>>().await.map_err(|e| format!("invalid cloud save list: {}", e))
    }

    /// Loads a version from the server
    ///
    /// # Arguments
    /// * `version_id` - id of the version
    ///
    /// # Returns
    /// Zip bytes
    ///
    /// # Errors
    /// Err when the server fails
    async fn download(&self, version_id: &str) -> Result<Vec<u8>, String> {
        let res = self
            .auth(self.client.get(format!("{}/api/user/save-game/{}", self.base_url, url_part(version_id))))
            .send()
            .await
            .map_err(|e| format!("network error: {}", e))?;
        if !res.status().is_success() {
            return Err(format!("download failed: {}", res.status()));
        }
        res.bytes().await.map(|b| b.to_vec()).map_err(|e| format!("download failed: {}", e))
    }

    /// Uploads a version to the server
    ///
    /// # Arguments
    /// * `upload` - entry data
    /// * `zip` - zip bytes
    ///
    /// # Returns
    /// Ok when stored
    ///
    /// # Errors
    /// Err when the server fails
    async fn upload(&self, upload: &Upload, zip: Vec<u8>) -> Result<(), String> {
        let part = multipart::Part::bytes(zip)
            .file_name("savegame.zip")
            .mime_str("application/zip")
            .map_err(|e| e.to_string())?;
        let mut form = multipart::Form::new()
            .text("binding", upload.slot.binding.as_str())
            .text("entryName", upload.slot.entry_name.clone())
            .text("perDevice", upload.slot.device_id.is_some().to_string())
            .text("kind", upload.kind.as_str())
            .text("checksum", upload.checksum.clone())
            .text("checksumType", "MD5")
            .text("deviceId", self.device_id.clone())
            .text("deviceName", self.device_name.clone())
            .part("file", part);
        if upload.slot.binding != SaveBinding::Global {
            form = form.text("owningGameUUID", self.owning_game_id.clone());
        }
        if let Some(key) = &upload.slot.share_key {
            form = form.text("shareKey", key.clone());
        }
        let res = self
            .auth(self.client.post(format!("{}/api/user/save-game/create", self.base_url)))
            .multipart(form)
            .send()
            .await
            .map_err(|e| format!("network error: {}", e))?;
        if !res.status().is_success() {
            let status = res.status();
            let body = res.text().await.unwrap_or_default();
            return Err(format!("upload failed: {} {}", status, body));
        }
        Ok(())
    }
}

// Game level: entries of a game, sync with the stored state, commands

/// What the entries of a game are resolved with: its executor's plan, if one is chosen and the paths
pub struct SaveSetup {
    pub plan: Option<ExecutionPlan>,
    pub ctx: ExecutionContext,
    pub executor_id: Option<String>,
}

/// The setup of a game outside a launch, game page: the chosen executor's plan and folders
///
/// # Arguments
/// * `store` - &ConfigStore
/// * `scope` - &Scope
/// * `game_id` - &str
///
/// # Returns
/// SaveSetup
pub fn save_setup(store: &ConfigStore, scope: &Scope, game_id: &str) -> SaveSetup {
    let config = store.game_config(scope, game_id);
    let game_dir = scope.game_dir(game_id);
    let game_root = game_dir.canonicalize().unwrap_or(game_dir);
    let exe = config
        .exe_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| game_root.join(p.trim_start_matches(['/', '\\'])));
    let exe_dir = exe.as_ref().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_else(|| game_root.clone());
    let executor_id = config.executor_id.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let executor = executor_id.as_deref().and_then(|id| store.executor_config(scope, id));
    let is_native = executor.as_ref().map(|e| e.operator_type.eq_ignore_ascii_case("NativeOperator")).unwrap_or(false);
    let plan = executor.and_then(|e| e.execution_plan);
    let prefix_path = match (&plan, &executor_id) {
        (Some(plan), Some(id)) if !is_native => plan.prefix_path(scope.prefix_dir(game_id, id)),
        _ => None,
    };
    let ctx = ExecutionContext {
        game_dir: Some(game_root),
        game_exe: exe,
        exe_dir: Some(exe_dir),
        prefix_path,
        user_id: Some(scope.user_id.clone()),
        ..Default::default()
    };
    SaveSetup { plan, ctx, executor_id }
}

/// The game's entries, resolved with `setup`.
///
/// # Arguments
/// * `store` - &ConfigStore
/// * `scope` - &Scope
/// * `game_id` - &str
/// * `setup` - &SaveSetup
///
/// # Returns
/// Vec<ResolvedEntry>
pub fn resolved_entries(store: &ConfigStore, scope: &Scope, game_id: &str, setup: &SaveSetup) -> Vec<ResolvedEntry> {
    let config = store.game_config(scope, game_id);
    let effective = save_path::effective_entries(&config.save_entries, setup.plan.as_ref());
    let vars = save_path::save_variables(setup.plan.as_ref(), &setup.ctx);
    let roots = save_path::allowed_roots(&setup.ctx);
    let device = crate::system::device::identity();
    save_path::resolve_entries(&effective, &vars, &roots, setup.executor_id.as_deref(), &device.id)
}

/// Synchronises a game's entries and stores the new state. `only`: just this entry
///
/// # Arguments
/// * `store` - &ConfigStore
/// * `scope` - &Scope
/// * `game_id` - &str
/// * `owning_game_id` - &str
/// * `jwt` - &str
/// * `setup` - &SaveSetup
/// * `phase` - SyncPhase
/// * `resolutions` - &HashMap<String, SaveResolution>
/// * `only` - Option<&str>
///
/// # Returns
/// SyncReport
#[allow(clippy::too_many_arguments)]
pub async fn sync_game(
    store: &ConfigStore,
    scope: &Scope,
    game_id: &str,
    owning_game_id: &str,
    jwt: &str,
    setup: &SaveSetup,
    phase: SyncPhase,
    resolutions: &HashMap<String, SaveResolution>,
    only: Option<&str>,
) -> SyncReport {
    let mut entries = resolved_entries(store, scope, game_id, setup);
    if let Some(name) = only {
        entries.retain(|e| e.name == name);
    }
    if entries.is_empty() {
        return SyncReport::default();
    }
    let cloud = HttpCloud::new(&scope.server_url, jwt, owning_game_id);
    let mut state = store.game_config(scope, game_id).save_sync;
    let report = sync_entries(&cloud, &entries, &mut state, phase, resolutions).await;
    let _ = store.mutate(scope, |c| {
        if let Some(g) = c.games.get_mut(game_id) {
            g.save_sync = state.clone();
        }
    });
    for result in &report.entries {
        println!("[SaveSync] {:?} {} ({}): {:?}", phase, result.entry.name, game_id, result.status);
    }
    report
}

/// An entry of the game page: resolved entry plus its local state
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveEntryInfo {
    #[serde(flatten)]
    pub entry: ResolvedEntry,
    pub slot_key: Option<String>,
    pub conflict_pending: bool,
    pub last_sync_hash: Option<String>,
    pub local_hash: Option<String>,
}

/// Save entries of a game with their local paths
///
/// # Arguments
/// * `app` - app handle
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
///
/// # Returns
/// List of entries
///
/// # Errors
/// Err when the plan cannot be resolved
#[tauri::command]
pub async fn list_save_entries(
    app: AppHandle,
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
) -> Result<Vec<SaveEntryInfo>, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let store = app.state::<ConfigStore>();
    let setup = save_setup(&store, &scope, &game_id);
    let state = store.game_config(&scope, &game_id).save_sync;
    let entries = resolved_entries(&store, &scope, &game_id, &setup);
    Ok(entries
        .into_iter()
        .map(|entry| {
            let slot_key = entry.slot.as_ref().map(SaveSlot::key);
            let local = slot_key.as_ref().and_then(|k| state.get(k)).cloned().unwrap_or_default();
            let local_hash = entry.usable().and_then(|(path, _)| content_hash(path, entry.kind).ok());
            SaveEntryInfo {
                entry,
                slot_key,
                conflict_pending: local.conflict_pending,
                last_sync_hash: local.last_sync_hash,
                local_hash,
            }
        })
        .collect())
}

/// Sync by hand, game page. `resolutions`: decisions by entry name for entries in conflict
///
/// # Arguments
/// * `app` - AppHandle
/// * `base_path` - String
/// * `server_url` - String
/// * `user_id` - String
/// * `game_id` - String
/// * `owning_game_id` - String
/// * `jwt` - String
/// * `resolutions` - Option<HashMap<String, SaveResolution>>
///
/// # Returns
/// Result<SyncReport, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn sync_savegames(
    app: AppHandle,
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    owning_game_id: String,
    jwt: String,
    resolutions: Option<HashMap<String, SaveResolution>>,
) -> Result<SyncReport, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let store = app.state::<ConfigStore>();
    let setup = save_setup(&store, &scope, &game_id);
    Ok(sync_game(&store, &scope, &game_id, &owning_game_id, &jwt, &setup, SyncPhase::Manual,
        &resolutions.unwrap_or_default(), None).await)
}

/// Brings back an older version of an entry: it becomes the newest in the cloud, for every device and, for shared
/// archives, every game and is downloaded here
///
/// # Arguments
/// * `app` - AppHandle
/// * `base_path` - String
/// * `server_url` - String
/// * `user_id` - String
/// * `game_id` - String
/// * `owning_game_id` - String
/// * `jwt` - String
/// * `entry_name` - String
/// * `version_id` - String
///
/// # Returns
/// Result<SyncReport, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn restore_save_version(
    app: AppHandle,
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    owning_game_id: String,
    jwt: String,
    entry_name: String,
    version_id: String,
) -> Result<SyncReport, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let store = app.state::<ConfigStore>();
    HttpCloud::new(&server_url, &jwt, &owning_game_id).restore(&version_id).await?;
    let setup = save_setup(&store, &scope, &game_id);
    let resolutions = HashMap::from([(entry_name.clone(), SaveResolution::Cloud)]);
    Ok(sync_game(&store, &scope, &game_id, &owning_game_id, &jwt, &setup, SyncPhase::Manual, &resolutions,
        Some(&entry_name)).await)
}

/// Puts a cloud version of another archive, a per-device entry of another device, e.g. the Deck's emulator settings
/// into this entry here and uploads it as this entry's newest version
///
/// # Arguments
/// * `app` - AppHandle
/// * `base_path` - String
/// * `server_url` - String
/// * `user_id` - String
/// * `game_id` - String
/// * `owning_game_id` - String
/// * `jwt` - String
/// * `entry_name` - String
/// * `version_id` - String
///
/// # Returns
/// Result<SyncReport, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn apply_save_version(
    app: AppHandle,
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    owning_game_id: String,
    jwt: String,
    entry_name: String,
    version_id: String,
) -> Result<SyncReport, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let store = app.state::<ConfigStore>();
    let setup = save_setup(&store, &scope, &game_id);
    let entries = resolved_entries(&store, &scope, &game_id, &setup);
    let entry = entries.iter().find(|e| e.name == entry_name).ok_or("ERR_SAVE_ENTRY_NOT_FOUND")?;
    let (path, _) = entry.usable().ok_or("ERR_SAVE_ENTRY_INVALID")?;
    let cloud = HttpCloud::new(&server_url, &jwt, &owning_game_id);
    let version = cloud
        .list()
        .await?
        .into_iter()
        .find(|v| v.id == version_id)
        .ok_or("ERR_SAVE_VERSION_NOT_FOUND")?;
    if version.kind != entry.kind {
        return Err("KIND_MISMATCH".into());
    }
    let bytes = cloud.download(&version_id).await?;
    unpack(&bytes, path, entry.kind)?;
    let resolutions = HashMap::from([(entry_name.clone(), SaveResolution::Local)]);
    Ok(sync_game(&store, &scope, &game_id, &owning_game_id, &jwt, &setup, SyncPhase::Manual, &resolutions,
        Some(&entry_name)).await)
}

/// Opens an entry's folder, a file entry: the folder it is in
///
/// # Arguments
/// * `app` - AppHandle
/// * `base_path` - String
/// * `server_url` - String
/// * `user_id` - String
/// * `game_id` - String
/// * `entry_name` - String
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn open_save_entry(
    app: AppHandle,
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    entry_name: String,
) -> Result<(), String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let store = app.state::<ConfigStore>();
    let setup = save_setup(&store, &scope, &game_id);
    let entries = resolved_entries(&store, &scope, &game_id, &setup);
    let entry = entries.iter().find(|e| e.name == entry_name).ok_or("ERR_SAVE_ENTRY_NOT_FOUND")?;
    let (path, _) = entry.usable().ok_or("ERR_SAVE_ENTRY_INVALID")?;
    let folder = match entry.kind {
        SaveEntryKind::Directory => path.to_path_buf(),
        SaveEntryKind::File => path.parent().map(Path::to_path_buf).ok_or("ERR_SAVE_ENTRY_INVALID")?,
    };
    if !folder.is_dir() {
        return Err(format!("ERR_FOLDER_NOT_FOUND: {}", folder.display()));
    }
    tokio::task::spawn_blocking(move || crate::system::open::open_folder(&folder))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
#[path = "../../tests/library/savegame_test.rs"]
mod tests;
