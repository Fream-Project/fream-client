use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const SUBFOLDERS: [&str; 6] = [
    "games",
    "prefixes",
    "tmp",
    "logs",
    "metadata",
    "compatibilitytools.d",
];

/// Namespace of a download task, games and runtimes share the tmp/ folder,
/// so the kind decides which target directory a task belongs to
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskKind {
    Game,
    Runtime,
}

/// Folder name of a server URL
///
/// # Arguments
/// * `server_url` - server
///
/// # Returns
/// Name without scheme and special characters
pub fn server_folder_name(server_url: &str) -> String {
    server_url
        .replace("http://", "")
        .replace("https://", "")
        .replace(':', "_")
        .replace('/', "")
}

/// Folder of a server
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
///
/// # Returns
/// PathBuf of the folder
pub fn server_dir(base_path: &str, server_url: &str) -> PathBuf {
    Path::new(base_path).join(server_folder_name(server_url))
}

/// Folder of a user on a server
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
///
/// # Returns
/// PathBuf of the folder
pub fn user_dir(base_path: &str, server_url: &str, user_id: &str) -> PathBuf {
    server_dir(base_path, server_url).join(user_id)
}

/// Metadata folder of a user
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
///
/// # Returns
/// PathBuf of the folder
pub fn metadata_dir(base_path: &str, server_url: &str, user_id: &str) -> PathBuf {
    user_dir(base_path, server_url, user_id).join("metadata")
}

/// Games folder of a user
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
///
/// # Returns
/// PathBuf of the folder
pub fn games_dir(base_path: &str, server_url: &str, user_id: &str) -> PathBuf {
    user_dir(base_path, server_url, user_id).join("games")
}

/// Install folder of a game
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
///
/// # Returns
/// PathBuf of the folder
pub fn game_dir(base_path: &str, server_url: &str, user_id: &str, game_id: &str) -> PathBuf {
    games_dir(base_path, server_url, user_id).join(game_id)
}

/// Runtimes folder of a user
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
///
/// # Returns
/// PathBuf of the folder
pub fn runtimes_dir(base_path: &str, server_url: &str, user_id: &str) -> PathBuf {
    user_dir(base_path, server_url, user_id).join("compatibilitytools.d")
}

/// Install folder of a runtime
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `runtime_id` - id of the runtime
///
/// # Returns
/// PathBuf of the folder
pub fn runtime_dir(base_path: &str, server_url: &str, user_id: &str, runtime_id: &str) -> PathBuf {
    runtimes_dir(base_path, server_url, user_id).join(runtime_id)
}

/// Prefixes folder of a user
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
///
/// # Returns
/// PathBuf of the folder
pub fn prefixes_dir(base_path: &str, server_url: &str, user_id: &str) -> PathBuf {
    user_dir(base_path, server_url, user_id).join("prefixes")
}

/// Prefix of a game and executor
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
/// * `executor_id` - id of the executor
///
/// # Returns
/// PathBuf of the folder
pub fn prefix_dir(
    base_path: &str,
    server_url: &str,
    user_id: &str,
    game_id: &str,
    executor_id: &str,
) -> PathBuf {
    let clean_exec = executor_id.trim();
    let folder_name = if clean_exec.is_empty() {
        game_id.to_string()
    } else {
        format!("{}_{}", game_id, clean_exec)
    };
    prefixes_dir(base_path, server_url, user_id).join(folder_name)
}

/// Logs folder of a user
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
///
/// # Returns
/// PathBuf of the folder
pub fn logs_dir(base_path: &str, server_url: &str, user_id: &str) -> PathBuf {
    user_dir(base_path, server_url, user_id).join("logs")
}

/// Log file of a game
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
///
/// # Returns
/// PathBuf of the file
pub fn log_file(base_path: &str, server_url: &str, user_id: &str, game_id: &str) -> PathBuf {
    logs_dir(base_path, server_url, user_id).join(format!("{}.log", game_id))
}

/// Temp folder of a user
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
///
/// # Returns
/// PathBuf of the folder
pub fn tmp_root(base_path: &str, server_url: &str, user_id: &str) -> PathBuf {
    user_dir(base_path, server_url, user_id).join("tmp")
}

/// Scratch directory of a download task, the task id is unique across kinds
///
/// # Arguments
/// * `base_path` - &str
/// * `server_url` - &str
/// * `user_id` - &str
/// * `task_id` - &str
///
/// # Returns
/// PathBuf
pub fn task_tmp_dir(base_path: &str, server_url: &str, user_id: &str, task_id: &str) -> PathBuf {
    tmp_root(base_path, server_url, user_id).join(task_id)
}

/// Crash-safe write: full content into a sibling `.tmp` file, fsync, then rename
///
/// # Arguments
/// * `path` - &Path
/// * `contents` - &[u8]
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Cannot create {:?}: {}", parent, e))?;
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("Invalid file name: {:?}", path))?;
    let tmp_path = path.with_file_name(format!("{}.tmp", file_name));

    {
        let mut file = fs::File::create(&tmp_path)
            .map_err(|e| format!("Cannot create {:?}: {}", tmp_path, e))?;
        file.write_all(contents).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
    }

    fs::rename(&tmp_path, path).map_err(|e| format!("Cannot move {:?}: {}", tmp_path, e))
}

/// Creates the folders of a user
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_id` - server URL
/// * `user_id` - user
///
/// # Returns
/// Path of the user folder
///
/// # Errors
/// Err when creating fails
#[tauri::command]
pub fn init_library_storage(
    base_path: String,
    server_id: String,
    user_id: String,
) -> Result<String, String> {
    let safe_user = if user_id.trim().is_empty() {
        "default_user"
    } else {
        user_id.trim()
    };
    let user_path = user_dir(&base_path, &server_id, safe_user);
    for folder in SUBFOLDERS.iter() {
        let dir = user_path.join(folder);
        fs::create_dir_all(&dir).map_err(|e| format!("Error while creating {:?}: {}", dir, e))?;
    }
    Ok(user_path.to_string_lossy().into_owned())
}

/// Opens a URL in the browser
///
/// # Arguments
/// * `url` - http or https URL
///
/// # Returns
/// Ok when opened
///
/// # Errors
/// Err when no opener works
#[tauri::command]
pub async fn open_external_url(url: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || crate::system::open::open_url(&url))
        .await
        .map_err(|e| e.to_string())?
}

/// Opens a game or prefix folder in the file manager
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
/// * `path_type` - game or prefix
/// * `store` - config store of the app
///
/// # Returns
/// Ok when opened
///
/// # Errors
/// Err when the folder is missing
#[tauri::command]
pub async fn open_in_file_manager(
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    path_type: String,
    store: tauri::State<'_, crate::library::config::ConfigStore>,
) -> Result<(), String> {
    let safe_user = if user_id.trim().is_empty() {
        "default_user"
    } else {
        user_id.trim()
    };
    let scope = crate::library::config::Scope::new(&base_path, &server_url, safe_user);
    let executor_id = store
        .game_config(&scope, &game_id)
        .executor_id
        .unwrap_or_default();

    let path = match path_type.as_str() {
        "game" => game_dir(&base_path, &server_url, safe_user, &game_id),
        "prefix" => prefix_dir(&base_path, &server_url, safe_user, &game_id, &executor_id),
        _ => return Err("ERR_INVALID_PATH_TYPE".into()),
    };

    if !path.is_dir() {
        return Err(format!("ERR_FOLDER_NOT_FOUND: {}", path.display()));
    }

    tokio::task::spawn_blocking(move || crate::system::open::open_folder(&path))
        .await
        .map_err(|e| e.to_string())?
}

/// State file of a download for resuming
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadState {
    pub id: String,
    pub kind: TaskKind,
    pub title: String,
    #[serde(default)]
    pub total_chunks: usize,
    #[serde(default)]
    pub total_mb: f32,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub archive_type: Option<String>,
    #[serde(default)]
    pub runtime_kind: Option<String>,
    #[serde(default)]
    pub runtime_version: Option<String>,
    /// Manual import: the folder with the manifest and the chunks, instead of the server
    #[serde(default)]
    pub import_source: Option<String>,
    /// Manual import: chunks are deleted from `import_source` once extracted
    #[serde(default)]
    pub import_delete: bool,
}

impl DownloadState {
    /// State file in a temp folder
    ///
    /// # Arguments
    /// * `tmp_dir` - temp folder
    ///
    /// # Returns
    /// PathBuf of the file
    pub fn path(tmp_dir: &Path) -> PathBuf {
        tmp_dir.join("download.json")
    }

    /// Reads the state file
    ///
    /// # Arguments
    /// * `tmp_dir` - temp folder
    ///
    /// # Returns
    /// State, None if missing or broken
    pub fn load(tmp_dir: &Path) -> Option<Self> {
        let data = fs::read_to_string(Self::path(tmp_dir)).ok()?;
        serde_json::from_str(&data).ok()
    }

    /// Writes the state file
    ///
    /// # Arguments
    /// * `tmp_dir` - temp folder
    ///
    /// # Returns
    /// Ok when written
    ///
    /// # Errors
    /// Err when writing fails
    pub fn save(&self, tmp_dir: &Path) -> Result<(), String> {
        let data = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        write_atomic(&Self::path(tmp_dir), &data)
    }
}

/// Paused download found on disk
#[derive(Debug, Clone, Serialize)]
pub struct ResumableDownload {
    pub id: String,
    pub kind: TaskKind,
    pub title: String,
    pub progress: f32,
    pub chunks_done: usize,
    pub total_chunks: usize,
    pub downloaded_mb: f32,
    pub total_mb: f32,
    pub download_url: Option<String>,
    pub archive_type: Option<String>,
    pub runtime_kind: Option<String>,
    pub runtime_version: Option<String>,
    pub import_source: Option<String>,
    pub import_delete: bool,
}

pub const RESUME_CURSOR_FILE: &str = "resume_cursor.txt";

/// The chunks of a game download that are extracted, with their download size: one `<name> <bytes>` line each
///
/// # Arguments
/// * `content` - &str
///
/// # Returns
/// Vec<(String, u64)>
pub fn parse_resume_cursor(content: &str) -> Vec<(String, u64)> {
    content
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts.next()?;
            let bytes = parts.next().and_then(|b| b.parse().ok()).unwrap_or(0);
            Some((name.to_string(), bytes))
        })
        .collect()
}

/// Finished chunks and their sizes
///
/// # Arguments
/// * `tmp_dir` - temp folder
///
/// # Returns
/// Chunk name and bytes per entry
pub fn read_resume_cursor(tmp_dir: &Path) -> Vec<(String, u64)> {
    fs::read_to_string(tmp_dir.join(RESUME_CURSOR_FILE))
        .map(|content| parse_resume_cursor(&content))
        .unwrap_or_default()
}

/// Helper Method: Bytes already on disk
///
/// # Arguments
/// * `tmp_dir` - temp folder
/// * `state` - download state
///
/// # Returns
/// u64 bytes
fn partial_bytes(tmp_dir: &Path, state: &DownloadState) -> u64 {
    let Some(archive_type) = state.archive_type.as_deref() else {
        return 0;
    };
    fs::metadata(tmp_dir.join(format!("{}{}", state.id, archive_type)))
        .map(|meta| meta.len())
        .unwrap_or(0)
}

/// Paused downloads of a user
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
///
/// # Returns
/// List of downloads
///
/// # Errors
/// Err when reading fails
#[tauri::command]
pub fn scan_resumable_downloads(
    base_path: String,
    server_url: String,
    user_id: String,
) -> Result<Vec<ResumableDownload>, String> {
    let tmp_path = tmp_root(&base_path, &server_url, &user_id);
    let mut resumable = Vec::new();

    let Ok(entries) = fs::read_dir(&tmp_path) else {
        return Ok(resumable);
    };

    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(task_id) = entry.file_name().into_string() else {
            continue;
        };

        let state = match DownloadState::load(&dir) {
            Some(state) => state,
            None => {
                let cursor = read_resume_cursor(&dir);
                let chunks_done = cursor.len();
                if chunks_done == 0 {
                    let _ = fs::remove_dir_all(&dir);
                    continue;
                }
                resumable.push(ResumableDownload {
                    id: task_id.clone(),
                    kind: TaskKind::Game,
                    title: task_id,
                    progress: 0.0,
                    chunks_done,
                    total_chunks: 0,
                    downloaded_mb: 0.0,
                    total_mb: 0.0,
                    download_url: None,
                    archive_type: None,
                    runtime_kind: None,
                    runtime_version: None,
                    import_source: None,
                    import_delete: false,
                });
                continue;
            }
        };

        match state.kind {
            TaskKind::Game => {
                let cursor = read_resume_cursor(&dir);
                let chunks_done = cursor.len();
                let downloaded_bytes: u64 = cursor.iter().map(|(_, bytes)| bytes).sum();
                if chunks_done == 0 {
                    let _ = fs::remove_dir_all(&dir);
                    continue;
                }
                let progress = if state.total_chunks > 0 {
                    (chunks_done as f32 / state.total_chunks as f32) * 100.0
                } else {
                    0.0
                };
                resumable.push(ResumableDownload {
                    id: task_id,
                    kind: TaskKind::Game,
                    title: state.title.clone(),
                    progress,
                    chunks_done,
                    total_chunks: state.total_chunks,
                    downloaded_mb: downloaded_bytes as f32 / (1024.0 * 1024.0),
                    total_mb: state.total_mb,
                    download_url: state.download_url.clone(),
                    archive_type: state.archive_type.clone(),
                    runtime_kind: None,
                    runtime_version: None,
                    import_source: state.import_source.clone(),
                    import_delete: state.import_delete,
                });
            }
            TaskKind::Runtime => {
                let bytes = partial_bytes(&dir, &state);
                if bytes == 0 {
                    let _ = fs::remove_dir_all(&dir);
                    continue;
                }
                let downloaded_mb = bytes as f32 / (1024.0 * 1024.0);
                let progress = if state.total_mb > 0.0 {
                    (downloaded_mb / state.total_mb) * 100.0
                } else {
                    0.0
                };
                resumable.push(ResumableDownload {
                    id: task_id,
                    kind: TaskKind::Runtime,
                    title: state.title.clone(),
                    progress,
                    chunks_done: downloaded_mb as usize,
                    total_chunks: state.total_mb as usize,
                    downloaded_mb,
                    total_mb: state.total_mb,
                    download_url: state.download_url.clone(),
                    archive_type: state.archive_type.clone(),
                    runtime_kind: state.runtime_kind.clone(),
                    runtime_version: state.runtime_version.clone(),
                    import_source: None,
                    import_delete: false,
                });
            }
        }
    }

    resumable.sort_by(|a, b| a.title.cmp(&b.title));
    Ok(resumable)
}