use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::library::execution::{ExecutionContext, ExecutionPlan, ExecutionRunner, StepPhase};
use crate::library::storage::{self, write_atomic};

pub const LIBRARY_VERSION: u32 = 2;
const LIBRARY_FILE: &str = "library.json";

/// Local state of a game, installed, executor and start options
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GameConfig {
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub exe_path: Option<String>,
    /// The game's save entries as the server defines them, see `save_path`
    #[serde(default)]
    pub save_entries: Vec<crate::library::save_path::SaveEntry>,
    /// Sync state per cloud archive, key: `SaveSlot::key`
    #[serde(default)]
    pub save_sync: BTreeMap<String, crate::library::savegame::EntrySyncState>,
    #[serde(default)]
    pub owning_game_id: Option<String>,
    #[serde(default)]
    pub executor_id: Option<String>,
    #[serde(default)]
    pub start_options: Option<String>,
    #[serde(default)]
    pub isolate_network: bool,
    #[serde(default)]
    pub installed_at: Option<u64>,
    #[serde(default)]
    pub last_played: Option<u64>,
    #[serde(default)]
    pub playtime_seconds: u64,
}

/// Installed runtime of the user
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RuntimeConfig {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub installed_at: Option<u64>,
    /// Executor id to the key of its ON_RUNTIME_INSTALL steps for this runtime, see `runtime_setup_key`: the steps
    /// that set the runtime up for it, an executor that is missing or whose steps changed needs the runtime again
    #[serde(default)]
    pub setups: BTreeMap<String, String>,
}

/// Executor as stored locally
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorConfig {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub operator_name: String,
    #[serde(default)]
    pub operator_type: String,
    /// System of the client the executor runs on, LINUX, WINDOWS, MAC_OS, CUSTOM
    #[serde(default)]
    pub host_os: String,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub runtime_ids: Vec<String>,
    #[serde(default)]
    pub runtime_names: Vec<String>,
    #[serde(default)]
    pub execution_plan: Option<ExecutionPlan>,
    #[serde(default)]
    pub is_local_override: bool,
    /// Runtimes still to download or to set up for this executor, only filled for the UI by `list_executors`
    #[serde(default, skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub runtimes_to_set_up: Vec<String>,
}

/// Library file of a user on a server
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryConfig {
    pub version: u32,
    #[serde(default)]
    pub games: BTreeMap<String, GameConfig>,
    #[serde(default)]
    pub runtimes: BTreeMap<String, RuntimeConfig>,
    #[serde(default)]
    pub executors: BTreeMap<String, ExecutorConfig>,
}

/// Game as the server sends it, only the needed fields
#[derive(Deserialize, Debug, Default, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackendGameEntity {
    #[serde(default)]
    pub exec_path: Option<String>,
    #[serde(default)]
    pub save_entries: Vec<crate::library::save_path::SaveEntry>,
    #[serde(default)]
    pub game_executors: Option<HashMap<String, ExecutorConfig>>,
}

impl Default for LibraryConfig {
    fn default() -> Self {
        Self {
            version: LIBRARY_VERSION,
            games: BTreeMap::new(),
            runtimes: BTreeMap::new(),
            executors: BTreeMap::new(),
        }
    }
}

/// Unix time
///
/// # Returns
/// Seconds since 1970
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Storage root, server and user, every path of a library hangs on it
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Scope {
    pub base_path: String,
    pub server_url: String,
    pub user_id: String,
}

impl Scope {
    pub fn new(base_path: &str, server_url: &str, user_id: &str) -> Self {
        Self {
            base_path: base_path.to_string(),
            server_url: server_url.to_string(),
            user_id: user_id.to_string(),
        }
    }

    /// Helper Method: Library file of the scope
    ///
    /// # Returns
    /// PathBuf of the file
    fn config_file(&self) -> PathBuf {
        storage::metadata_dir(&self.base_path, &self.server_url, &self.user_id).join(LIBRARY_FILE)
    }

    /// Install folder of a game
    ///
    /// # Arguments
    /// * `game_id` - id of the game
    ///
    /// # Returns
    /// PathBuf of the folder
    pub fn game_dir(&self, game_id: &str) -> PathBuf {
        storage::game_dir(&self.base_path, &self.server_url, &self.user_id, game_id)
    }

    /// Folder of all prefixes
    ///
    /// # Returns
    /// PathBuf of the folder
    pub fn prefixes_dir(&self) -> PathBuf {
        storage::prefixes_dir(&self.base_path, &self.server_url, &self.user_id)
    }

    /// Prefix of a game and executor
    ///
    /// # Arguments
    /// * `game_id` - id of the game
    /// * `executor_id` - id of the executor
    ///
    /// # Returns
    /// PathBuf of the folder
    pub fn prefix_dir(&self, game_id: &str, executor_id: &str) -> PathBuf {
        storage::prefix_dir(&self.base_path, &self.server_url, &self.user_id, game_id, executor_id)
    }

    /// Install folder of a runtime
    ///
    /// # Arguments
    /// * `runtime_id` - id of the runtime
    ///
    /// # Returns
    /// PathBuf of the folder
    pub fn runtime_dir(&self, runtime_id: &str) -> PathBuf {
        storage::runtime_dir(&self.base_path, &self.server_url, &self.user_id, runtime_id)
    }
}

/// Cached library files, one lock for read and write
#[derive(Default)]
pub struct ConfigStore {
    cache: Mutex<HashMap<Scope, LibraryConfig>>,
}

impl ConfigStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the library of a scope, loaded once
    ///
    /// # Arguments
    /// * `scope` - storage scope
    /// * `reader` - read access
    ///
    /// # Returns
    /// Result of the reader
    pub fn read<T>(&self, scope: &Scope, reader: impl FnOnce(&LibraryConfig) -> T) -> T {
        let mut cache = self.cache.lock().unwrap();
        let config = cache.entry(scope.clone()).or_insert_with(|| load_config(scope));
        reader(config)
    }

    /// Changes the library of a scope and saves it
    ///
    /// # Arguments
    /// * `scope` - storage scope
    /// * `mutator` - change
    ///
    /// # Returns
    /// Result of the mutator
    ///
    /// # Errors
    /// Err when saving fails
    pub fn mutate<T>(
        &self,
        scope: &Scope,
        mutator: impl FnOnce(&mut LibraryConfig) -> T,
    ) -> Result<T, String> {
        let mut cache = self.cache.lock().unwrap();
        let config = cache.entry(scope.clone()).or_insert_with(|| load_config(scope));
        let result = mutator(config);
        persist(scope, config)?;
        Ok(result)
    }

    /// Config of a game
    ///
    /// # Arguments
    /// * `scope` - storage scope
    /// * `game_id` - id of the game
    ///
    /// # Returns
    /// GameConfig, default if unknown
    pub fn game_config(&self, scope: &Scope, game_id: &str) -> GameConfig {
        self.read(scope, |config| config.games.get(game_id).cloned().unwrap_or_default())
    }

    /// Config of an executor
    ///
    /// # Arguments
    /// * `scope` - storage scope
    /// * `executor_id` - id of the executor
    ///
    /// # Returns
    /// ExecutorConfig, None if unknown
    pub fn executor_config(&self, scope: &Scope, executor_id: &str) -> Option<ExecutorConfig> {
        self.read(scope, |config| config.executors.get(executor_id).cloned())
    }

    /// Stores an executor
    ///
    /// # Arguments
    /// * `scope` - storage scope
    /// * `exec` - executor
    ///
    /// # Returns
    /// Ok when saved
    ///
    /// # Errors
    /// Err when saving fails
    pub fn upsert_executor(&self, scope: &Scope, mut exec: ExecutorConfig) -> Result<(), String> {
        self.mutate(scope, |config| {
            let id = exec.id.trim().to_string();
            exec.id = id.clone();
            config.executors.insert(id, exec);
        })
    }

    /// Marks a game as installed
    ///
    /// # Arguments
    /// * `scope` - storage scope
    /// * `game_id` - id of the game
    ///
    /// # Returns
    /// Ok when saved
    ///
    /// # Errors
    /// Err when saving fails
    pub fn mark_game_installed(&self, scope: &Scope, game_id: &str) -> Result<(), String> {
        self.mutate(scope, |config| {
            let entry = config.games.entry(game_id.to_string()).or_default();
            entry.installed = true;
            entry.installed_at = Some(now_secs());
        })
    }

    /// Stores an installed runtime
    ///
    /// # Arguments
    /// * `scope` - storage scope
    /// * `runtime_id` - id of the runtime
    /// * `name` - name
    /// * `kind` - category
    /// * `version` - version tag
    /// * `download_url` - source URL
    /// * `setups` - executor id to the key of the ON_RUNTIME_INSTALL steps that ran now, added to the earlier ones
    ///
    /// # Returns
    /// Ok when saved
    ///
    /// # Errors
    /// Err when saving fails
    pub fn mark_runtime_installed(
        &self,
        scope: &Scope,
        runtime_id: &str,
        name: &str,
        kind: &str,
        version: &str,
        download_url: &str,
        setups: BTreeMap<String, String>,
    ) -> Result<(), String> {
        self.mutate(scope, |config| {
            let mut all_setups = config
                .runtimes
                .get(runtime_id)
                .map(|existing| existing.setups.clone())
                .unwrap_or_default();
            all_setups.extend(setups);
            config.runtimes.insert(
                runtime_id.to_string(),
                RuntimeConfig {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    version: version.to_string(),
                    download_url: download_url.to_string(),
                    installed_at: Some(now_secs()),
                    setups: all_setups,
                },
            );
        })
    }

    /// Runtimes of an executor still to download or to set up for it, see `runtimes_to_set_up`
    ///
    /// # Arguments
    /// * `scope` - storage scope
    /// * `executor_id` - &str
    /// * `executor` - &ExecutorConfig
    ///
    /// # Returns
    /// Runtime ids in the order of the executor
    pub fn runtimes_to_set_up(&self, scope: &Scope, executor_id: &str, executor: &ExecutorConfig) -> Vec<String> {
        self.read(scope, |config| runtimes_to_set_up(executor_id, executor, &config.runtimes, scope))
    }

    /// Install folders of runtimes
    ///
    /// # Arguments
    /// * `scope` - storage scope
    /// * `runtime_ids` - ids in order
    ///
    /// # Returns
    /// Paths of the installed ones
    pub fn resolve_runtime_paths(&self, scope: &Scope, runtime_ids: &[String]) -> Vec<PathBuf> {
        runtime_ids
            .iter()
            .map(|r_id| scope.runtime_dir(r_id))
            .collect()
    }
}

/// Helper Method: Writes the library file
///
/// # Arguments
/// * `scope` - storage scope
/// * `config` - library
///
/// # Returns
/// Ok when written
///
/// # Errors
/// Err when writing fails
fn persist(scope: &Scope, config: &LibraryConfig) -> Result<(), String> {
    let data = serde_json::to_vec_pretty(config).map_err(|e| e.to_string())?;
    write_atomic(&scope.config_file(), &data)
}

/// Helper Method: Reads the library file
///
/// # Arguments
/// * `scope` - storage scope
///
/// # Returns
/// LibraryConfig, empty if missing or broken
fn load_config(scope: &Scope) -> LibraryConfig {
    if let Ok(data) = fs::read_to_string(scope.config_file()) {
        if let Ok(config) = serde_json::from_str::<LibraryConfig>(&data) {
            return config;
        }
    }
    LibraryConfig::default()
}

/// Folder exists and is not empty
///
/// # Arguments
/// * `path` - &PathBuf
///
/// # Returns
/// bool
pub(crate) fn dir_has_content(path: &PathBuf) -> bool {
    fs::read_dir(path)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

/// Helper Method: First executor for Linux whose runtimes are installed
///
/// # Arguments
/// * `executors` - known executors
/// * `installed_runtimes` - installed runtimes
/// * `scope` - storage scope
///
/// # Returns
/// Executor id, None if none fits
fn select_linux_executor_id(
    executors: Option<&HashMap<String, ExecutorConfig>>,
    installed_runtimes: &BTreeMap<String, RuntimeConfig>,
    scope: &Scope,
) -> Option<String> {
    let execs = executors?;
    let linux_execs: Vec<(&String, &ExecutorConfig)> = execs
        .iter()
        .filter(|(_, e)| e.host_os.eq_ignore_ascii_case("linux"))
        .collect();

    if linux_execs.is_empty() {
        return None;
    }

    // 1. Prefer a Linux executor whose linked runtimes are all installed locally
    for (key_id, exec) in &linux_execs {
        let eff_id = if exec.id.trim().is_empty() { *key_id } else { &exec.id };
        if runtimes_to_set_up(eff_id, exec, installed_runtimes, scope).is_empty() {
            return Some(eff_id.clone());
        }
    }

    // 2. Otherwise return the first assigned Linux executor
    linux_execs.first().map(|(key_id, exec)| {
        if exec.id.trim().is_empty() {
            (*key_id).clone()
        } else {
            exec.id.clone()
        }
    })
}

/// Config of a game
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
/// * `store` - config store of the app
///
/// # Returns
/// GameConfig
///
/// # Errors
/// Err when the store fails
#[tauri::command]
pub fn get_game_config(
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    store: tauri::State<'_, ConfigStore>,
) -> Result<GameConfig, String> {
    Ok(store.game_config(&Scope::new(&base_path, &server_url, &user_id), &game_id))
}

/// Configs of all games
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `store` - config store of the app
///
/// # Returns
/// Map game id to config
///
/// # Errors
/// Err when the store fails
#[tauri::command]
pub fn list_game_configs(
    base_path: String,
    server_url: String,
    user_id: String,
    store: tauri::State<'_, ConfigStore>,
) -> Result<BTreeMap<String, GameConfig>, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    Ok(store.read(&scope, |config| config.games.clone()))
}

/// Stores the config of a game
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
/// * `config` - new config
/// * `store` - config store of the app
///
/// # Returns
/// Ok when saved
///
/// # Errors
/// Err when saving fails
#[tauri::command]
pub fn update_game_config(
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    config: GameConfig,
    store: tauri::State<'_, ConfigStore>,
) -> Result<(), String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    store.mutate(&scope, |library| {
        let existing = library.games.get(&game_id);
        let installed = existing.map(|e| e.installed).unwrap_or(config.installed);
        let installed_at = existing.and_then(|e| e.installed_at);
        let last_played = existing.and_then(|e| e.last_played);
        let playtime = existing.map(|e| e.playtime_seconds).unwrap_or(0);
        // Sync state and save entries are not the UI's to change, server and sync keep them
        let save_sync = existing.map(|e| e.save_sync.clone()).unwrap_or_default();
        let save_entries = existing.map(|e| e.save_entries.clone()).unwrap_or(config.save_entries.clone());

        library.games.insert(
            game_id.clone(),
            GameConfig {
                installed,
                installed_at,
                last_played,
                playtime_seconds: playtime,
                save_sync,
                save_entries,
                ..config
            },
        );
    })
}

/// Installed runtimes
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `store` - config store of the app
///
/// # Returns
/// Map runtime id to config
///
/// # Errors
/// Err when the store fails
#[tauri::command]
pub fn list_runtimes(
    base_path: String,
    server_url: String,
    user_id: String,
    store: tauri::State<'_, ConfigStore>,
) -> Result<BTreeMap<String, RuntimeConfig>, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    Ok(store.read(&scope, |config| config.runtimes.clone()))
}

/// Known executors
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `store` - config store of the app
///
/// # Returns
/// Map executor id to config
///
/// # Errors
/// Err when the store fails
#[tauri::command]
pub fn list_executors(
    base_path: String,
    server_url: String,
    user_id: String,
    store: tauri::State<'_, ConfigStore>,
) -> Result<BTreeMap<String, ExecutorConfig>, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    Ok(store.read(&scope, |config| {
        let mut executors = config.executors.clone();
        for (id, executor) in executors.iter_mut() {
            executor.runtimes_to_set_up = runtimes_to_set_up(id, executor, &config.runtimes, &scope);
        }
        executors
    }))
}

/// Stores an executor sent by the server
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `executor_id` - id of the executor
/// * `executor` - executor
/// * `store` - config store of the app
///
/// # Returns
/// Ok when saved
///
/// # Errors
/// Err when saving fails
#[tauri::command]
pub fn save_local_executor(
    base_path: String,
    server_url: String,
    user_id: String,
    executor_id: String,
    mut executor: ExecutorConfig,
    store: tauri::State<'_, ConfigStore>,
) -> Result<(), String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    executor.id = executor_id;
    executor.is_local_override = true;
    store.upsert_executor(&scope, executor)
}

/// Deletes a runtime with its folder
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `runtime_id` - id of the runtime
/// * `store` - config store of the app
///
/// # Returns
/// Ok when removed
///
/// # Errors
/// Err when a game needs it or deleting fails
#[tauri::command]
pub async fn remove_runtime(
    base_path: String,
    server_url: String,
    user_id: String,
    runtime_id: String,
    store: tauri::State<'_, ConfigStore>,
) -> Result<(), String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let runtime_dir = scope.runtime_dir(&runtime_id);

    // Run OnRuntimeUninstall for any executor that links this runtime
    let linked_executors: Vec<ExecutorConfig> = store.read(&scope, |cfg| {
        cfg.executors
            .values()
            .filter(|ex| ex.runtime_ids.iter().any(|id| id == &runtime_id))
            .cloned()
            .collect()
    });

    for exec in linked_executors {
        if let Some(plan) = exec.execution_plan {
            let runtime_paths = store.resolve_runtime_paths(&scope, &exec.runtime_ids);
            let ctx = ExecutionContext {
                runtime_paths,
                ..Default::default()
            };
            if let Err(err) = ExecutionRunner::run_phase(StepPhase::OnRuntimeUninstall, &plan, &ctx).await {
                eprintln!("[ConfigManager] OnRuntimeUninstall error for executor '{}': {}", exec.name, err);
            }
        }
    }

    store.mutate(&scope, |config| {
        config.runtimes.remove(&runtime_id);
    })?;
    let _ = fs::remove_dir_all(runtime_dir);
    Ok(())
}

/// Runs the uninstall steps and deletes a game
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
/// * `store` - config store of the app
///
/// # Returns
/// Ok when removed
///
/// # Errors
/// Err when a step or deleting fails
#[tauri::command]
pub async fn uninstall_game(
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    store: tauri::State<'_, ConfigStore>,
) -> Result<(), String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    // While the folder is deleted, it must not look like a game copied in by hand
    let _busy = UninstallGuard::take(&game_id);
    let config = store.game_config(&scope, &game_id);

    if let Some(exec_id) = config.executor_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(exec_cfg) = store.executor_config(&scope, exec_id) {
            if let Some(plan) = exec_cfg.execution_plan {
                let game_dir = scope.game_dir(&game_id);
                let game_exe = config.exe_path.as_deref().map(|exe| game_dir.join(exe));
                let exe_dir = game_exe
                    .as_ref()
                    .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                    .unwrap_or_else(|| game_dir.clone());
                let runtime_paths = store.resolve_runtime_paths(&scope, &exec_cfg.runtime_ids);
                let prefix_path = plan.prefix_path(scope.prefix_dir(&game_id, exec_id));

                let ctx = ExecutionContext {
                    runtime_paths,
                    game_dir: Some(game_dir),
                    game_exe,
                    exe_dir: Some(exe_dir),
                    prefix_path,
                    launch_options: config.start_options,
                    user_id: Some(user_id.clone()),
                    ..Default::default()
                };

                if let Err(err) = ExecutionRunner::run_phase(StepPhase::OnGameUninstall, &plan, &ctx).await {
                    eprintln!("[ConfigManager] OnGameUninstall execution error: {}", err);
                }
            }
        }
    }

    store.mutate(&scope, |config| {
        if let Some(game) = config.games.get_mut(&game_id) {
            game.installed = false;
            game.installed_at = None;
        }
    })?;

    let game_dir = scope.game_dir(&game_id);
    if game_dir.exists() {
        fs::remove_dir_all(game_dir).map_err(|e| e.to_string())?;
    }

    let prefixes_root = scope.prefixes_dir();
    let prefix_pattern = format!("{}_", game_id);
    if let Ok(entries) = fs::read_dir(&prefixes_root) {
        for entry in entries.flatten() {
            if let Ok(name) = entry.file_name().into_string() {
                if name == game_id || name.starts_with(&prefix_pattern) {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
    }

    Ok(())
}

/// Games being uninstalled right now: their folder is still there while it is deleted
static UNINSTALLING: std::sync::LazyLock<Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

/// Marks a game as being uninstalled for as long as it lives
pub struct UninstallGuard(String);

impl UninstallGuard {
    /// Marks a game as being uninstalled
    ///
    /// # Arguments
    /// * `game_id` - id of the game
    ///
    /// # Returns
    /// Guard that removes the mark when dropped
    pub fn take(game_id: &str) -> Self {
        UNINSTALLING.lock().unwrap().insert(game_id.to_string());
        Self(game_id.to_string())
    }
}

impl Drop for UninstallGuard {
    /// Removes the uninstall mark
    fn drop(&mut self) {
        UNINSTALLING.lock().unwrap().remove(&self.0);
    }
}

/// What the library check repaired
#[derive(Debug, Default, Serialize)]
pub struct VerifyReport {
    pub games_reset: Vec<String>,
    /// Game folders that appeared without a download, copied in by hand: now shown as installed
    pub games_found: Vec<String>,
    pub runtimes_removed: Vec<String>,
}

/// Brings the `installed` flags in line with the games folder: a folder that is gone or empty is not installed, a
/// folder with content is, e.g. copied in by hand, only the flag: no install steps run, if the prefix is missing, the
/// start reports it and "Reinitialize" sets the game up, skipped: folders of a download / import, running or paused:
/// `tmp/<id>` exists, or `busy` and games being uninstalled
///
/// # Arguments
/// * `config` - &mut LibraryConfig
/// * `scope` - &Scope
/// * `busy` - &dyn Fn(&str) -> bool
///
/// # Returns
/// VerifyReport
pub fn reconcile_installed(config: &mut LibraryConfig, scope: &Scope, busy: &dyn Fn(&str) -> bool) -> VerifyReport {
    let mut report = VerifyReport::default();

    for (game_id, game) in config.games.iter_mut() {
        if game.installed && !dir_has_content(&scope.game_dir(game_id)) {
            game.installed = false;
            game.installed_at = None;
            report.games_reset.push(game_id.clone());
        }
    }

    let games_dir = storage::games_dir(&scope.base_path, &scope.server_url, &scope.user_id);
    let mut found: Vec<String> = fs::read_dir(&games_dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|id| !id.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    let uninstalling = UNINSTALLING.lock().unwrap().clone();
    for game_id in found {
        if config.games.get(&game_id).map(|g| g.installed).unwrap_or(false)
            || uninstalling.contains(&game_id)
            || busy(&game_id)
            || storage::task_tmp_dir(&scope.base_path, &scope.server_url, &scope.user_id, &game_id).exists()
            || !dir_has_content(&scope.game_dir(&game_id))
        {
            continue;
        }
        let game = config.games.entry(game_id.clone()).or_default();
        game.installed = true;
        game.installed_at = Some(now_secs());
        report.games_found.push(game_id);
    }

    let stale: Vec<String> = config
        .runtimes
        .keys()
        .filter(|id| !dir_has_content(&scope.runtime_dir(id)))
        .cloned()
        .collect();
    for id in stale {
        config.runtimes.remove(&id);
        report.runtimes_removed.push(id);
    }

    report
}

/// Resets games and runtimes whose folders are missing
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `store` - config store of the app
/// * `downloads` - download manager of the app
///
/// # Returns
/// VerifyReport
///
/// # Errors
/// Err when saving fails
#[tauri::command]
pub fn verify_library(
    base_path: String,
    server_url: String,
    user_id: String,
    store: tauri::State<'_, ConfigStore>,
    downloads: tauri::State<'_, crate::library::download::DownloadManager>,
) -> Result<VerifyReport, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    // Read-only first: the config is only written when something changed, this runs every few seconds
    let changed = store.read(&scope, |config| {
        let mut probe = config.clone();
        let report = reconcile_installed(&mut probe, &scope, &|id| downloads.is_running(id));
        !(report.games_reset.is_empty() && report.games_found.is_empty() && report.runtimes_removed.is_empty())
    });
    if !changed {
        return Ok(VerifyReport::default());
    }
    store.mutate(&scope, |config| reconcile_installed(config, &scope, &|id| downloads.is_running(id)))
}

#[cfg(test)]
#[path = "../../tests/library/config_test.rs"]
mod tests;

/// The server's games with their executable, save entries and executors, `/api/gm/games`
///
/// # Arguments
/// * `server_url` - &str
/// * `jwt` - &str
///
/// # Returns
/// Result<HashMap<String, BackendGameEntity>, String>
///
/// # Errors
/// Err with the reason when it fails
pub(crate) async fn fetch_backend_games(
    server_url: &str,
    jwt: &str,
) -> Result<HashMap<String, BackendGameEntity>, String> {
    let url = format!("{}/api/gm/games", server_url.trim_end_matches('/'));
    let res = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .unwrap_or_default()
        .get(&url)
        .header("Authorization", format!("Bearer {}", jwt.trim_matches('"')))
        .send()
        .await
        .map_err(|e| format!("Network error fetching game settings: {}", e))?;

    if !res.status().is_success() {
        return Err(format!("Server returned status {}", res.status()));
    }

    let raw_text = res.text().await.map_err(|e| e.to_string())?;
    serde_json::from_str(&raw_text).map_err(|e| format!("Failed to parse server JSON: {}", e))
}

/// Loads the game config from the server again
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
/// * `jwt` - JWT of the user
/// * `store` - config store of the app
///
/// # Returns
/// New GameConfig
///
/// # Errors
/// Err when the server or saving fails
#[tauri::command]
pub async fn reinitialize_game(
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    jwt: String,
    store: tauri::State<'_, ConfigStore>,
) -> Result<GameConfig, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let config = store.game_config(&scope, &game_id);

    if let Some(exec_id) = config.executor_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(exec_cfg) = store.executor_config(&scope, exec_id) {
            if let Some(plan) = exec_cfg.execution_plan {
                let game_dir = scope.game_dir(&game_id);
                let game_exe = config.exe_path.as_deref().map(|exe| game_dir.join(exe));
                let exe_dir = game_exe
                    .as_ref()
                    .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                    .unwrap_or_else(|| game_dir.clone());
                let runtime_paths = store.resolve_runtime_paths(&scope, &exec_cfg.runtime_ids);
                let prefix_path = plan.prefix_path(scope.prefix_dir(&game_id, exec_id));

                let ctx = ExecutionContext {
                    runtime_paths,
                    game_dir: Some(game_dir),
                    game_exe,
                    exe_dir: Some(exe_dir),
                    prefix_path,
                    launch_options: config.start_options.clone(),
                    user_id: Some(user_id.clone()),
                    ..Default::default()
                };

                if let Err(err) = ExecutionRunner::run_phase(StepPhase::OnGameUninstall, &plan, &ctx).await {
                    eprintln!("[Reinitialize] OnGameUninstall execution error: {}", err);
                }
            }
        }
    }

    let games = fetch_backend_games(&server_url, &jwt).await?;

    let backend_game = games
        .get(&game_id)
        .ok_or_else(|| format!("Game '{}' not found on server.", game_id))?;

    let updated_config = store.mutate(&scope, |library| {
        if let Some(ref game_execs) = backend_game.game_executors {
            for (k_id, ex) in game_execs {
                let id = if ex.id.trim().is_empty() { k_id.clone() } else { ex.id.clone() };
                let keep_local = library
                    .executors
                    .get(&id)
                    .map(|existing| existing.is_local_override)
                    .unwrap_or(false);
                if !keep_local {
                    let mut to_store = ex.clone();
                    to_store.id = id.clone();
                    library.executors.insert(id, to_store);
                }
            }
        }

        let default_executor_id = select_linux_executor_id(
            backend_game.game_executors.as_ref(),
            &library.runtimes,
            &scope,
        );

        let existing = library.games.get(&game_id);
        let installed = existing.map(|e| e.installed).unwrap_or(true);
        let installed_at = existing.and_then(|e| e.installed_at);
        let last_played = existing.and_then(|e| e.last_played);
        let playtime = existing.map(|e| e.playtime_seconds).unwrap_or(0);
        let save_sync = existing.map(|e| e.save_sync.clone()).unwrap_or_default();
        let owning_game_id = existing.and_then(|e| e.owning_game_id.clone());
        let isolate_network = existing.map(|e| e.isolate_network).unwrap_or(false);

        let new_cfg = GameConfig {
            installed,
            exe_path: backend_game.exec_path.clone(),
            save_entries: backend_game.save_entries.clone(),
            save_sync,
            owning_game_id,
            executor_id: default_executor_id,
            start_options: None,
            isolate_network,
            installed_at,
            last_played,
            playtime_seconds: playtime,
        };

        library.games.insert(game_id.clone(), new_cfg.clone());
        new_cfg
    })?;

    if let Some(exec_id) = updated_config.executor_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(exec_cfg) = store.executor_config(&scope, exec_id) {
            if let Some(plan) = exec_cfg.execution_plan {
                let game_dir = scope.game_dir(&game_id);
                let game_exe = updated_config.exe_path.as_deref().map(|exe| game_dir.join(exe));
                let exe_dir = game_exe
                    .as_ref()
                    .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                    .unwrap_or_else(|| game_dir.clone());
                let runtime_paths = store.resolve_runtime_paths(&scope, &exec_cfg.runtime_ids);
                let prefix_path = plan.prefix_path(scope.prefix_dir(&game_id, exec_id));
                if let Some(dir) = &prefix_path {
                    let _ = fs::create_dir_all(dir);
                }

                let ctx = ExecutionContext {
                    runtime_paths,
                    game_dir: Some(game_dir),
                    game_exe,
                    exe_dir: Some(exe_dir),
                    prefix_path,
                    launch_options: updated_config.start_options.clone(),
                    user_id: Some(user_id),
                    ..Default::default()
                };

                if let Err(err) = ExecutionRunner::run_phase(StepPhase::OnGameInstall, &plan, &ctx).await {
                    eprintln!("[Reinitialize] OnGameInstall execution error: {}", err);
                }
            }
        }
    }

    Ok(updated_config)
}

/// Runtimes of an executor that are not ready for it: not downloaded, or downloaded without its current
/// ON_RUNTIME_INSTALL steps for them, e.g. downloaded for another executor before this one existed, or its plan
/// changed since. Downloading such a runtime again runs the steps. Native executors need none
///
/// # Arguments
/// * `executor_id` - &str
/// * `executor` - &ExecutorConfig
/// * `runtimes` - installed runtimes of the user
/// * `scope` - storage scope
///
/// # Returns
/// Runtime ids in the order of the executor
pub fn runtimes_to_set_up(
    executor_id: &str,
    executor: &ExecutorConfig,
    runtimes: &BTreeMap<String, RuntimeConfig>,
    scope: &Scope,
) -> Vec<String> {
    if executor.operator_type.eq_ignore_ascii_case("NativeOperator") {
        return Vec::new();
    }
    executor
        .runtime_ids
        .iter()
        .enumerate()
        .map(|(index, id)| (index, id.trim()))
        .filter(|(_, id)| !id.is_empty())
        .filter(|(index, id)| {
            let Some(installed) = runtimes.get(*id).filter(|_| scope.runtime_dir(id).is_dir()) else {
                return true;
            };
            match executor.execution_plan.as_ref().and_then(|plan| runtime_setup_key(plan, *index)) {
                Some(key) => installed.setups.get(executor_id) != Some(&key),
                None => false,
            }
        })
        .map(|(_, id)| id.to_string())
        .collect()
}

/// Key of the ON_RUNTIME_INSTALL steps a plan runs for its runtime at `index`, the SHA-256 of the steps: changes
/// when the steps change. None if the plan has no such steps for it
///
/// # Arguments
/// * `plan` - &ExecutionPlan
/// * `index` - usize position of the runtime in the executor
///
/// # Returns
/// Option<String>
pub fn runtime_setup_key(plan: &ExecutionPlan, index: usize) -> Option<String> {
    use sha2::{Digest, Sha256};
    let active = HashMap::from([(index, PathBuf::new())]);
    let steps: Vec<_> = plan
        .steps
        .iter()
        .filter(|step| {
            step.phase == StepPhase::OnRuntimeInstall
                && ExecutionRunner::step_matches_active_runtime_install(step, &active)
        })
        .collect();
    if steps.is_empty() {
        return None;
    }
    let text = serde_json::to_string(&steps).ok()?;
    Some(format!("{:x}", Sha256::digest(text.as_bytes())))
}
