use super::*;
use crate::library::execution::{ExecutionContext, ExecutionPlan};

/// Helper Method: Game save entry
///
/// # Arguments
/// * `name` - entry name
/// * `path` - path
///
/// # Returns
/// SaveEntry
fn entry(name: &str, path: &str) -> SaveEntry {
    SaveEntry {
        name: name.into(),
        path: path.into(),
        kind: SaveEntryKind::Directory,
        binding: SaveBinding::Game,
        share_key: None,
        per_device: false,
    }
}

/// Helper Method: Plan with save entries and variables
///
/// # Arguments
/// * `entries` - entries
/// * `mode` - merge mode
/// * `vars` - path variables
///
/// # Returns
/// ExecutionPlan
fn plan(entries: Vec<SaveEntry>, mode: SaveEntriesMode, vars: &[(&str, &str)]) -> ExecutionPlan {
    ExecutionPlan {
        save_entries: entries,
        save_entries_mode: mode,
        path_variables: vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        uses_prefix: true,
        ..Default::default()
    }
}

/// Helper Method: Name, source and path per entry
///
/// # Arguments
/// * `entries` - effective entries
///
/// # Returns
/// List of triples
fn names(entries: &[EffectiveEntry]) -> Vec<(String, EntrySource, String)> {
    entries.iter().map(|e| (e.entry.name.clone(), e.source, e.entry.path.clone())).collect()
}

/// Merge replaces by name and appends
#[test]
fn merge_replaces_by_name_and_appends() {
    let game = vec![entry("saves", "{GAME_DIR}/saves"), entry("config", "{GAME_DIR}/cfg")];
    let p = plan(vec![entry("extra", "{PREFIX_PATH}/x"), entry("saves", "{PREFIX_PATH}/steam_saves")], SaveEntriesMode::Merge, &[]);
    assert_eq!(
        names(&effective_entries(&game, Some(&p))),
        vec![
            ("saves".into(), EntrySource::Plan, "{PREFIX_PATH}/steam_saves".into()),
            ("config".into(), EntrySource::Game, "{GAME_DIR}/cfg".into()),
            ("extra".into(), EntrySource::Plan, "{PREFIX_PATH}/x".into()),
        ]
    );
}

/// Replace uses only the plan
#[test]
fn replace_uses_only_the_plan() {
    let game = vec![entry("saves", "{GAME_DIR}/saves")];
    let p = plan(vec![entry("emu", "{PREFIX_PATH}/bis/user")], SaveEntriesMode::Replace, &[]);
    assert_eq!(names(&effective_entries(&game, Some(&p))), vec![("emu".into(), EntrySource::Plan, "{PREFIX_PATH}/bis/user".into())]);
    // Replace with an empty plan list: nothing is synchronised
    assert!(effective_entries(&game, Some(&plan(vec![], SaveEntriesMode::Replace, &[]))).is_empty());
    // No executor: only the game's entries
    assert_eq!(effective_entries(&game, None).len(), 1);
}

/// Helper Method: Context with a game folder
///
/// # Arguments
/// * `root` - game folder
///
/// # Returns
/// ExecutionContext
fn ctx(root: &str) -> ExecutionContext {
    ExecutionContext {
        game_dir: Some(format!("{}/games/g1", root).into()),
        prefix_path: Some(format!("{}/prefixes/g1_exec", root).into()),
        user_id: Some("user".into()),
        ..Default::default()
    }
}

/// Helper Method: Resolves entries for this device
///
/// # Arguments
/// * `entries` - game entries
/// * `p` - plan
/// * `executor` - executor id
///
/// # Returns
/// Resolved entries
fn resolve(entries: Vec<SaveEntry>, p: &ExecutionPlan, executor: Option<&str>) -> Vec<ResolvedEntry> {
    let c = ctx("/data");
    let effective = effective_entries(&[], Some(&plan(entries, SaveEntriesMode::Merge, &[])))
        .into_iter()
        .collect::<Vec<_>>();
    let vars = save_variables(Some(p), &c);
    let roots = vec![PathBuf::from("/data/games/g1"), PathBuf::from("/data/prefixes/g1_exec"), PathBuf::from("/home/u")];
    resolve_entries(&effective, &vars, &roots, executor, "device-1")
}

/// Path variables resolve in chains
#[test]
fn path_variables_resolve_in_chains() {
    let p = plan(vec![], SaveEntriesMode::Merge, &[
        ("DRIVE_C", "{PREFIX_PATH}/pfx/drive_c"),
        ("USER_HOME", "{DRIVE_C}/users/steamuser"),
        ("DOCUMENTS", "{USER_HOME}/Documents"),
    ]);
    let resolved = resolve(vec![entry("saves", "{DOCUMENTS}/My Games/X")], &p, Some("exec"));
    assert_eq!(resolved[0].error, None);
    assert_eq!(
        resolved[0].path.as_deref(),
        Some(Path::new("/data/prefixes/g1_exec/pfx/drive_c/users/steamuser/Documents/My Games/X"))
    );
}

/// Unknown and cyclic variables are reported
#[test]
fn unknown_and_cyclic_variables_are_reported() {
    let p = plan(vec![], SaveEntriesMode::Merge, &[("A", "{B}"), ("B", "{A}")]);
    let resolved = resolve(vec![entry("a", "{A}/x"), entry("b", "{USER_HOME}/x")], &p, Some("exec"));
    // A variable that cannot be resolved is not defined at all
    assert_eq!(resolved[0].error, Some(SaveEntryError::UnknownPlaceholder { placeholder: "{A}".into() }));
    assert_eq!(resolved[1].error, Some(SaveEntryError::UnknownPlaceholder { placeholder: "{USER_HOME}".into() }));
}

/// Built in names cannot be redefined
#[test]
fn built_in_names_cannot_be_redefined() {
    let p = plan(vec![], SaveEntriesMode::Merge, &[("GAME_DIR", "/elsewhere")]);
    let resolved = resolve(vec![entry("a", "{GAME_DIR}/saves")], &p, Some("exec"));
    assert_eq!(resolved[0].path.as_deref(), Some(Path::new("/data/games/g1/saves")));
}

/// Prefix disabled without prefix
#[test]
fn prefix_disabled_without_prefix() {
    let mut p = plan(vec![], SaveEntriesMode::Merge, &[]);
    p.uses_prefix = false;
    let resolved = resolve(vec![entry("a", "{PREFIX_PATH}/x")], &p, Some("exec"));
    assert_eq!(resolved[0].error, Some(SaveEntryError::PrefixDisabled { placeholder: "{PREFIX_PATH}".into() }));
}

/// Paths must stay inside the roots
#[test]
fn paths_must_stay_inside_the_roots() {
    let p = plan(vec![], SaveEntriesMode::Merge, &[("OUT", "/etc"), ("REL", "relative")]);
    let resolved = resolve(vec![
        entry("root", "{GAME_DIR}"),
        entry("rootdot", "{GAME_DIR}/./"),
        entry("up", "{GAME_DIR}/../g2/saves"),
        entry("out", "{OUT}/passwd"),
        entry("rel", "{REL}/x"),
        entry("ok", "{GAME_DIR}/./saves//slot"),
    ], &p, Some("exec"));
    assert!(matches!(resolved[0].error, Some(SaveEntryError::IsRoot { .. })));
    assert!(matches!(resolved[1].error, Some(SaveEntryError::IsRoot { .. })));
    assert!(matches!(resolved[2].error, Some(SaveEntryError::ParentSegment { .. })));
    assert!(matches!(resolved[3].error, Some(SaveEntryError::OutsideRoots { .. })));
    assert!(matches!(resolved[4].error, Some(SaveEntryError::NotAbsolute { .. })));
    assert_eq!(resolved[5].error, None);
    assert_eq!(resolved[5].path.as_deref(), Some(Path::new("/data/games/g1/saves/slot")));
    // A sibling folder starting with the same name is outside
    let sibling = resolve(vec![entry("s", "{PREFIX_PATH}_other/x")], &p, Some("exec"));
    assert!(matches!(sibling[0].error, Some(SaveEntryError::OutsideRoots { .. })));
}

/// Overlapping entries are refused
#[test]
fn overlapping_entries_are_refused() {
    let p = plan(vec![], SaveEntriesMode::Merge, &[]);
    let resolved = resolve(vec![
        entry("saves", "{PREFIX_PATH}/data"),
        SaveEntry { kind: SaveEntryKind::File, ..entry("config", "{PREFIX_PATH}/data/Config.json") },
        entry("other", "{PREFIX_PATH}/database"),
    ], &p, Some("exec"));
    assert_eq!(resolved[0].error, Some(SaveEntryError::Overlap { other: "config".into() }));
    assert_eq!(resolved[1].error, Some(SaveEntryError::Overlap { other: "saves".into() }));
    // "/data" and "/database" only share a text prefix, not a folder
    assert_eq!(resolved[2].error, None);
}

/// Slots follow the binding
#[test]
fn slots_follow_the_binding() {
    let p = plan(vec![], SaveEntriesMode::Merge, &[]);
    let resolved = resolve(vec![
        entry("saves", "{GAME_DIR}/a"),
        SaveEntry { binding: SaveBinding::Group, ..entry("group", "{GAME_DIR}/b") },
        SaveEntry { binding: SaveBinding::Group, share_key: Some("emulator".into()), ..entry("keyed", "{GAME_DIR}/c") },
        SaveEntry { binding: SaveBinding::Global, share_key: Some("emulator".into()), per_device: true, kind: SaveEntryKind::File,
            ..entry("config", "{PREFIX_PATH}/Config.json") },
        SaveEntry { binding: SaveBinding::Global, ..entry("nokey", "{PREFIX_PATH}/x") },
    ], &p, Some("EXEC-ID"));
    assert_eq!(resolved[0].slot.as_ref().unwrap().key(), "GAME||saves|");
    assert_eq!(resolved[1].slot.as_ref().unwrap().key(), "GROUP|exec-id|group|", "executor ID as key");
    assert_eq!(resolved[2].slot.as_ref().unwrap().key(), "GROUP|emulator|keyed|");
    assert_eq!(resolved[3].slot.as_ref().unwrap().key(), "GLOBAL|emulator|config|device-1");
    assert_eq!(resolved[3].share_key.as_deref(), Some("emulator"));
    assert_eq!(resolved[4].error, Some(SaveEntryError::MissingShareKey));

    // Without executor only GAME entries can be synchronised
    let without = resolve(vec![
        entry("saves", "{GAME_DIR}/a"),
        SaveEntry { binding: SaveBinding::Group, ..entry("group", "{GAME_DIR}/b") },
    ], &p, None);
    assert_eq!(without[0].error, None);
    assert_eq!(without[1].error, Some(SaveEntryError::NeedsExecutor));
}

/// Save variables without plan
#[test]
fn save_variables_without_plan() {
    let mut c = ctx("/data");
    c.prefix_path = None;
    let vars = save_variables(None, &c);
    let resolved = resolve_entries(
        &[EffectiveEntry { entry: entry("a", "{PREFIX_PATH}/x"), source: EntrySource::Game }],
        &vars,
        &allowed_roots(&c),
        None,
        "d",
    );
    assert_eq!(resolved[0].error, Some(SaveEntryError::PrefixDisabled { placeholder: "{PREFIX_PATH}".into() }));
}

/// Plan JSON defaults
#[test]
fn plan_json_defaults() {
    let p: ExecutionPlan = serde_json::from_str(r#"{"steps":[]}"#).unwrap();
    assert!(p.path_variables.is_empty());
    assert!(p.save_entries.is_empty());
    assert_eq!(p.save_entries_mode, SaveEntriesMode::Merge);
    let e: SaveEntry = serde_json::from_str(r#"{"name":"saves","path":"{GAME_DIR}/s"}"#).unwrap();
    assert_eq!((e.kind, e.binding, e.per_device), (SaveEntryKind::Directory, SaveBinding::Game, false));
    let full: SaveEntry = serde_json::from_str(
        r#"{"name":"c","path":"{PREFIX_PATH}/C.json","kind":"FILE","binding":"GLOBAL","shareKey":"emulator","perDevice":true}"#,
    )
    .unwrap();
    assert_eq!((full.kind, full.binding, full.per_device), (SaveEntryKind::File, SaveBinding::Global, true));
}

/// Manual: every plan file in `FREAM_TEST_PLAN_DIR` parses, its path variables resolve, its save entries (merged
/// with a game entry using `{DOCUMENTS}`) resolve inside the roots, and no step keeps an unresolved path variable
/// `FREAM_TEST_PLAN_DIR=../../.data cargo test templates_save_entries -- --ignored --nocapture`
#[test]
#[ignore]
fn templates_save_entries() {
    let dir = std::env::var("FREAM_TEST_PLAN_DIR").expect("FREAM_TEST_PLAN_DIR");
    let mut checked = 0;
    for file in std::fs::read_dir(&dir).unwrap() {
        let path = file.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let p: ExecutionPlan = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let c = ExecutionContext {
            game_dir: Some("/data/Fream/games/g1".into()),
            exe_dir: Some("/data/Fream/games/g1".into()),
            prefix_path: p.uses_prefix.then(|| "/data/Fream/prefixes/g1_exec".into()),
            user_id: Some("user".into()),
            ..Default::default()
        };
        let vars = save_variables(Some(&p), &c);
        for name in p.path_variables.keys() {
            assert!(vars.contains_key(name), "{}: path variable {} unresolved", path.display(), name);
        }
        let game = [entry("game-saves", "{GAME_DIR}/saves")];
        let effective = effective_entries(&game, Some(&p));
        let roots = allowed_roots(&c);
        let resolved = resolve_entries(&effective, &vars, &roots, Some("exec-id"), "device-1");
        println!("== {} ({:?})", path.display(), p.save_entries_mode);
        for r in &resolved {
            println!("   {} [{:?} {:?}] {:?} -> {:?}", r.name, r.binding, r.kind, r.slot.as_ref().map(|s| s.key()), r.path);
            assert_eq!(r.error, None, "{}: entry {}", path.display(), r.name);
        }
        for step in &p.steps {
            for name in p.path_variables.keys() {
                let placeholder = format!("{{{}}}", name);
                let resolved = ExecutionRunner::replace_placeholders(&step.command_or_path, &vars);
                assert!(!resolved.contains(&placeholder), "{}: {} stays in {}", path.display(), placeholder, step.command_or_path);
            }
        }
        checked += 1;
    }
    assert!(checked > 0);
}
