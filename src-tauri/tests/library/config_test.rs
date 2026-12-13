//! Tests for `src/library/config.rs`, included there as child module `tests`

use super::*;
use std::time::SystemTime;

/// Temp library of a test, deleted when dropped
struct Library {
    root: PathBuf,
    scope: Scope,
}

impl Library {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "fream-config-test-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let scope = Scope::new(root.to_str().unwrap(), "http://localhost:8080", "user-1");
        Self { root, scope }
    }

    /// Helper Method: Creates a game folder with files
    ///
    /// # Arguments
    /// * `id` - game id
    /// * `files` - file names
    fn folder(&self, id: &str, files: &[&str]) {
        let dir = self.scope.game_dir(id);
        fs::create_dir_all(&dir).unwrap();
        for file in files {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"data").unwrap();
        }
    }

    /// Helper Method: Creates the temp folder of a task
    ///
    /// # Arguments
    /// * `id` - task id
    fn task_tmp(&self, id: &str) {
        fs::create_dir_all(storage::task_tmp_dir(&self.scope.base_path, &self.scope.server_url, &self.scope.user_id, id))
            .unwrap();
    }
}

impl Drop for Library {
    /// Deletes the temp library
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Helper Method: Game is marked installed
///
/// # Arguments
/// * `config` - library
/// * `id` - game id
///
/// # Returns
/// true if installed
fn installed(config: &LibraryConfig, id: &str) -> bool {
    config.games.get(id).map(|g| g.installed).unwrap_or(false)
}

/// A folder copied in by hand is shown as installed without anything else
#[test]
fn a_folder_copied_in_by_hand_is_shown_as_installed_without_anything_else() {
    let lib = Library::new();
    lib.folder("copied", &["Game.exe", "data/level.pak"]);
    let mut config = LibraryConfig::default();

    let report = reconcile_installed(&mut config, &lib.scope, &|_| false);
    assert_eq!(report.games_found, vec!["copied".to_string()]);
    let game = &config.games["copied"];
    assert!(game.installed && game.installed_at.is_some());
    // Only the flag: no executor, no exe, no prefix, the start / "Reinitialize" handles that
    assert!(game.executor_id.is_none() && game.exe_path.is_none());
    assert!(!lib.scope.prefixes_dir().exists());

    // Nothing changes on the next look
    let again = reconcile_installed(&mut config, &lib.scope, &|_| false);
    assert!(again.games_found.is_empty() && again.games_reset.is_empty());
}

/// Settings of an uninstalled game are kept when its folder comes back
#[test]
fn settings_of_an_uninstalled_game_are_kept_when_its_folder_comes_back() {
    let lib = Library::new();
    let mut config = LibraryConfig::default();
    config.games.insert(
        "back".into(),
        GameConfig { exe_path: Some("ACFC.exe".into()), executor_id: Some("exec".into()), playtime_seconds: 131, ..Default::default() },
    );
    lib.folder("back", &["ACFC.exe"]);
    let report = reconcile_installed(&mut config, &lib.scope, &|_| false);
    assert_eq!(report.games_found, vec!["back".to_string()]);
    let game = &config.games["back"];
    assert!(game.installed);
    assert_eq!((game.exe_path.as_deref(), game.executor_id.as_deref(), game.playtime_seconds), (Some("ACFC.exe"), Some("exec"), 131));
}

/// Downloads imports uninstalls and empty folders are left alone
#[test]
fn downloads_imports_uninstalls_and_empty_folders_are_left_alone() {
    let lib = Library::new();
    lib.folder("running-download", &["part.bin"]);
    lib.folder("paused-download", &["part.bin"]);
    lib.task_tmp("paused-download");
    lib.folder("uninstalling", &["Game.exe"]);
    lib.folder("empty", &[]);
    fs::create_dir_all(lib.scope.game_dir(".hidden")).unwrap();
    fs::write(lib.scope.game_dir(".hidden").join("x"), b"x").unwrap();

    let guard = UninstallGuard::take("uninstalling");
    let mut config = LibraryConfig::default();
    let report = reconcile_installed(&mut config, &lib.scope, &|id| id == "running-download");
    assert!(report.games_found.is_empty(), "{:?}", report.games_found);
    assert!(config.games.is_empty());

    // Once the uninstall is over, and had it left the folder, it counts again
    drop(guard);
    let report = reconcile_installed(&mut config, &lib.scope, &|id| id == "running-download");
    assert_eq!(report.games_found, vec!["uninstalling".to_string()]);
}

/// An installed game whose folder is gone or empty is reset
#[test]
fn an_installed_game_whose_folder_is_gone_or_empty_is_reset() {
    let lib = Library::new();
    let mut config = LibraryConfig::default();
    for id in ["gone", "emptied", "fine"] {
        config.games.insert(id.into(), GameConfig { installed: true, installed_at: Some(1), ..Default::default() });
    }
    lib.folder("emptied", &[]);
    lib.folder("fine", &["Game.exe"]);
    let report = reconcile_installed(&mut config, &lib.scope, &|_| false);
    let mut reset = report.games_reset.clone();
    reset.sort();
    assert_eq!(reset, vec!["emptied".to_string(), "gone".to_string()]);
    assert!(!installed(&config, "gone") && !installed(&config, "emptied") && installed(&config, "fine"));
    assert!(report.games_found.is_empty());
}

/// No games folder changes nothing
#[test]
fn no_games_folder_changes_nothing() {
    let lib = Library::new();
    let mut config = LibraryConfig::default();
    let report = reconcile_installed(&mut config, &lib.scope, &|_| false);
    assert!(report.games_found.is_empty() && report.games_reset.is_empty() && report.runtimes_removed.is_empty());
}

/// Helper Method: Executor with two runtimes, runtime 1 is copied by an ON_RUNTIME_INSTALL step, runtime 0 has none
///
/// # Arguments
/// * `copy_target` - &str file name the step copies runtime 1 to
///
/// # Returns
/// ExecutorConfig
fn executor_copying_runtime_one(copy_target: &str) -> ExecutorConfig {
    serde_json::from_value(serde_json::json!({
        "id": "exec-a",
        "operatorType": "CompatibilityRuntimeOperator",
        "hostOs": "LINUX",
        "runtimeIds": ["rt-0", "rt-1"],
        "executionPlan": {
            "steps": [
                { "phase": "ON_RUNTIME_INSTALL", "type": "EXECUTE_COMMAND",
                  "commandOrPath": format!("/bin/cp \"{{DOWNLOADED_ENTITY_1}}\" \"{{RUNTIME_PATH_1}}/{}\"", copy_target) },
                { "phase": "ON_GAME_START", "type": "EXECUTE_COMMAND", "commandOrPath": "\"{RUNTIME_PATH_0}/run\"" }
            ]
        }
    }))
    .unwrap()
}

/// Helper Method: Installed runtime entry with the given setups
///
/// # Arguments
/// * `setups` - executor id and key pairs
///
/// # Returns
/// RuntimeConfig
fn installed_runtime(setups: &[(&str, String)]) -> RuntimeConfig {
    RuntimeConfig {
        setups: setups.iter().map(|(id, key)| (id.to_string(), key.clone())).collect(),
        ..Default::default()
    }
}

/// A runtime counts for an executor only when it is downloaded and its current ON_RUNTIME_INSTALL steps ran for it
#[test]
fn a_runtime_is_ready_only_when_the_executor_steps_ran_for_it() {
    let lib = Library::new();
    let executor = executor_copying_runtime_one("firmware.tar.gz");
    let plan = executor.execution_plan.clone().unwrap();
    assert_eq!(runtime_setup_key(&plan, 0), None, "runtime 0 has no steps");
    let key = runtime_setup_key(&plan, 1).expect("runtime 1 has a step");

    let mut runtimes = BTreeMap::new();
    assert_eq!(runtimes_to_set_up("exec-a", &executor, &runtimes, &lib.scope), vec!["rt-0", "rt-1"], "nothing downloaded");

    fs::create_dir_all(lib.scope.runtime_dir("rt-0")).unwrap();
    fs::create_dir_all(lib.scope.runtime_dir("rt-1")).unwrap();
    runtimes.insert("rt-0".to_string(), installed_runtime(&[]));
    runtimes.insert("rt-1".to_string(), installed_runtime(&[("exec-other", "x".to_string())]));
    assert_eq!(
        runtimes_to_set_up("exec-a", &executor, &runtimes, &lib.scope),
        vec!["rt-1"],
        "downloaded for another executor, this one's copy step never ran"
    );

    runtimes.insert("rt-1".to_string(), installed_runtime(&[("exec-a", key)]));
    assert!(runtimes_to_set_up("exec-a", &executor, &runtimes, &lib.scope).is_empty());

    let changed = executor_copying_runtime_one("firmware.zip");
    assert_eq!(runtimes_to_set_up("exec-a", &changed, &runtimes, &lib.scope), vec!["rt-1"], "the steps changed");

    fs::remove_dir_all(lib.scope.runtime_dir("rt-0")).unwrap();
    assert_eq!(runtimes_to_set_up("exec-a", &executor, &runtimes, &lib.scope), vec!["rt-0"], "folder gone");
}

/// A native executor needs no runtimes, the list for the UI carries what is still to set up
#[test]
fn native_executors_need_nothing_and_the_list_carries_the_open_runtimes() {
    let lib = Library::new();
    let mut native = executor_copying_runtime_one("firmware.tar.gz");
    native.operator_type = "NativeOperator".to_string();
    assert!(runtimes_to_set_up("exec-a", &native, &BTreeMap::new(), &lib.scope).is_empty());

    let stored = serde_json::to_value(executor_copying_runtime_one("firmware.tar.gz")).unwrap();
    assert!(stored.get("runtimesToSetUp").is_none(), "stored executors leave it empty, it is not written");
    let read: ExecutorConfig = serde_json::from_value(serde_json::json!({ "id": "x", "runtimesToSetUp": ["rt-0"] })).unwrap();
    assert!(read.runtimes_to_set_up.is_empty(), "never taken from the UI");
}

/// Setups of a runtime add up, a new download keeps the executors set up before
#[test]
fn runtime_setups_add_up_over_downloads() {
    let lib = Library::new();
    let store = ConfigStore::default();
    store.mark_runtime_installed(&lib.scope, "rt-1", "fw", "test", "1", "", BTreeMap::from([("a".to_string(), "k1".to_string())])).unwrap();
    store.mark_runtime_installed(&lib.scope, "rt-1", "fw", "test", "1", "", BTreeMap::from([("b".to_string(), "k2".to_string())])).unwrap();
    let setups = store.read(&lib.scope, |config| config.runtimes["rt-1"].setups.clone());
    assert_eq!(setups, BTreeMap::from([("a".to_string(), "k1".to_string()), ("b".to_string(), "k2".to_string())]));
}
