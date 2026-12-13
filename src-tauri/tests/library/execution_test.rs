//! Unit tests for `src/library/execution.rs`, included there as child module `tests`, so private items are reachable

use super::*;

/// Helper Method: Context with runtime folders
///
/// # Arguments
/// * `n` - number of runtimes
///
/// # Returns
/// ExecutionContext
fn ctx_with_runtimes(n: usize) -> ExecutionContext {
    ExecutionContext {
        runtime_paths: (0..n).map(|i| PathBuf::from(format!("/rt/r{}", i))).collect(),
        prefix_path: Some(PathBuf::from("/pfx")),
        ..Default::default()
    }
}

/// Helper Method: Step with a command
///
/// # Arguments
/// * `phase` - phase
/// * `step_type` - type
/// * `cmd` - command
///
/// # Returns
/// ExecutionStep
fn step(phase: StepPhase, step_type: StepType, cmd: &str) -> ExecutionStep {
    ExecutionStep {
        phase,
        step_type,
        command_or_path: cmd.to_string(),
        working_directory: None,
        content: None,
        run_on: RunOn::Always,
        background: false,
    }
}

/// Runtime path without index is not an alias
#[test]
fn runtime_path_without_index_is_not_an_alias() {
    let vars = ctx_with_runtimes(2).to_variable_map();
    assert!(!vars.contains_key("RUNTIME_PATH"));
    assert_eq!(ExecutionRunner::replace_placeholders("{RUNTIME_PATH_1}/proton", &vars), "/rt/r1/proton");
    match ExecutionRunner::check_unresolved("{RUNTIME_PATH}/proton", &vars, false) {
        Some(PlanErrorDetail::UnknownPlaceholder { placeholder, suggestions }) => {
            assert_eq!(placeholder, "{RUNTIME_PATH}");
            assert_eq!(suggestions, vec!["{RUNTIME_PATH_0}", "{RUNTIME_PATH_1}"]);
        }
        other => panic!("unexpected {:?}", other),
    }
}

/// Reports index out of range and ignores shell vars
#[test]
fn reports_index_out_of_range_and_ignores_shell_vars() {
    let vars = ctx_with_runtimes(1).to_variable_map();
    match ExecutionRunner::check_unresolved("{RUNTIME_PATH_3}/x", &vars, false) {
        Some(PlanErrorDetail::RuntimeIndexOutOfRange { index: 3, count: 1, .. }) => {}
        other => panic!("unexpected {:?}", other),
    }
    assert!(ExecutionRunner::check_unresolved("echo ${HOME} {lower} {}", &vars, false).is_none());
    // Text file content: only runtime placeholders are checked
    assert!(ExecutionRunner::check_unresolved("[S]\nX={SOMETHING}", &vars, true).is_none());
    assert!(ExecutionRunner::check_unresolved("X={RUNTIME_PATH}", &vars, true).is_some());
}

/// Launch fails with step number for unknown placeholder
#[tokio::test]
async fn launch_fails_with_step_number_for_unknown_placeholder() {
    let plan = ExecutionPlan {
        environment_variables: HashMap::new(),
        steps: vec![
            step(StepPhase::OnGameStart, StepType::CreateDirectory, "/tmp"),
            step(StepPhase::OnGameStart, StepType::ExecuteCommand, "\"{RUNTIME_PATH}/proton\" run x"),
        ],
        uses_prefix: true,
        ..Default::default()
    };
    let err = ExecutionRunner::run_pre_launch_and_extract_launch_step(&plan, &ctx_with_runtimes(1))
        .await
        .err()
        .expect("must fail");
    assert_eq!(err.step, Some(2));
    assert_eq!(err.field, PlanField::Command);
    assert!(matches!(err.detail, PlanErrorDetail::UnknownPlaceholder { .. }));
}

/// Launch fails for unresolved environment variable
#[tokio::test]
async fn launch_fails_for_unresolved_environment_variable() {
    let mut env = HashMap::new();
    env.insert("STEAM_COMPAT_CLIENT_INSTALL_PATH".to_string(), "{RUNTIME_PATH}".to_string());
    let plan = ExecutionPlan { environment_variables: env, steps: vec![], uses_prefix: true, ..Default::default() };
    let err = ExecutionRunner::run_pre_launch_and_extract_launch_step(&plan, &ctx_with_runtimes(1))
        .await
        .err()
        .expect("must fail");
    assert_eq!(err.field, PlanField::EnvVar);
    assert_eq!(err.env_var.as_deref(), Some("STEAM_COMPAT_CLIENT_INSTALL_PATH"));
    let json = serde_json::to_value(&err).unwrap();
    assert_eq!(json["detail"]["code"], "unknownPlaceholder");
    assert_eq!(json["phase"], "ON_GAME_START");
}

/// Missing program inside runtime is incomplete runtime
#[test]
fn missing_program_inside_runtime_is_incomplete_runtime() {
    let rts = vec![PathBuf::from("/rt/GE-Proton9")];
    match ExecutionRunner::missing_program_detail(Path::new("/rt/GE-Proton9/proton"), &rts) {
        PlanErrorDetail::RuntimeIncomplete { runtime_id, .. } => assert_eq!(runtime_id, "GE-Proton9"),
        other => panic!("unexpected {:?}", other),
    }
}

/// Lobby change writes broadcast and peers
#[tokio::test]
async fn lobby_change_writes_broadcast_and_peers() {
    let dir = std::env::temp_dir().join(format!("fream-lobby-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("custom_broadcast.txt");
    let ctx = ExecutionContext {
        game_dir: Some(dir.clone()),
        virtual_ip: Some("10.8.0.2".into()),
        virtual_broadcast: Some("10.8.255.255".into()),
        lobby_peers: vec![LobbyPeerContext {
            uuid: "u".into(),
            numid: "1".into(),
            name: "peer".into(),
            ip: "10.8.0.3".into(),
        }],
        ..Default::default()
    };
    let mut write = step(StepPhase::OnMultiplayerLobbyChange, StepType::CreateTextFile, "{GAME_DIR}/custom_broadcast.txt");
    write.content = Some("{VIRTUAL_BROADCAST}\n{LOBBY_LIST_IP_\"\\n\"}".into());
    let plan = ExecutionPlan { environment_variables: HashMap::new(), steps: vec![write], uses_prefix: true, ..Default::default() };

    ExecutionRunner::run_phase(StepPhase::OnMultiplayerLobbyChange, &plan, &ctx).await.expect("phase runs");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    assert!(text.starts_with("10.8.255.255\n"), "broadcast of the lobby subnet, got {:?}", text);
    assert!(text.contains("10.8.0.3"), "peer address, got {:?}", text);
}

/// Broadcast placeholder only with a lobby
#[test]
fn broadcast_placeholder_only_with_a_lobby() {
    assert!(!ctx_with_runtimes(0).to_variable_map().contains_key("VIRTUAL_BROADCAST"));
}

/// The frontend computes the same id, `freamNumericId` in src/lib/api/multiplayer.ts to map a game's invite to a
/// Fream user: both must give this value
#[test]
fn numid_matches_the_frontend() {
    assert_eq!(fream_uuid_to_numid("c4f1e8e9-18a2-4972-84e5-0f816bdf1c6f"), 76561202082587229);
    assert_eq!(fream_uuid_to_numid(" ABC-Def "), 76561200635032569);
}

/// Plan without prefix has no prefix path
#[tokio::test]
async fn plan_without_prefix_has_no_prefix_path() {
    let ctx = ExecutionContext { prefix_path: Some(PathBuf::from("/pfx")), ..ctx_with_runtimes(1) };
    let plan = ExecutionPlan {
        environment_variables: HashMap::new(),
        steps: vec![step(StepPhase::OnGameStart, StepType::ExecuteCommand, "\"{RUNTIME_PATH_0}/emu\" --data {PREFIX_PATH}")],
        uses_prefix: false,
        ..Default::default()
    };
    // Even if a caller still passes a prefix: the plan cannot use one
    assert!(!ExecutionRunner::plan_variables(&plan, &ctx).contains_key("PREFIX_PATH"));
    let err = ExecutionRunner::run_pre_launch_and_extract_launch_step(&plan, &ctx).await.err().expect("must fail");
    assert!(matches!(err.detail, PlanErrorDetail::PrefixDisabled { ref placeholder } if placeholder == "{PREFIX_PATH}"));
    assert_eq!(serde_json::to_value(&err).unwrap()["detail"]["code"], "prefixDisabled");
    assert_eq!(plan.prefix_path(PathBuf::from("/pfx")), None);
}

/// Plans keep a prefix unless switched off
#[test]
fn plans_keep_a_prefix_unless_switched_off() {
    let unset: ExecutionPlan = serde_json::from_str(r#"{"environmentVariables":{},"steps":[]}"#).unwrap();
    assert!(unset.uses_prefix);
    assert_eq!(unset.prefix_path(PathBuf::from("/pfx")), Some(PathBuf::from("/pfx")));
    let off: ExecutionPlan = serde_json::from_str(r#"{"environmentVariables":{},"steps":[],"usesPrefix":false}"#).unwrap();
    assert!(!off.uses_prefix);
}

/// Fream bridge placeholder only at launch
#[test]
fn fream_bridge_placeholder_only_at_launch() {
    assert!(!ctx_with_runtimes(0).to_variable_map().contains_key("FREAM_BRIDGE"));
    let ctx = ExecutionContext { fream_bridge: Some("127.0.0.1:4000/g1".into()), ..ctx_with_runtimes(0) };
    let mut env = HashMap::new();
    env.insert("FREAM_BRIDGE".to_string(), "{FREAM_BRIDGE}".to_string());
    let vars = ctx.to_variable_map();
    assert_eq!(ExecutionRunner::resolve_environment_variables(&env, &vars)["FREAM_BRIDGE"], "127.0.0.1:4000/g1");
}

/// Helper Method: Plan with steps
///
/// # Arguments
/// * `steps` - steps
///
/// # Returns
/// ExecutionPlan
fn plan_of(steps: Vec<ExecutionStep>) -> ExecutionPlan {
    ExecutionPlan { environment_variables: HashMap::new(), steps, uses_prefix: true, ..Default::default() }
}

/// Helper Method: Step for a lobby role
///
/// # Arguments
/// * `run_on` - role
/// * `s` - step
///
/// # Returns
/// ExecutionStep
fn on(run_on: RunOn, mut s: ExecutionStep) -> ExecutionStep {
    s.run_on = run_on;
    s
}

/// Run on follows the lobby role
#[test]
fn run_on_follows_the_lobby_role() {
    use LobbyRole::*;
    let table = [
        (RunOn::Always, [true, true, true]),
        (RunOn::InLobby, [false, true, true]),
        (RunOn::NoLobby, [true, false, false]),
        (RunOn::LobbyHost, [false, true, false]),
        (RunOn::LobbyGuest, [false, false, true]),
    ];
    for (run_on, expected) in table {
        assert_eq!([run_on.applies(None), run_on.applies(Host), run_on.applies(Guest)], expected, "{:?}", run_on);
    }
    let unset: ExecutionStep =
        serde_json::from_str(r#"{"phase":"ON_GAME_START","type":"EXECUTE_COMMAND","commandOrPath":"x"}"#).unwrap();
    assert_eq!((unset.run_on, unset.background), (RunOn::Always, false));
    let set: ExecutionStep = serde_json::from_str(
        r#"{"phase":"ON_GAME_START","type":"EXECUTE_COMMAND","commandOrPath":"x","runOn":"LOBBY_GUEST","background":true}"#,
    )
    .unwrap();
    assert_eq!((set.run_on, set.background), (RunOn::LobbyGuest, true));
}

/// Launch step depends on the lobby and skips background steps
#[tokio::test]
async fn launch_step_depends_on_the_lobby_and_skips_background_steps() {
    let solo = step(StepPhase::OnGameStart, StepType::ExecuteCommand, "/emu solo");
    let join = step(StepPhase::OnGameStart, StepType::ExecuteCommand, "/emu -m \"{USERNAME_4_20_\"^a-zA-Z0-9._-\"}@{LOBBY_HOST_IP}\"");
    let plan = plan_of(vec![on(RunOn::NoLobby, solo), on(RunOn::InLobby, join)]);

    let alone = ExecutionContext { username: Some("Jörg".into()), ..ctx_with_runtimes(0) };
    let cmd = ExecutionRunner::run_pre_launch_and_extract_launch_step(&plan, &alone).await.unwrap();
    assert_eq!((cmd.command_str.as_str(), cmd.step), ("/emu solo", 1));

    let guest = ExecutionContext {
        lobby_role: LobbyRole::Guest,
        lobby_host_ip: Some("10.0.0.1".into()),
        ..alone.clone()
    };
    let cmd = ExecutionRunner::run_pre_launch_and_extract_launch_step(&plan, &guest).await.unwrap();
    assert_eq!((cmd.command_str.as_str(), cmd.step), ("/emu -m \"J_rg@10.0.0.1\"", 2));

    // A background step is never the launch step
    let mut bg = step(StepPhase::OnGameStart, StepType::ExecuteCommand, "/bin/true");
    bg.background = true;
    let plan = plan_of(vec![step(StepPhase::OnGameStart, StepType::ExecuteCommand, "/game"), bg]);
    let cmd = ExecutionRunner::run_pre_launch_and_extract_launch_step(&plan, &alone).await.unwrap();
    assert_eq!(cmd.command_str, "/game");
    assert_eq!(cmd.background.pids.len(), 1);
    cmd.background.stop();
}

/// Without a start step the plan fails, no built-in start command
#[tokio::test]
async fn a_plan_without_a_start_step_fails() {
    let mut bg = step(StepPhase::OnGameStart, StepType::ExecuteCommand, "/bin/true");
    bg.background = true;
    let only_lobby = on(RunOn::InLobby, step(StepPhase::OnGameStart, StepType::ExecuteCommand, "/emu"));
    let plan = plan_of(vec![bg, only_lobby]);
    let err = ExecutionRunner::run_pre_launch_and_extract_launch_step(&plan, &ctx_with_runtimes(0)).await.err().expect("must fail");
    assert!(matches!(err.detail, PlanErrorDetail::NoGameStep));
    assert_eq!((&err.phase, err.step), (&StepPhase::OnGameStart, None));
    assert_eq!(serde_json::to_value(&err).unwrap()["detail"]["code"], "noGameStep");
}

/// Helper Method: Process exists
///
/// # Arguments
/// * `pid` - process id
///
/// # Returns
/// true if alive
fn alive(pid: u32) -> bool {
    // A zombie, ended, not reaped yet counts as gone
    std::fs::read_to_string(format!("/proc/{}/stat", pid))
        .map(|s| !s.rsplit_once(')').map(|(_, r)| r.trim_start().starts_with('Z')).unwrap_or(true))
        .unwrap_or(false)
}

/// Background programs run next to the game until stopped
#[tokio::test]
async fn background_programs_run_next_to_the_game_until_stopped() {
    let mut server = step(StepPhase::OnGameStart, StepType::ExecuteCommand, "/bin/sleep 30");
    server.background = true;
    server.run_on = RunOn::LobbyHost;
    let plan = plan_of(vec![server, step(StepPhase::OnGameStart, StepType::ExecuteCommand, "/game")]);

    // Not the host: the room server does not start
    let guest = ExecutionContext { lobby_role: LobbyRole::Guest, ..ctx_with_runtimes(0) };
    assert!(ExecutionRunner::run_pre_launch_and_extract_launch_step(&plan, &guest).await.unwrap().background.pids.is_empty());

    let host = ExecutionContext { lobby_role: LobbyRole::Host, ..ctx_with_runtimes(0) };
    let cmd = ExecutionRunner::run_pre_launch_and_extract_launch_step(&plan, &host).await.unwrap();
    let pid = cmd.background.pids[0];
    assert!(alive(pid), "started without waiting");
    cmd.background.stop();
    for _ in 0..50 {
        if !alive(pid) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("background program {} still running after stop", pid);
}

/// Lobby placeholders only in a lobby
#[test]
fn lobby_placeholders_only_in_a_lobby() {
    let vars = ctx_with_runtimes(0).to_variable_map();
    assert!(!vars.contains_key("LOBBY_NAME") && !vars.contains_key("LOBBY_HOST_IP"));
    let ctx = ExecutionContext {
        lobby_role: LobbyRole::Host,
        lobby_name: Some("Freitag Abend!".into()),
        lobby_host_ip: Some("10.0.0.1".into()),
        ..ctx_with_runtimes(0)
    };
    let vars = ctx.to_variable_map();
    assert_eq!(
        ExecutionRunner::replace_placeholders("{LOBBY_NAME_4_20_\"^a-zA-Z0-9\"} {LOBBY_NAME} {LOBBY_HOST_IP}", &vars),
        "Freitag_Abend_ Freitag Abend! 10.0.0.1"
    );
}

/// Manual: resolves a plan file's launch for no lobby / host / guest and prints the commands, no program runs:
/// background steps are not started. `FREAM_TEST_PLAN=<file> cargo test example_plan_resolves -- --ignored --nocapture`
#[tokio::test]
#[ignore]
async fn example_plan_resolves() {
    let path = std::env::var("FREAM_TEST_PLAN").expect("FREAM_TEST_PLAN");
    let mut plan: ExecutionPlan = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    // Only resolve here: background steps would start the real program
    for s in plan.steps.iter_mut() {
        if s.background {
            println!("background step ({:?}): {}", s.run_on, s.command_or_path);
            s.background = false;
            s.run_on = RunOn::NoLobby;
            s.phase = StepPhase::OnGameUninstall;
        }
    }
    let base = ExecutionContext {
        runtime_paths: (0..4).map(|i| PathBuf::from(format!("/rt/r{}", i))).collect(),
        prefix_path: Some(PathBuf::from("/pfx/My Game")),
        game_exe: Some(PathBuf::from("/games/racer/Racing Game.rom")),
        username: Some("Jörg der Große".into()),
        ..Default::default()
    };
    let roles = [
        ("no lobby", ExecutionContext { ..base.clone() }),
        ("host", ExecutionContext { lobby_role: LobbyRole::Host, lobby_name: Some("Freitag!".into()), lobby_host_ip: Some("10.0.0.1".into()), virtual_ip: Some("10.0.0.7".into()), ..base.clone() }),
        ("guest", ExecutionContext { lobby_role: LobbyRole::Guest, lobby_name: Some("Freitag!".into()), lobby_host_ip: Some("10.0.0.1".into()), virtual_ip: Some("10.0.0.7".into()), ..base.clone() }),
    ];
    for (name, ctx) in roles {
        // The pre-launch steps would copy files: resolve only the launch step here
        let mut launch_only = plan.clone();
        launch_only.steps.retain(|s| s.phase != StepPhase::OnGameStart || s.step_type == StepType::ExecuteCommand && !s.command_or_path.starts_with("/bin/cp"));
        let cmd = ExecutionRunner::run_pre_launch_and_extract_launch_step(&launch_only, &ctx).await.unwrap();
        println!("{}: step {:?}: {}", name, cmd.step, cmd.command_str);
        println!("   args: {:?}", ExecutionRunner::split_args(&cmd.command_str));
    }
    let vars = roles_host_vars();
    /// Helper Method: Placeholder values of a lobby host
    ///
    /// # Returns
    /// Map name to value
    fn roles_host_vars() -> HashMap<String, String> {
        ExecutionContext { lobby_role: LobbyRole::Host, lobby_name: Some("Freitag!".into()), ..Default::default() }.to_variable_map()
    }
    println!("room name: {}", ExecutionRunner::replace_placeholders("{LOBBY_NAME_4_20_\"^a-zA-Z0-9 ._-\"}", &vars));
}

/// Manual: runs a plan's ON_GAME_START steps except background steps and the launch in a temp prefix with fake
/// runtimes, a `prod.keys` in each, first without lobby, then as lobby guest in the same prefix, second start, and
/// prints the files listed in `FREAM_TEST_SHOW`, comma separated, relative to the prefix
/// `FREAM_TEST_GAME` = game file, default `/games/racer.rom`, `FREAM_TEST_KEEP=1` keeps the temp folder
/// `FREAM_TEST_PLAN=<file> FREAM_TEST_SHOW=user/config/qt-config.ini cargo test example_plan_lobby_steps -- --ignored --nocapture`
#[tokio::test]
#[ignore]
async fn example_plan_lobby_steps() {
    let path = std::env::var("FREAM_TEST_PLAN").expect("FREAM_TEST_PLAN");
    let mut plan: ExecutionPlan = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    plan.steps.retain(|s| s.phase == StepPhase::OnGameStart && !s.background);
    let root = std::env::temp_dir().join(format!("fream-plan-test-{}", std::process::id()));
    let rts: Vec<PathBuf> = (0..4).map(|i| root.join(format!("rt{}", i))).collect();
    for r in &rts {
        std::fs::create_dir_all(r).unwrap();
        std::fs::write(r.join("prod.keys"), "fake").unwrap();
    }
    let prefix = root.join("prefix with space");
    let game = std::env::var("FREAM_TEST_GAME").unwrap_or_else(|_| "/games/racer.rom".into());
    let base = ExecutionContext {
        runtime_paths: rts,
        prefix_path: Some(prefix.clone()),
        game_exe: Some(PathBuf::from(game)),
        username: Some("Jörg der Große".into()),
        ..Default::default()
    };
    let roles = [
        ("no lobby", base.clone()),
        ("guest", ExecutionContext {
            lobby_role: LobbyRole::Guest,
            lobby_name: Some("Test".into()),
            lobby_host_ip: Some("10.0.0.2".into()),
            virtual_ip: Some("10.0.0.7".into()),
            ..base.clone()
        }),
    ];
    let show = std::env::var("FREAM_TEST_SHOW").unwrap_or_default();
    for (name, ctx) in roles {
        let cmd = ExecutionRunner::run_pre_launch_and_extract_launch_step(&plan, &ctx).await.unwrap();
        println!("== {}: launch: {}", name, cmd.command_str);
        for file in show.split(',').filter(|f| !f.is_empty()) {
            match std::fs::read_to_string(prefix.join(file)) {
                Ok(text) => println!("-- {}:\n{}", file, text),
                Err(e) => println!("-- {}: {}", file, e),
            }
        }
    }
    if std::env::var("FREAM_TEST_KEEP").is_ok() {
        println!("kept: {}", root.display());
    } else {
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Path variables work in steps
#[tokio::test]
async fn path_variables_work_in_steps() {
    let dir = std::env::temp_dir().join(format!("fream-pathvar-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plan = ExecutionPlan {
        steps: vec![step(StepPhase::OnGameStart, StepType::CreateDirectory, "{APPDATA}/GSE Saves/settings")],
        uses_prefix: true,
        path_variables: HashMap::from([
            ("USER_HOME".to_string(), "{PREFIX_PATH}/pfx/drive_c/users/steamuser".to_string()),
            ("APPDATA".to_string(), "{USER_HOME}/AppData/Roaming".to_string()),
            // Built-in names are never redefined
            ("PREFIX_PATH".to_string(), "/somewhere/else".to_string()),
        ]),
        ..Default::default()
    };
    let ctx = ExecutionContext { prefix_path: Some(dir.clone()), ..ctx_with_runtimes(1) };
    let vars = ExecutionRunner::plan_variables(&plan, &ctx);
    assert_eq!(vars["PREFIX_PATH"], dir.to_string_lossy());
    assert_eq!(vars["APPDATA"], format!("{}/pfx/drive_c/users/steamuser/AppData/Roaming", dir.display()));
    ExecutionRunner::run_phase(StepPhase::OnGameStart, &plan, &ctx).await.unwrap();
    assert!(dir.join("pfx/drive_c/users/steamuser/AppData/Roaming/GSE Saves/settings").is_dir());
    let _ = std::fs::remove_dir_all(&dir);

    // A variable that cannot be resolved is not defined: its use is an unknown placeholder, never a literal path
    let broken = ExecutionPlan {
        steps: vec![step(StepPhase::OnGameStart, StepType::CreateDirectory, "{APPDATA}/x")],
        uses_prefix: true,
        path_variables: HashMap::from([("APPDATA".to_string(), "{NOPE}/x".to_string())]),
        ..Default::default()
    };
    let err = ExecutionRunner::run_phase(StepPhase::OnGameStart, &broken, &ctx).await.err().expect("must fail");
    assert!(matches!(err.detail, PlanErrorDetail::UnknownPlaceholder { ref placeholder, .. } if placeholder == "{APPDATA}"));
}

/// Helper Method: tar.gz with files of given sizes
///
/// # Arguments
/// * `files` - name and size
///
/// # Returns
/// Archive bytes
fn tar_gz_with(files: &[(&str, usize)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, size) in files {
        // Not compressible, so a cut-off file ends inside the data of an entry
        let data: Vec<u8> = (0..*size).map(|i| (i * 7919 % 251) as u8 ^ (i / 251) as u8).collect();
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder.append_data(&mut header, name, data.as_slice()).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

/// An intact archive is not damaged and unpacks
#[test]
fn an_intact_archive_is_not_damaged_and_unpacks() {
    let dir = std::env::temp_dir().join(format!("fream-archive-ok-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let archive = dir.join("runtime.tar.gz");
    std::fs::write(&archive, tar_gz_with(&[("publish/emulator", 400_000), ("publish/LICENSE.txt", 100)])).unwrap();

    assert_eq!(archive_damage(&archive), None);
    fs_extra_unpack(&archive, &dir.join("out")).unwrap();
    assert_eq!(std::fs::metadata(dir.join("out/publish/emulator")).unwrap().len(), 400_000);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A plain tar unpacks with its file modes
#[test]
fn a_plain_tar_unpacks_with_its_file_modes() {
    let dir = std::env::temp_dir().join(format!("fream-archive-tar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(5);
    header.set_mode(0o755);
    header.set_cksum();
    builder.append_data(&mut header, "umu/umu-run", &b"#!/x\n"[..]).unwrap();
    let archive = dir.join("tool-zipapp.tar");
    std::fs::write(&archive, builder.into_inner().unwrap()).unwrap();

    assert_eq!(archive_damage(&archive), None);
    fs_extra_unpack(&archive, &dir.join("out")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(dir.join("out/umu/umu-run")).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "stays executable");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The content decides the kind, not the name: a zip copied to `firmware.tar.gz` and a tar.gz without extension unpack
#[test]
fn the_archive_kind_comes_from_the_content_not_the_name() {
    let dir = std::env::temp_dir().join(format!("fream-archive-kind-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let zip_named_tar = dir.join("firmware.tar.gz");
    std::fs::write(&zip_named_tar, zip_with(&[("nca/a.nca/00", b"nca", 0o644)], &[])).unwrap();
    let tar_without_extension = dir.join("firmware");
    std::fs::write(&tar_without_extension, tar_gz_with(&[("b.nca/00", 10)])).unwrap();

    assert_eq!(archive_damage(&zip_named_tar), None);
    fs_extra_unpack(&zip_named_tar, &dir.join("out")).unwrap();
    fs_extra_unpack(&tar_without_extension, &dir.join("out")).unwrap();
    assert_eq!(std::fs::read(dir.join("out/nca/a.nca/00")).unwrap(), b"nca");
    assert_eq!(std::fs::metadata(dir.join("out/b.nca/00")).unwrap().len(), 10);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file that is no archive is refused with its path, a missing one with the system error
#[test]
fn a_file_that_is_no_archive_is_refused() {
    let dir = std::env::temp_dir().join(format!("fream-archive-none-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let keys = dir.join("prod.tar.gz");
    std::fs::write(&keys, b"header_key = 00\n").unwrap();

    let error = fs_extra_unpack(&keys, &dir.join("out")).unwrap_err();
    assert!(error.contains("no tar, tar.gz, tar.xz or zip archive"), "{}", error);
    assert!(!dir.join("out").exists(), "nothing created");
    let missing = fs_extra_unpack(&dir.join("missing.tar.gz"), &dir.join("out")).unwrap_err();
    assert!(!missing.contains("no tar"), "{}", missing);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A cut off archive is damaged and the unpack error names the cause
#[test]
fn a_cut_off_archive_is_damaged_and_the_unpack_error_names_the_cause() {
    let dir = std::env::temp_dir().join(format!("fream-archive-cut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let archive = dir.join("runtime.tar.gz");
    let data = tar_gz_with(&[("publish/emulator", 400_000)]);
    std::fs::write(&archive, &data[..data.len() / 2]).unwrap();

    let damage = archive_damage(&archive).expect("damaged");
    assert!(damage.contains("incomplete deflate stream"), "{}", damage);

    let error = fs_extra_unpack(&archive, &dir.join("out")).unwrap_err();
    assert!(error.contains("publish/emulator"), "names the file: {}", error);
    assert!(error.contains("incomplete deflate stream"), "names the cause: {}", error);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Error chain appends every cause once
#[test]
fn error_chain_appends_every_cause_once() {
    let inner = std::io::Error::new(std::io::ErrorKind::StorageFull, "No space left on device (os error 28)");
    /// Error wrapping an io error
    #[derive(Debug)]
    struct Outer(std::io::Error);
    impl std::fmt::Display for Outer {
        /// Text of the error
        ///
        /// # Arguments
        /// * `f` - formatter
        ///
        /// # Returns
        /// fmt::Result
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "failed to unpack `publish/emulator`")
        }
    }
    impl std::error::Error for Outer {
        /// Wrapped io error
        ///
        /// # Returns
        /// Source error
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }
    let wrapped = std::io::Error::other(Outer(inner));
    assert_eq!(
        error_chain(&wrapped),
        "failed to unpack `publish/emulator`: No space left on device (os error 28)"
    );
}

/// Helper Method: Zip with files, links and modes for the unpack tests
///
/// # Arguments
/// * `files` - name, content and unix mode
/// * `links` - name and link target
///
/// # Returns
/// Archive bytes
fn zip_with(files: &[(&str, &[u8], u32)], links: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data, mode) in files {
        let options = zip::write::SimpleFileOptions::default().unix_permissions(*mode);
        writer.start_file(*name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    for (name, target) in links {
        writer.add_symlink(*name, *target, zip::write::SimpleFileOptions::default()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// Helper Method: Writes a zip into a fresh test folder and unpacks it to out/
///
/// # Arguments
/// * `tag` - test name for the folder
/// * `bytes` - archive
///
/// # Returns
/// (folder, unpack result)
fn unpack_test_zip(tag: &str, bytes: Vec<u8>) -> (PathBuf, Result<(), String>) {
    let dir = std::env::temp_dir().join(format!("fream-zip-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let archive = dir.join("runtime.zip");
    std::fs::write(&archive, bytes).unwrap();
    let result = fs_extra_unpack(&archive, &dir.join("out"));
    (dir, result)
}

/// A zip unpacks with executable files and links inside the folder, SUID and SGID are dropped
#[test]
fn a_zip_unpacks_files_and_inner_links_without_suid() {
    let bytes = zip_with(
        &[("bin/tool", b"#!/x\n", 0o4755), ("lib/libx.so.1", b"lib", 0o2644)],
        &[("lib/libx.so", "libx.so.1"), ("bin/lib", "../lib")],
    );
    let (dir, result) = unpack_test_zip("ok", bytes);
    result.unwrap();

    use std::os::unix::fs::PermissionsExt;
    let out = dir.join("out");
    assert_eq!(std::fs::metadata(out.join("bin/tool")).unwrap().permissions().mode() & 0o7777, 0o755);
    assert_eq!(std::fs::metadata(out.join("lib/libx.so.1")).unwrap().permissions().mode() & 0o7777, 0o644);
    assert_eq!(std::fs::read_link(out.join("lib/libx.so")).unwrap(), PathBuf::from("libx.so.1"));
    assert_eq!(std::fs::read(out.join("bin/lib/libx.so")).unwrap(), b"lib");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A name leaving the folder stops the unpacking, nothing is written next to it
#[test]
fn a_zip_with_a_path_out_of_the_folder_is_refused() {
    let (dir, result) = unpack_test_zip("escape", zip_with(&[("../escape.txt", b"x", 0o644)], &[]));

    let error = result.unwrap_err();
    assert!(error.contains("Unsafe path"), "{}", error);
    assert!(!dir.join("escape.txt").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Links to a place outside the folder are refused, absolute or climbing up
#[test]
fn a_zip_with_a_link_out_of_the_folder_is_refused() {
    for (tag, target) in [("abs", "/etc"), ("up", "../../etc")] {
        let (dir, result) = unpack_test_zip(tag, zip_with(&[], &[("lib/evil", target)]));

        let error = result.unwrap_err();
        assert!(error.contains("points outside"), "{}", error);
        assert!(std::fs::symlink_metadata(dir.join("out/lib/evil")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

