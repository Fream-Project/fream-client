use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::fs;

/// When a step runs
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StepPhase {
    OnRuntimeInstall,
    OnGameInstall,
    OnGameStart,
    OnMultiplayerLobbyChange,
    OnGameClose,
    OnGameUninstall,
    OnRuntimeUninstall,
}

/// What a step does
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StepType {
    CreateDirectory,
    DeleteDirectory,
    ExecuteCommand,
    InstallRedistributable,
    UnpackArchive,
    CreateTextFile,
}

/// When a step runs, depending on the Fream lobby, connected virtual LAN at that moment
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RunOn {
    #[default]
    Always,
    /// Connected to a lobby, host or guest
    InLobby,
    /// Not connected to any lobby
    NoLobby,
    /// Connected, and this user created the lobby
    LobbyHost,
    /// Connected to someone else's lobby
    LobbyGuest,
}

/// This user's place in the connected Fream lobby
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LobbyRole {
    #[default]
    None,
    Host,
    Guest,
}

impl RunOn {
    /// Step runs for a lobby role
    ///
    /// # Arguments
    /// * `role` - own role
    ///
    /// # Returns
    /// true if it runs
    pub fn applies(self, role: LobbyRole) -> bool {
        match self {
            RunOn::Always => true,
            RunOn::InLobby => role != LobbyRole::None,
            RunOn::NoLobby => role == LobbyRole::None,
            RunOn::LobbyHost => role == LobbyRole::Host,
            RunOn::LobbyGuest => role == LobbyRole::Guest,
        }
    }
}

/// One step of an execution plan
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionStep {
    pub phase: StepPhase,
    #[serde(rename = "type")]
    pub step_type: StepType,
    pub command_or_path: String,
    #[serde(default)]
    pub working_directory: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub run_on: RunOn,
    /// `EXECUTE_COMMAND` in `ON_GAME_START`: started next to the game without waiting for it, e.g. a room server,
    /// Fream ends it when the game ends, never the launch step, in other phases it runs normally
    #[serde(default)]
    pub background: bool,
}

/// Plan of an executor, env vars, steps, save entries
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionPlan {
    #[serde(default)]
    pub environment_variables: HashMap<String, String>,

    #[serde(default)]
    pub steps: Vec<ExecutionStep>,

    /// The client keeps a prefix folder per game, `{PREFIX_PATH}`, e.g. a Wine prefix. Without one no folder
    /// is created and `{PREFIX_PATH}` does not exist, see `PlanErrorDetail::PrefixDisabled`
    #[serde(default = "default_true")]
    pub uses_prefix: bool,

    /// Placeholders the plan defines, name -> value with placeholders, e.g. `USER_HOME` =
    /// `{PREFIX_PATH}/pfx/drive_c/users/steamuser`. Usable in save paths and steps, they may refer to each other
    /// The server refuses built-in names and cycles
    #[serde(default)]
    pub path_variables: HashMap<String, String>,

    /// Save entries of the plan, see `save_path`
    #[serde(default)]
    pub save_entries: Vec<crate::library::save_path::SaveEntry>,

    /// How they combine with the game's save entries
    #[serde(default)]
    pub save_entries_mode: crate::library::save_path::SaveEntriesMode,
}

/// Helper Method: Serde default true
///
/// # Returns
/// true
fn default_true() -> bool {
    true
}

impl ExecutionPlan {
    /// `prefix` if this plan keeps a prefix folder, else `None`.
    ///
    /// # Arguments
    /// * `prefix` - PathBuf
    ///
    /// # Returns
    /// Option<PathBuf>
    pub fn prefix_path(&self, prefix: PathBuf) -> Option<PathBuf> {
        self.uses_prefix.then_some(prefix)
    }
}

/// Lobby member for placeholders
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct LobbyPeerContext {
    pub uuid: String,
    pub numid: String,
    pub name: String,
    pub ip: String,
}

/// Values the placeholders of a plan resolve to
#[derive(Debug, Default, Clone)]
pub struct ExecutionContext {
    pub runtime_paths: Vec<PathBuf>,
    pub downloaded_entities: HashMap<usize, PathBuf>,
    pub game_dir: Option<PathBuf>,
    pub game_exe: Option<PathBuf>,
    pub exe_dir: Option<PathBuf>,
    pub prefix_path: Option<PathBuf>,
    pub launch_options: Option<String>,
    pub user_id: Option<String>,
    pub username: Option<String>,
    pub virtual_ip: Option<String>,
    /// Broadcast address of the lobby's subnet, the subnet is an admin setting, not always 10.0.0.255
    pub virtual_broadcast: Option<String>,
    pub lobby_peers: Vec<LobbyPeerContext>,
    /// `{FREAM_BRIDGE}`: address of the game bridge for this game, `multiplayer::game_bridge`, only at launch
    pub fream_bridge: Option<String>,
    /// Place in the connected Fream lobby, decides `RunOn`
    pub lobby_role: LobbyRole,
    /// `{LOBBY_NAME}`, with options, see `text_placeholder`
    pub lobby_name: Option<String>,
    /// `{LOBBY_HOST_IP}`: virtual IP of the lobby's host, own one when hosting
    pub lobby_host_ip: Option<String>,
    /// `{USER_AVATAR}`: the player's profile picture as a file, see `user_avatar`, only at launch. The file does
    /// not exist without a picture
    pub user_avatar: Option<PathBuf>,
}

const INTERNAL_LOBBY_PEERS_KEY: &str = "__FREAM_LOBBY_PEERS_JSON__";
/// Set in the variables of a plan without prefix: `{PREFIX_PATH}` is then reported as `PrefixDisabled`.
pub(crate) const INTERNAL_PREFIX_DISABLED_KEY: &str = "__FREAM_PREFIX_DISABLED__";

/// Why a step, or environment variable of an execution plan could not run, sent to the UI as data, the
/// sentences shown there come from i18n, `run.plan_error.*`
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "code", rename_all = "camelCase")]
pub enum PlanErrorDetail {
    /// `{NAME}` is not defined in this phase. `suggestions` lists what was probably meant
    #[serde(rename_all = "camelCase")]
    UnknownPlaceholder { placeholder: String, suggestions: Vec<String> },
    /// `{PREFIX_PATH}` in a plan that creates no prefix, `usesPrefix: false`
    #[serde(rename_all = "camelCase")]
    PrefixDisabled { placeholder: String },
    /// `{RUNTIME_PATH_n}` / `{DOWNLOADED_ENTITY_n}` with n >= number of runtimes of the executor
    #[serde(rename_all = "camelCase")]
    RuntimeIndexOutOfRange { placeholder: String, index: usize, count: usize },
    #[serde(rename_all = "camelCase")]
    ProgramNotFound { path: String },
    /// The program lies inside a runtime directory but is missing there: the runtime is not, fully set up
    #[serde(rename_all = "camelCase")]
    RuntimeIncomplete { runtime_id: String, path: String },
    #[serde(rename_all = "camelCase")]
    CommandFailed { program: String, exit_code: Option<i32>, stderr: String },
    #[serde(rename_all = "camelCase")]
    Io { path: String, message: String },
    /// `ON_GAME_START` has no applicable `EXECUTE_COMMAND` without `background`, nothing to start
    NoGameStep,
}

/// Which part of a step the error refers to
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanField {
    Command,
    WorkingDirectory,
    Content,
    EnvVar,
}

/// Failed step or env var with the reason
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanError {
    pub phase: StepPhase,
    /// 1-based position of the step within its phase, as shown in the plan editor, `None` for an
    /// environment variable
    pub step: Option<usize>,
    pub step_type: Option<StepType>,
    pub field: PlanField,
    /// Name of the environment variable when `field` is `EnvVar`.
    pub env_var: Option<String>,
    /// The text as written in the plan, before placeholders were replaced
    pub template: String,
    pub detail: PlanErrorDetail,
}

impl std::fmt::Display for PlanError {
    /// Readable text of the error
    ///
    /// # Arguments
    /// * `f` - formatter
    ///
    /// # Returns
    /// fmt::Result
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.step, &self.env_var) {
            (Some(n), _) => write!(f, "{:?} step {} ({:?}, {:?})", self.phase, n, self.step_type, self.field)?,
            (None, Some(name)) => write!(f, "{:?} environment variable {}", self.phase, name)?,
            (None, None) => write!(f, "{:?}", self.phase)?,
        }
        write!(f, ", template '{}': ", self.template)?;
        match &self.detail {
            PlanErrorDetail::UnknownPlaceholder { placeholder, suggestions } if suggestions.is_empty() => {
                write!(f, "unknown placeholder {} (not available in this phase)", placeholder)
            }
            PlanErrorDetail::UnknownPlaceholder { placeholder, suggestions } => {
                write!(f, "unknown placeholder {}, did you mean {}?", placeholder, suggestions.join(" / "))
            }
            PlanErrorDetail::PrefixDisabled { placeholder } => {
                write!(f, "{} used, but the plan creates no prefix (usesPrefix is off)", placeholder)
            }
            PlanErrorDetail::RuntimeIndexOutOfRange { placeholder, index, count } => write!(
                f,
                "{} refers to runtime #{} but the executor only has {} runtime(s) (indices start at 0)",
                placeholder, index, count
            ),
            PlanErrorDetail::ProgramNotFound { path } => write!(f, "program not found: {}", path),
            PlanErrorDetail::NoGameStep => write!(f, "no EXECUTE_COMMAND without background in this phase, nothing to start"),
            PlanErrorDetail::RuntimeIncomplete { runtime_id, path } => write!(
                f,
                "program {} missing in runtime {} (runtime not or not completely set up by ON_RUNTIME_INSTALL)",
                path, runtime_id
            ),
            PlanErrorDetail::CommandFailed { program, exit_code, stderr } => {
                write!(f, "{} exited with code {:?}", program, exit_code)?;
                if !stderr.is_empty() {
                    write!(f, ", stderr: {}", stderr)?;
                }
                Ok(())
            }
            PlanErrorDetail::Io { path, message } => write!(f, "{}: {}", path, message),
        }
    }
}

/// Where a step sits in the plan, to build a `PlanError`.
#[derive(Clone, Copy)]
struct StepRef<'a> {
    phase: &'a StepPhase,
    number: usize,
    step: &'a ExecutionStep,
}

impl StepRef<'_> {
    /// Helper Method: Error of this step
    ///
    /// # Arguments
    /// * `field` - field of the step
    /// * `template` - text with the problem
    /// * `detail` - reason
    ///
    /// # Returns
    /// PlanError
    fn error(&self, field: PlanField, template: &str, detail: PlanErrorDetail) -> PlanError {
        PlanError {
            phase: self.phase.clone(),
            step: Some(self.number),
            step_type: Some(self.step.step_type.clone()),
            field,
            env_var: None,
            template: template.to_string(),
            detail,
        }
    }
}

/// Helper Method: Deterministic FNV-1a 32-bit hash helper
///
/// # Arguments
/// * `input` - &str
///
/// # Returns
/// u32
fn fnv1a_32(input: &str) -> u32 {
    let mut hash: u32 = 0x811c9dc5;
    for byte in input.trim().to_lowercase().bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(0x01000193);
    }
    if hash == 0 { 1 } else { hash }
}

/// Converts a Fream UUID into a deterministic 64-bit numeric ID, `NUMID`
///
/// # Arguments
/// * `user_uuid` - &str
///
/// # Returns
/// u64
pub fn fream_uuid_to_numid(user_uuid: &str) -> u64 {
    const NUMERIC_ID_BASE: u64 = 0x0110000100000000;
    let account_id = fnv1a_32(user_uuid) as u64;
    NUMERIC_ID_BASE | account_id
}

impl ExecutionContext {
    /// Placeholder values of the context
    ///
    /// # Returns
    /// Map name to value
    pub fn to_variable_map(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();

        // Only indexed names exist: `{RUNTIME_PATH}` without an index is NOT an alias of `{RUNTIME_PATH_0}`
        // (an executor with several runtimes silently got the wrong one), it is reported as unknown placeholder
        for (idx, path) in self.runtime_paths.iter().enumerate() {
            map.insert(format!("RUNTIME_PATH_{}", idx), path.to_string_lossy().to_string());
        }

        for (idx, path) in &self.downloaded_entities {
            map.insert(format!("DOWNLOADED_ENTITY_{}", idx), path.to_string_lossy().to_string());
        }

        if let Some(p) = &self.game_dir {
            map.insert("GAME_DIR".to_string(), p.to_string_lossy().to_string());
        }
        if let Some(p) = &self.game_exe {
            map.insert("GAME_EXE".to_string(), p.to_string_lossy().to_string());
        }
        if let Some(p) = &self.exe_dir {
            map.insert("EXE_DIR".to_string(), p.to_string_lossy().to_string());
        }
        if let Some(p) = &self.prefix_path {
            map.insert("PREFIX_PATH".to_string(), p.to_string_lossy().to_string());
        }
        if let Ok(home) = std::env::var("HOME") {
            map.insert("HOME".to_string(), home);
        }
        if let Some(uid) = &self.user_id {
            map.insert("USER_ID".to_string(), uid.clone());
            map.insert(
                "USER_NUMID".to_string(),
                fream_uuid_to_numid(uid).to_string(),
            );
        }
        if let Some(uname) = &self.username {
            map.insert("USERNAME".to_string(), uname.clone());
        }
        if let Some(vip) = &self.virtual_ip {
            map.insert("VIRTUAL_IP".to_string(), vip.clone());
        }
        if let Some(bcast) = &self.virtual_broadcast {
            map.insert("VIRTUAL_BROADCAST".to_string(), bcast.clone());
        }
        if let Some(bridge) = &self.fream_bridge {
            map.insert("FREAM_BRIDGE".to_string(), bridge.clone());
        }
        if let Some(name) = &self.lobby_name {
            map.insert("LOBBY_NAME".to_string(), name.clone());
        }
        if let Some(ip) = &self.lobby_host_ip {
            map.insert("LOBBY_HOST_IP".to_string(), ip.clone());
        }
        if let Some(p) = &self.user_avatar {
            map.insert("USER_AVATAR".to_string(), p.to_string_lossy().to_string());
        }

        if let Ok(peers_json) = serde_json::to_string(&self.lobby_peers) {
            map.insert(INTERNAL_LOBBY_PEERS_KEY.to_string(), peers_json);
        }

        // Only the arguments part, with `%command%`, the rest is environment / wrapper, see `launch_options`
        map.insert(
            "LAUNCH_OPTIONS".to_string(),
            crate::library::launch_options::LaunchOptions::parse(self.launch_options.as_deref().unwrap_or_default())
                .args,
        );

        map
    }
}

/// Start command with env, ready to spawn
pub struct PreparedLaunchCommand {
    pub command_str: String,
    pub working_directory: Option<String>,
    pub env_vars: HashMap<String, String>,
    /// 1-based position of the launch step within `OnGameStart`
    pub step: usize,
    /// The launch command as written in the plan
    pub template: String,
    /// Programs started by `background` steps, end them with the game, `BackgroundProcesses::stop`
    pub background: BackgroundProcesses,
}

/// Programs a plan started next to the game, `background` steps, each in its own process group
#[derive(Debug, Default, Clone)]
pub struct BackgroundProcesses {
    pub pids: Vec<u32>,
}

impl BackgroundProcesses {
    /// Ends every program, and its children: SIGTERM to its process group, SIGKILL 2 s later
    pub fn stop(&self) {
        if self.pids.is_empty() {
            return;
        }
        let groups: Vec<i32> = self.pids.iter().filter_map(|p| i32::try_from(*p).ok()).filter(|p| *p > 1).collect();
        for pg in &groups {
            println!("[ExecutionRunner] stopping background program (process group {})", pg);
            unsafe {
                libc::kill(-pg, libc::SIGTERM);
            }
        }
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            for pg in groups {
                unsafe {
                    libc::kill(-pg, libc::SIGKILL);
                }
            }
        });
    }
}

/// Runs execution plans
pub struct ExecutionRunner;

impl ExecutionRunner {
    /// Helper Method: Steps of one phase with their 1-based position in that phase, as numbered in the plan editor
    /// The steps of `phase` that apply to this lobby role, numbered as in the plan editor, all steps of the phase
    ///
    /// # Arguments
    /// * `plan` - &ExecutionPlan
    /// * `phase` - &StepPhase
    /// * `role` - LobbyRole
    ///
    /// # Returns
    /// Vec<StepRef<>>
    fn phase_steps<'a>(plan: &'a ExecutionPlan, phase: &'a StepPhase, role: LobbyRole) -> Vec<StepRef<'a>> {
        plan.steps
            .iter()
            .filter(|step| &step.phase == phase)
            .enumerate()
            .filter(|(_, step)| step.run_on.applies(role))
            .map(|(idx, step)| StepRef { phase, number: idx + 1, step })
            .collect()
    }

    /// Helper Method: Logs a plan error
    ///
    /// # Arguments
    /// * `error` - error
    ///
    /// # Returns
    /// The same error
    fn log_error(error: PlanError) -> PlanError {
        eprintln!("[ExecutionRunner ERROR] {}", error);
        error
    }

    /// Runs the steps of a phase in order
    ///
    /// # Arguments
    /// * `phase` - phase
    /// * `plan` - plan
    /// * `ctx` - context
    ///
    /// # Returns
    /// Ok when all steps ran
    ///
    /// # Errors
    /// PlanError of the first failed step
    pub async fn run_phase(
        phase: StepPhase,
        plan: &ExecutionPlan,
        ctx: &ExecutionContext,
    ) -> Result<(), PlanError> {
        println!("[ExecutionRunner] === Starting Phase: {:?} ===", phase);
        let vars = Self::plan_variables(plan, ctx);
        let env_vars = Self::resolve_environment_variables(&plan.environment_variables, &vars);
        // Outside the launch the context is not complete, e.g. no prefix while installing a runtime: an
        // unresolved variable is only reported, it matters when the game starts
        Self::check_environment(&phase, plan, &vars, false)?;

        let matching_steps: Vec<StepRef> = Self::phase_steps(plan, &phase, ctx.lobby_role)
            .into_iter()
            .filter(|sref| {
                if phase == StepPhase::OnRuntimeInstall && !ctx.downloaded_entities.is_empty() {
                    return Self::step_matches_active_runtime_install(
                        sref.step,
                        &ctx.downloaded_entities,
                    );
                }
                true
            })
            .collect();

        println!(
            "[ExecutionRunner] Found {} matching steps for phase {:?}",
            matching_steps.len(),
            phase
        );

        for sref in &matching_steps {
            println!(
                "[ExecutionRunner] Step {} in {:?}: Type={:?}",
                sref.number, phase, sref.step.step_type
            );
            Self::execute_single_step(*sref, ctx, &vars, &env_vars).await?;
        }

        println!(
            "[ExecutionRunner] === Phase {:?} Completed Successfully ===",
            phase
        );
        Ok(())
    }

    /// Helper Method: Checks the plan's environment variables for placeholders that stayed unresolved. `strict`: fail, game
    /// start, otherwise only log a warning
    ///
    /// # Arguments
    /// * `phase` - &StepPhase
    /// * `plan` - &ExecutionPlan
    /// * `vars` - &HashMap<String, String>
    /// * `strict` - bool
    ///
    /// # Returns
    /// Result<(), PlanError>
    ///
    /// # Errors
    /// Err with the reason when it fails
    fn check_environment(
        phase: &StepPhase,
        plan: &ExecutionPlan,
        vars: &HashMap<String, String>,
        strict: bool,
    ) -> Result<(), PlanError> {
        let mut names: Vec<&String> = plan.environment_variables.keys().collect();
        names.sort();
        for name in names {
            let template = &plan.environment_variables[name];
            let resolved = Self::replace_placeholders(template, vars);
            let Some(detail) = Self::check_unresolved(&resolved, vars, false) else {
                continue;
            };
            let error = PlanError {
                phase: phase.clone(),
                step: None,
                step_type: None,
                field: PlanField::EnvVar,
                env_var: Some(name.clone()),
                template: template.clone(),
                detail,
            };
            if strict {
                return Err(Self::log_error(error));
            }
            println!("[ExecutionRunner WARNING] {} (passed on unresolved)", error);
        }
        Ok(())
    }

    /// Returns the problem with the first placeholder that is still in `resolved`, if any. `{NAME}` counts when
    /// NAME is upper case, `${VAR}` of shell scripts is left alone. In text file content, `content_only` only
    /// runtime placeholders are checked, the rest may be legitimate file syntax
    ///
    /// # Arguments
    /// * `resolved` - &str
    /// * `vars` - &HashMap<String, String>
    /// * `content_only` - bool
    ///
    /// # Returns
    /// Option<PlanErrorDetail>
    pub(crate) fn check_unresolved(
        resolved: &str,
        vars: &HashMap<String, String>,
        content_only: bool,
    ) -> Option<PlanErrorDetail> {
        let bytes = resolved.as_bytes();
        for (open, _) in resolved.match_indices('{') {
            if open > 0 && bytes[open - 1] == b'$' {
                continue;
            }
            let start = open + 1;
            let len = resolved[start..]
                .bytes()
                .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
                .count();
            let end = start + len;
            if len == 0 || !bytes[start].is_ascii_uppercase() || bytes.get(end) != Some(&b'}') {
                continue;
            }
            let name = &resolved[start..end];
            let is_runtime = name.starts_with("RUNTIME_PATH") || name.starts_with("DOWNLOADED_ENTITY");
            if content_only && !is_runtime {
                continue;
            }
            return Some(Self::describe_unresolved(name, vars));
        }
        None
    }

    /// Helper Method: Why a placeholder stayed
    ///
    /// # Arguments
    /// * `name` - placeholder
    /// * `vars` - known values
    ///
    /// # Returns
    /// PlanErrorDetail
    fn describe_unresolved(name: &str, vars: &HashMap<String, String>) -> PlanErrorDetail {
        let placeholder = format!("{{{}}}", name);
        if name == "PREFIX_PATH" && vars.contains_key(INTERNAL_PREFIX_DISABLED_KEY) {
            return PlanErrorDetail::PrefixDisabled { placeholder };
        }
        let runtime_count = vars.keys().filter(|k| k.starts_with("RUNTIME_PATH_")).count();
        for family in ["RUNTIME_PATH", "DOWNLOADED_ENTITY"] {
            let prefix = format!("{}_", family);
            if let Some(index) = name.strip_prefix(&prefix).and_then(|n| n.parse::<usize>().ok()) {
                if index >= runtime_count {
                    return PlanErrorDetail::RuntimeIndexOutOfRange { placeholder, index, count: runtime_count };
                }
            }
            if name == family || name.starts_with(&prefix) {
                let mut suggestions: Vec<String> = vars
                    .keys()
                    .filter(|k| k.starts_with(&prefix))
                    .map(|k| format!("{{{}}}", k))
                    .collect();
                suggestions.sort();
                return PlanErrorDetail::UnknownPlaceholder { placeholder, suggestions };
            }
        }
        PlanErrorDetail::UnknownPlaceholder { placeholder, suggestions: Vec::new() }
    }

    /// Helper Method: Replaces the placeholders of one field of a step and fails if one could not be resolved
    ///
    /// # Arguments
    /// * `sref` - StepRef
    /// * `field` - PlanField
    /// * `template` - &str
    /// * `vars` - &HashMap<String, String>
    ///
    /// # Returns
    /// Result<String, PlanError>
    ///
    /// # Errors
    /// Err with the reason when it fails
    fn resolve_field(
        sref: StepRef,
        field: PlanField,
        template: &str,
        vars: &HashMap<String, String>,
    ) -> Result<String, PlanError> {
        let resolved = Self::replace_placeholders(template, vars);
        match Self::check_unresolved(&resolved, vars, field == PlanField::Content) {
            Some(detail) => Err(Self::log_error(sref.error(field, template, detail))),
            None => Ok(resolved),
        }
    }

    /// What to report for a program that does not exist: inside a runtime directory the runtime is incomplete
    ///
    /// # Arguments
    /// * `program` - &Path
    /// * `runtime_paths` - &[PathBuf]
    ///
    /// # Returns
    /// PlanErrorDetail
    pub fn missing_program_detail(program: &Path, runtime_paths: &[PathBuf]) -> PlanErrorDetail {
        let path = program.to_string_lossy().into_owned();
        match runtime_paths.iter().find(|r| program.starts_with(r)).and_then(|r| r.file_name()) {
            Some(runtime_id) => PlanErrorDetail::RuntimeIncomplete {
                runtime_id: runtime_id.to_string_lossy().into_owned(),
                path,
            },
            None => PlanErrorDetail::ProgramNotFound { path },
        }
    }

    /// Checks whether an `OnRuntimeInstall` step applies to the currently downloaded runtime index(es)
    ///
    /// # Arguments
    /// * `step` - &ExecutionStep
    /// * `active_entities` - &HashMap<usize, PathBuf>
    ///
    /// # Returns
    /// bool
    pub fn step_matches_active_runtime_install(
        step: &ExecutionStep,
        active_entities: &HashMap<usize, PathBuf>,
    ) -> bool {
        let mut referenced_indices = Vec::new();
        for text in [
            Some(step.command_or_path.as_str()),
            step.working_directory.as_deref(),
            step.content.as_deref(),
        ]
            .into_iter()
            .flatten()
        {
            Self::collect_indexed_placeholders(
                text,
                "DOWNLOADED_ENTITY_",
                &mut referenced_indices,
            );
            Self::collect_indexed_placeholders(text, "RUNTIME_PATH_", &mut referenced_indices);
        }

        if referenced_indices.is_empty() {
            active_entities.contains_key(&0)
        } else {
            referenced_indices
                .iter()
                .all(|idx| active_entities.contains_key(idx))
        }
    }

    /// Helper Method: Indexes of placeholders like {PREFIX_n}
    ///
    /// # Arguments
    /// * `text` - text
    /// * `prefix` - placeholder name
    /// * `out` - found indexes
    fn collect_indexed_placeholders(text: &str, prefix: &str, out: &mut Vec<usize>) {
        let marker = format!("{{{}", prefix);
        let mut search_from = 0;
        while let Some(rel_pos) = text[search_from..].find(&marker) {
            let num_start = search_from + rel_pos + marker.len();
            if let Some(rel_end) = text[num_start..].find('}') {
                let num_str = &text[num_start..num_start + rel_end];
                if let Ok(idx) = num_str.trim().parse::<usize>() {
                    if !out.contains(&idx) {
                        out.push(idx);
                    }
                }
                search_from = num_start + rel_end + 1;
            } else {
                break;
            }
        }
    }

    /// Runs all pre-launch steps in `OnGameStart` and returns the final `ExecuteCommand` step
    /// so `RunManager` can spawn and monitor it as the main game process
    ///
    /// # Arguments
    /// * `plan` - &ExecutionPlan
    /// * `ctx` - &ExecutionContext
    ///
    /// # Returns
    /// Result<PreparedLaunchCommand, PlanError>
    ///
    /// # Errors
    /// Err with the reason when a step fails, `NoGameStep` when the phase names no game
    pub async fn run_pre_launch_and_extract_launch_step(
        plan: &ExecutionPlan,
        ctx: &ExecutionContext,
    ) -> Result<PreparedLaunchCommand, PlanError> {
        let phase = StepPhase::OnGameStart;
        let vars = Self::plan_variables(plan, ctx);
        let env_vars = Self::resolve_environment_variables(&plan.environment_variables, &vars);
        Self::check_environment(&phase, plan, &vars, true)?;

        let start_steps = Self::phase_steps(plan, &phase, ctx.lobby_role);

        let launch_step_idx = start_steps
            .iter()
            .rposition(|sref| sref.step.step_type == StepType::ExecuteCommand && !sref.step.background);

        let mut background = BackgroundProcesses::default();
        for (idx, sref) in start_steps.iter().enumerate() {
            if Some(idx) == launch_step_idx {
                continue;
            }
            if sref.step.background && sref.step.step_type == StepType::ExecuteCommand {
                match Self::spawn_background(*sref, ctx, &vars, &env_vars) {
                    Ok(pid) => background.pids.push(pid),
                    Err(e) => {
                        background.stop();
                        return Err(e);
                    }
                }
                continue;
            }
            if let Err(e) = Self::execute_single_step(*sref, ctx, &vars, &env_vars).await {
                background.stop();
                return Err(e);
            }
        }

        if let Some(idx) = launch_step_idx {
            let sref = start_steps[idx];
            let launch_step = sref.step;
            let resolved = Self::resolve_field(sref, PlanField::Command, &launch_step.command_or_path, &vars).and_then(|cmd| {
                let wd = match launch_step.working_directory.as_deref() {
                    Some(w) => Some(Self::resolve_field(sref, PlanField::WorkingDirectory, w, &vars)?),
                    None => None,
                };
                Ok((cmd, wd))
            });
            let (cmd, wd) = match resolved {
                Ok(v) => v,
                Err(e) => {
                    background.stop();
                    return Err(e);
                }
            };

            Ok(PreparedLaunchCommand {
                command_str: cmd,
                working_directory: wd,
                env_vars,
                step: sref.number,
                template: launch_step.command_or_path.clone(),
                background,
            })
        } else {
            // no built-in start command, the plan must name the game
            background.stop();
            Err(Self::log_error(PlanError {
                phase,
                step: None,
                step_type: None,
                field: PlanField::Command,
                env_var: None,
                template: String::new(),
                detail: PlanErrorDetail::NoGameStep,
            }))
        }
    }

    /// Helper Method: Starts a `background` step without waiting for it, own process group, so it and its children can be ended
    /// together, returns its pid
    ///
    /// # Arguments
    /// * `sref` - StepRef<>
    /// * `ctx` - &ExecutionContext
    /// * `vars` - &HashMap<String, String>
    /// * `env_vars` - &HashMap<String, String>
    ///
    /// # Returns
    /// Result<u32, PlanError>
    ///
    /// # Errors
    /// Err with the reason when it fails
    fn spawn_background(
        sref: StepRef<'_>,
        ctx: &ExecutionContext,
        vars: &HashMap<String, String>,
        env_vars: &HashMap<String, String>,
    ) -> Result<u32, PlanError> {
        let step = sref.step;
        let cmd = Self::resolve_field(sref, PlanField::Command, &step.command_or_path, vars)?;
        let work_dir = match step.working_directory.as_deref().filter(|w| !w.trim().is_empty()) {
            Some(w) => Some(Self::resolve_field(sref, PlanField::WorkingDirectory, w, vars)?),
            None => None,
        };
        let fail = |detail: PlanErrorDetail| Self::log_error(sref.error(PlanField::Command, &step.command_or_path, detail));
        let (binary, args) = Self::parse_command_line(&cmd);
        if binary.as_os_str().is_empty() {
            return Err(fail(PlanErrorDetail::ProgramNotFound { path: String::new() }));
        }
        if binary.is_absolute() && !binary.exists() {
            return Err(fail(Self::missing_program_detail(&binary, &ctx.runtime_paths)));
        }
        Self::ensure_executable(&binary);
        let mut command = crate::system::host_env::async_command(&binary);
        command.args(&args).envs(env_vars).stdin(std::process::Stdio::null()).process_group(0);
        if let Some(dir) = work_dir.as_deref().filter(|d| Path::new(d).is_dir()) {
            command.current_dir(dir);
        }
        let child = command.spawn().map_err(|e| {
            fail(if e.kind() == std::io::ErrorKind::NotFound {
                Self::missing_program_detail(&binary, &ctx.runtime_paths)
            } else {
                PlanErrorDetail::Io { path: binary.to_string_lossy().into_owned(), message: e.to_string() }
            })
        })?;
        let pid = child.id().unwrap_or(0);
        println!("[ExecutionRunner] step {} started in the background (pid {}): {}", sref.number, pid, cmd);
        // Not waited for: tokio reaps it when it ends
        drop(child);
        Ok(pid)
    }

    /// Helper Method: Runs one step
    ///
    /// # Arguments
    /// * `sref` - step with its position
    /// * `ctx` - context
    /// * `vars` - placeholder values
    /// * `env_vars` - env of the plan
    ///
    /// # Returns
    /// Ok when done
    ///
    /// # Errors
    /// PlanError when it fails
    async fn execute_single_step(
        sref: StepRef<'_>,
        ctx: &ExecutionContext,
        vars: &HashMap<String, String>,
        env_vars: &HashMap<String, String>,
    ) -> Result<(), PlanError> {
        let step = sref.step;
        let target_resolved = Self::resolve_field(sref, PlanField::Command, &step.command_or_path, vars)?;
        let raw_work_dir = match step.working_directory.as_deref().filter(|w| !w.trim().is_empty()) {
            Some(w) => Some(Self::resolve_field(sref, PlanField::WorkingDirectory, w, vars)?),
            None => None,
        };
        let io_error = |path: &str, error: String| {
            Self::log_error(sref.error(
                PlanField::Command,
                &step.command_or_path,
                PlanErrorDetail::Io { path: path.to_string(), message: error },
            ))
        };

        match step.step_type {
            StepType::CreateDirectory => {
                println!("[ExecutionRunner] Creating directory: '{}'", target_resolved);
                fs::create_dir_all(&target_resolved)
                    .await
                    .map_err(|e| io_error(&target_resolved, e.to_string()))?;
            }
            StepType::DeleteDirectory => {
                let path = Path::new(&target_resolved);
                if path.exists() {
                    println!("[ExecutionRunner] Deleting directory: '{}'", target_resolved);
                    fs::remove_dir_all(path)
                        .await
                        .map_err(|e| io_error(&target_resolved, e.to_string()))?;
                }
            }
            StepType::CreateTextFile => {
                let file_path = Path::new(&target_resolved);
                if let Some(parent) = file_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent)
                            .await
                            .map_err(|e| io_error(&parent.to_string_lossy(), e.to_string()))?;
                    }
                }
                let raw_content = step.content.as_deref().unwrap_or_default();
                let resolved_content = Self::resolve_field(sref, PlanField::Content, raw_content, vars)?;
                println!("[ExecutionRunner] Creating text file: '{}'", target_resolved);
                fs::write(file_path, resolved_content)
                    .await
                    .map_err(|e| io_error(&target_resolved, e.to_string()))?;
            }
            StepType::ExecuteCommand => {
                Self::execute_command(&target_resolved, raw_work_dir.as_deref(), env_vars, &ctx.runtime_paths)
                    .await
                    .map_err(|detail| {
                        Self::log_error(sref.error(PlanField::Command, &step.command_or_path, detail))
                    })?;
            }
            StepType::InstallRedistributable => {
                let redist_path = PathBuf::from(&target_resolved);
                if !redist_path.exists() {
                    println!(
                        "[ExecutionRunner] Redistributable path '{:?}' does not exist. Skipping step.",
                        redist_path
                    );
                    return Ok(());
                }

                let mut installers = Vec::new();
                if redist_path.is_dir() {
                    Self::collect_installers(&redist_path, &mut installers);
                } else if redist_path.is_file() {
                    installers.push(redist_path);
                }

                if installers.is_empty() {
                    return Ok(());
                }

                let proton_bin = ctx
                    .runtime_paths
                    .iter()
                    .find_map(|p| Self::find_proton_binary(p));

                for installer in installers {
                    let cmd_str = if let Some(ref proton) = proton_bin {
                        format!(
                            "\"{}\" run \"{}\"",
                            proton.to_string_lossy(),
                            installer.to_string_lossy()
                        )
                    } else {
                        format!("\"{}\"", installer.to_string_lossy())
                    };

                    if let Err(e) = Self::execute_command(
                        &cmd_str,
                        raw_work_dir.as_deref(),
                        env_vars,
                        &ctx.runtime_paths,
                    )
                        .await
                    {
                        eprintln!(
                            "[ExecutionRunner WARNING] Redistributable installer {:?} failed: {:?}",
                            installer, e
                        );
                    }
                }
            }
            StepType::UnpackArchive => {
                let mut indices = Vec::new();
                Self::collect_indexed_placeholders(
                    &step.command_or_path,
                    "DOWNLOADED_ENTITY_",
                    &mut indices,
                );
                let entity_idx = indices.first().copied().unwrap_or(0);

                let dest_dir = raw_work_dir
                    .map(PathBuf::from)
                    .or_else(|| ctx.runtime_paths.get(entity_idx).cloned())
                    .or_else(|| ctx.runtime_paths.first().cloned())
                    .or_else(|| ctx.prefix_path.clone())
                    .ok_or_else(|| {
                        io_error(&target_resolved, "no target directory for UNPACK_ARCHIVE".to_string())
                    })?;

                println!(
                    "[ExecutionRunner] Unpacking archive '{}' into '{:?}'",
                    target_resolved, dest_dir
                );
                Self::unpack_archive(Path::new(&target_resolved), &dest_dir)
                    .await
                    .map_err(|e| io_error(&target_resolved, e))?;
            }
        }

        Ok(())
    }

    /// Replaces placeholders, lobby lists too
    ///
    /// # Arguments
    /// * `template` - text
    /// * `vars` - placeholder values
    ///
    /// # Returns
    /// Text with values
    pub fn replace_placeholders(template: &str, vars: &HashMap<String, String>) -> String {
        let mut result = template.to_string();

        let peers: Vec<LobbyPeerContext> = vars
            .get(INTERNAL_LOBBY_PEERS_KEY)
            .and_then(|json| serde_json::from_str::<Vec<LobbyPeerContext>>(json).ok())
            .unwrap_or_default();

        // Replace dynamic {LOBBY_LIST_<FIELD1>__"<sep>"_"<join>"} or {LOBBY_LIST_<FIELD1>_"<join>"}
        result = Self::replace_lobby_list_placeholders(&result, &peers);
        // {USERNAME_<min>_<max>_"<forbidden>"_"<fill>"}, {LOBBY_NAME_}
        result = crate::library::text_placeholder::replace_text_options(&result, vars);

        for key in vars.keys() {
            if key == INTERNAL_LOBBY_PEERS_KEY {
                continue;
            }
            let broken_pattern = format!("{{{}]", key);
            let correct_pattern = format!("{{{}}}", key);
            result = result.replace(&broken_pattern, &correct_pattern);
        }

        for (key, value) in vars {
            if key == INTERNAL_LOBBY_PEERS_KEY {
                continue;
            }
            result = result.replace(&format!("{{{}}}", key), value);
        }
        result
    }

    /// Helper Method: Turns \n and \t into real characters
    ///
    /// # Arguments
    /// * `raw` - delimiter as written
    ///
    /// # Returns
    /// Delimiter
    fn unescape_delimiter(raw: &str) -> String {
        raw.replace("\\n", "\n")
            .replace("\\r", "\r")
            .replace("\\t", "\t")
            .replace("\\\"", "\"")
    }

    /// Helper Method: Parses and replaces `{LOBBY_LIST_}` placeholders supporting 1 to N fields:
    /// - 1 field: `{LOBBY_LIST_IP_"\n"}`
    /// - N fields: `{LOBBY_LIST_NUMID_NAME_"="_"\n"}` or `{LOBBY_LIST_IP_UUID_NAME_"|"_"\n"}`
    /// Supported field tokens: `IP`, `UUID`, `NUMID`, `NAME`, or `USERNAME`
    ///
    /// # Arguments
    /// * `input` - &str
    /// * `peers` - &[LobbyPeerContext]
    ///
    /// # Returns
    /// String
    fn replace_lobby_list_placeholders(input: &str, peers: &[LobbyPeerContext]) -> String {
        let mut result = input.to_string();
        let prefix = "{LOBBY_LIST_";
        let mut search_from = 0;

        while let Some(rel_start) = result[search_from..].find(prefix) {
            let start_idx = search_from + rel_start;
            let body_start = start_idx + prefix.len();

            // Find matching closing `}` outside of quotes
            let mut in_quotes = false;
            let mut escaped = false;
            let mut end_idx_opt = None;

            for (offset, ch) in result[body_start..].char_indices() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if ch == '\\' && in_quotes {
                    escaped = true;
                    continue;
                }
                if ch == '"' {
                    in_quotes = !in_quotes;
                    continue;
                }
                if ch == '}' && !in_quotes {
                    end_idx_opt = Some(body_start + offset);
                    break;
                }
            }

            let Some(end_idx) = end_idx_opt else {
                break;
            };

            let inner = &result[body_start..end_idx];
            if let Some(rendered) = Self:: evaluate_lobby_list_expr(inner, peers) {
                let full_end = end_idx + 1;
                result.replace_range(start_idx..full_end, &rendered);
                search_from = start_idx + rendered.len();
            } else {
                search_from = end_idx + 1;
            }
        }

        result
    }

    /// Helper Method: Value of a lobby list placeholder
    ///
    /// # Arguments
    /// * `inner` - content of the placeholder
    /// * `peers` - lobby members
    ///
    /// # Returns
    /// Joined list, None if invalid
    fn evaluate_lobby_list_expr(inner: &str, peers: &[LobbyPeerContext]) -> Option<String> {
        let first_quote_idx = inner.find('"')?;
        let fields_part = inner[..first_quote_idx].trim_end_matches('_');
        let quotes_part = &inner[first_quote_idx..];

        let fields: Vec<&str> = fields_part
            .split('_')
            .filter(|s| !s.trim().is_empty())
            .collect();

        if fields.is_empty() {
            return None;
        }

        // Extract all quoted strings in `quotes_part`
        let mut quoted_args = Vec::new();
        let mut current = String::new();
        let mut in_quotes = false;
        let mut escaped = false;

        for ch in quotes_part.chars() {
            if escaped {
                current.push('\\');
                current.push(ch);
                escaped = false;
                continue;
            }
            if ch == '\\' && in_quotes {
                escaped = true;
                continue;
            }
            if ch == '"' {
                if in_quotes {
                    quoted_args.push(Self::unescape_delimiter(&current));
                    current.clear();
                    in_quotes = false;
                } else {
                    in_quotes = true;
                }
                continue;
            }
            if in_quotes {
                current.push(ch);
            }
        }

        let (field_sep, row_join) = if fields.len() == 1 {
            let join_str = quoted_args.first().cloned().unwrap_or_else(|| "\n".to_string());
            (String::new(), join_str)
        } else if quoted_args.len() >= 2 {
            (quoted_args[0].clone(), quoted_args[1].clone())
        } else if quoted_args.len() == 1 {
            (quoted_args[0].clone(), "\n".to_string())
        } else {
            ("=".to_string(), "\n".to_string())
        };

        let mut rows = Vec::with_capacity(peers.len());
        for peer in peers {
            let mut cols = Vec::with_capacity(fields.len());
            for &field in &fields {
                let val = match field.to_uppercase().as_str() {
                    "IP" => peer.ip.as_str(),
                    "UUID" | "ID" => peer.uuid.as_str(),
                    "NUMID" => peer.numid.as_str(),
                    "NAME" | "USERNAME" => peer.name.as_str(),
                    _ => continue,
                };
                cols.push(val);
            }
            if !cols.is_empty() {
                rows.push(cols.join(&field_sep));
            }
        }

        Some(rows.join(&row_join))
    }

    /// The placeholders of `ctx` for `plan`: without a prefix there is no `{PREFIX_PATH}`, whatever the context has
    ///
    /// # Arguments
    /// * `plan` - &ExecutionPlan
    /// * `ctx` - &ExecutionContext
    ///
    /// # Returns
    /// HashMap<String, String>
    pub fn plan_variables(plan: &ExecutionPlan, ctx: &ExecutionContext) -> HashMap<String, String> {
        let mut vars = ctx.to_variable_map();
        if !plan.uses_prefix {
            vars.remove("PREFIX_PATH");
            vars.insert(INTERNAL_PREFIX_DISABLED_KEY.to_string(), String::new());
        }
        Self::add_path_variables(&mut vars, &plan.path_variables);
        vars
    }

    /// Adds the plan's path variables to `vars`, each resolved with the built-in placeholders and the other path
    /// variables, a built-in name is never overwritten, a variable that cannot be resolved completely, unknown
    /// placeholder, cycle is left out, so a use of it is reported as unknown placeholder
    ///
    /// # Arguments
    /// * `vars` - &mut HashMap<String, String>
    /// * `path_variables` - &HashMap<String, String>
    pub fn add_path_variables(vars: &mut HashMap<String, String>, path_variables: &HashMap<String, String>) {
        let mut pending: Vec<(&String, String)> = path_variables
            .iter()
            .filter(|(name, _)| !vars.contains_key(name.as_str()))
            .map(|(name, value)| (name, value.clone()))
            .collect();
        pending.sort_by(|a, b| a.0.cmp(b.0));
        // Each round resolves at least one more variable, otherwise the rest depends on a cycle or an unknown name
        while !pending.is_empty() {
            let mut progressed = false;
            let mut still: Vec<(&String, String)> = Vec::new();
            for (name, value) in pending {
                let resolved = Self::replace_placeholders(&value, vars);
                if Self::check_unresolved(&resolved, vars, false).is_none() {
                    vars.insert(name.clone(), resolved);
                    progressed = true;
                } else {
                    still.push((name, resolved));
                }
            }
            if !progressed {
                for (name, _) in &still {
                    eprintln!("[ExecutionRunner WARNING] path variable {} cannot be resolved (unknown placeholder or cycle)", name);
                }
                break;
            }
            pending = still;
        }
    }

    /// Env vars with placeholders replaced
    ///
    /// # Arguments
    /// * `env_plan` - env of the plan
    /// * `vars` - placeholder values
    ///
    /// # Returns
    /// Map name to value
    pub fn resolve_environment_variables(
        env_plan: &HashMap<String, String>,
        vars: &HashMap<String, String>,
    ) -> HashMap<String, String> {
        let mut resolved = HashMap::new();
        for (k, v) in env_plan {
            resolved.insert(k.clone(), Self::replace_placeholders(v, vars));
        }
        resolved
    }

    /// Helper Method: Runs a command of a step and waits
    ///
    /// # Arguments
    /// * `cmd_str` - command line
    /// * `working_dir` - folder, None for the current
    /// * `env_vars` - env
    /// * `runtime_paths` - runtime folders for the PATH
    ///
    /// # Returns
    /// Ok on exit code 0
    ///
    /// # Errors
    /// PlanErrorDetail with output when it fails
    async fn execute_command(
        cmd_str: &str,
        working_dir: Option<&str>,
        env_vars: &HashMap<String, String>,
        runtime_paths: &[PathBuf],
    ) -> Result<(), PlanErrorDetail> {
        let (binary_path, args) = Self::parse_command_line(cmd_str);
        if binary_path.as_os_str().is_empty() {
            return Ok(());
        }
        if binary_path.is_absolute() && !binary_path.exists() {
            return Err(Self::missing_program_detail(&binary_path, runtime_paths));
        }

        Self::ensure_executable(&binary_path);

        let mut command = crate::system::host_env::async_command(&binary_path);
        command.args(&args);
        command.envs(env_vars);

        if let Some(work_dir) = working_dir {
            if Path::new(work_dir).is_dir() {
                command.current_dir(work_dir);
            }
        }

        let output = command.output().await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Self::missing_program_detail(&binary_path, runtime_paths)
            } else {
                PlanErrorDetail::Io { path: binary_path.to_string_lossy().into_owned(), message: e.to_string() }
            }
        })?;

        if !output.status.success() {
            let stderr_str = String::from_utf8_lossy(&output.stderr);
            let stderr = stderr_str.trim();
            // Only the end: that is where the actual error is, and the UI shows it
            let tail_start = stderr
                .char_indices()
                .rev()
                .nth(1999)
                .map(|(i, _)| i)
                .unwrap_or(0);
            return Err(PlanErrorDetail::CommandFailed {
                program: binary_path.to_string_lossy().into_owned(),
                exit_code: output.status.code(),
                stderr: stderr[tail_start..].to_string(),
            });
        }

        Ok(())
    }

    /// Program and arguments of a command line
    ///
    /// # Arguments
    /// * `cmd_str` - command line
    ///
    /// # Returns
    /// Program and arguments
    pub fn parse_command_line(cmd_str: &str) -> (PathBuf, Vec<String>) {
        let raw_args = Self::split_args(cmd_str);
        if raw_args.is_empty() {
            return (PathBuf::new(), Vec::new());
        }

        let first = PathBuf::from(raw_args[0].trim_matches('"'));
        if first.is_file() {
            return (first, raw_args[1..].to_vec());
        }

        let mut combined_path = raw_args[0].clone();
        for i in 1..raw_args.len() {
            combined_path.push(' ');
            combined_path.push_str(&raw_args[i]);
            let test_path = PathBuf::from(combined_path.trim_matches('"'));
            if test_path.is_file() {
                return (test_path, raw_args[i + 1..].to_vec());
            }
        }

        (first, raw_args[1..].to_vec())
    }

    /// Helper Method: Finds installer files below a folder
    ///
    /// # Arguments
    /// * `dir` - folder
    /// * `out` - found installers
    fn collect_installers(dir: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    Self::collect_installers(&p, out);
                } else if p.is_file() {
                    let ext = p
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_lowercase();
                    if ext == "exe" || ext == "msi" {
                        out.push(p);
                    }
                }
            }
        }
    }

    /// Helper Method: Proton script of a runtime
    ///
    /// # Arguments
    /// * `runtime_path` - runtime folder
    ///
    /// # Returns
    /// Path, None if missing
    fn find_proton_binary(runtime_path: &Path) -> Option<PathBuf> {
        let direct = runtime_path.join("proton");
        if direct.is_file() {
            return Some(direct);
        }
        if let Ok(entries) = std::fs::read_dir(runtime_path) {
            for entry in entries.flatten() {
                let candidate = entry.path().join("proton");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    /// Helper Method: Unpacks an archive in a blocking task
    ///
    /// # Arguments
    /// * `archive_path` - archive
    /// * `destination` - target folder
    ///
    /// # Returns
    /// Ok when unpacked
    ///
    /// # Errors
    /// Err with the reason
    async fn unpack_archive(archive_path: &Path, destination: &Path) -> Result<(), String> {
        let archive_path = archive_path.to_path_buf();
        let destination = destination.to_path_buf();

        tokio::task::spawn_blocking(move || -> Result<(), String> {
            fs_extra_unpack(&archive_path, &destination)
        })
            .await
            .map_err(|e| format!("Unpack thread panicked: {}", e))?
    }

    /// Splits start options, quotes kept together
    ///
    /// # Arguments
    /// * `options` - options text
    ///
    /// # Returns
    /// List of arguments
    pub fn split_args(options: &str) -> Vec<String> {
        let mut args = Vec::new();
        let mut current = String::new();
        let mut quote: Option<char> = None;

        for ch in options.chars() {
            match quote {
                Some(active) if ch == active => quote = None,
                Some(_) => current.push(ch),
                None if ch == '\'' || ch == '"' => quote = Some(ch),
                None if ch.is_whitespace() => {
                    if !current.is_empty() {
                        args.push(std::mem::take(&mut current));
                    }
                }
                None => current.push(ch),
            }
        }

        if !current.is_empty() {
            args.push(current);
        }
        args
    }

    /// Sets the executable bits
    ///
    /// # Arguments
    /// * `path` - file
    pub fn ensure_executable(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(metadata) = std::fs::metadata(path) {
                let mut permissions = metadata.permissions();
                let mode = permissions.mode();
                if mode & 0o111 == 0 {
                    permissions.set_mode(mode | 0o755);
                    let _ = std::fs::set_permissions(path, permissions);
                }
            }
        }
        #[cfg(not(unix))]
        let _ = path;
    }
}

/// The message of an error with all its causes ("failed to unpack ``: No space left on device (os error 28)"), the
/// archive libraries only name the file in their own message
///
/// # Arguments
/// * `error` - &(dyn std::error::Error + )
///
/// # Returns
/// String
pub fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        if !text.is_empty() && !message.contains(&text) {
            message.push_str(": ");
            message.push_str(&text);
        }
        source = cause.source();
    }
    message
}

/// Supported archive kinds
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ArchiveFormat {
    Tar,
    TarGz,
    TarXz,
    Zip,
}

/// Helper Method: Archive kind from the first bytes of the file, the name does not matter: a plan may copy an
/// uploaded zip to `firmware.tar.gz` and it still unpacks as zip
///
/// # Arguments
/// * `archive_path` - archive
///
/// # Returns
/// Format, None if the file is no tar, gzip or xz compressed tar, or zip
fn archive_format(archive_path: &Path) -> Option<ArchiveFormat> {
    let mut head = [0u8; 262];
    let read = {
        use std::io::Read;
        let mut file = std::fs::File::open(archive_path).ok()?;
        let mut total = 0;
        while total < head.len() {
            match file.read(&mut head[total..]) {
                Ok(0) => break,
                Ok(n) => total += n,
                Err(_) => return None,
            }
        }
        total
    };
    archive_format_of(&head[..read])
}

/// Helper Method: Archive kind from its first bytes, gzip, xz, zip or the `ustar` mark of a plain tar
///
/// # Arguments
/// * `head` - &[u8] up to the first 262 bytes
///
/// # Returns
/// Format, None if unknown
fn archive_format_of(head: &[u8]) -> Option<ArchiveFormat> {
    if head.starts_with(&[0x1f, 0x8b]) {
        Some(ArchiveFormat::TarGz)
    } else if head.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0x00]) {
        Some(ArchiveFormat::TarXz)
    } else if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        Some(ArchiveFormat::Zip)
    } else if head.len() >= 262 && &head[257..262] == b"ustar" {
        Some(ArchiveFormat::Tar)
    } else {
        None
    }
}

/// Helper Method: Byte stream of a tar archive: plain, gzip or xz compressed
///
/// # Arguments
/// * `format` - ArchiveFormat
/// * `file` - std::fs::File
///
/// # Returns
/// Box<dyn std::io::Read>
fn tar_reader(format: ArchiveFormat, file: std::fs::File) -> Box<dyn std::io::Read> {
    match format {
        ArchiveFormat::TarGz => Box::new(flate2::read::GzDecoder::new(file)),
        ArchiveFormat::TarXz => Box::new(xz2::read::XzDecoder::new(file)),
        _ => Box::new(file),
    }
}

/// Helper Method: Unpacks a tar, tar.gz, tar.xz or zip archive, the kind comes from its content
///
/// # Arguments
/// * `archive_path` - archive
/// * `destination` - target folder
///
/// # Returns
/// Ok when unpacked
///
/// # Errors
/// Err for unknown formats or broken archives
fn fs_extra_unpack(archive_path: &Path, destination: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive_path).map_err(|e| error_chain(&e))?;
    let format = archive_format(archive_path)
        .ok_or_else(|| format!("{}: no tar, tar.gz, tar.xz or zip archive", archive_path.display()))?;
    std::fs::create_dir_all(destination).map_err(|e| error_chain(&e))?;

    match format {
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarXz => {
            let decoder = tar_reader(format, file);
            let mut archive = tar::Archive::new(decoder);
            archive.set_overwrite(true);
            archive.unpack(destination).map_err(|e| error_chain(&e))?;
        }
        ArchiveFormat::Zip => {
            let mut archive = zip::ZipArchive::new(file).map_err(|e| error_chain(&e))?;
            unpack_zip(&mut archive, destination)?;
        }
    }
    Ok(())
}

/// Helper Method: Unpacks a zip from the internet into a folder without trusting it: names leaving the folder stop
/// the unpacking, links may only point to a place inside it, SUID, SGID and sticky bits are never set
///
/// # Arguments
/// * `archive` - &mut zip::ZipArchive<R>
/// * `destination` - &Path existing target folder
///
/// # Returns
/// Ok when every entry is unpacked
///
/// # Errors
/// Err for broken archives, unsafe names or links and write errors
fn unpack_zip<R: std::io::Read + std::io::Seek>(archive: &mut zip::ZipArchive<R>, destination: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| error_chain(&e))?;
        let relative = entry
            .enclosed_name()
            .ok_or_else(|| format!("Unsafe path in the archive: {}", String::from_utf8_lossy(entry.name_raw())))?;
        let out = destination.join(&relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| format!("{}: {}", out.display(), error_chain(&e)))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {}", parent.display(), error_chain(&e)))?;
        }
        // A link written before may stand where this entry goes, it is replaced and never followed
        if std::fs::symlink_metadata(&out).is_ok() {
            std::fs::remove_file(&out).map_err(|e| format!("{}: {}", out.display(), error_chain(&e)))?;
        }
        if entry.is_symlink() {
            let mut target = String::new();
            std::io::Read::read_to_string(&mut entry, &mut target).map_err(|e| error_chain(&e))?;
            if !link_stays_inside(&relative, Path::new(&target)) {
                return Err(format!("Link {} points outside the folder: {}", relative.display(), target));
            }
            std::os::unix::fs::symlink(&target, &out).map_err(|e| format!("{}: {}", out.display(), error_chain(&e)))?;
            continue;
        }
        let mut file = std::fs::File::create(&out).map_err(|e| format!("{}: {}", out.display(), error_chain(&e)))?;
        std::io::copy(&mut entry, &mut file).map_err(|e| format!("{}: {}", out.display(), error_chain(&e)))?;
        if let Some(mode) = entry.unix_mode() {
            std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o777))
                .map_err(|e| format!("{}: {}", out.display(), error_chain(&e)))?;
        }
    }
    Ok(())
}

/// Helper Method: Whether a link at `link` (relative to the unpack folder) with this target stays inside the folder
///
/// # Arguments
/// * `link` - &Path place of the link, relative
/// * `target` - &Path link target as stored
///
/// # Returns
/// bool true for relative targets that never climb above the folder
fn link_stays_inside(link: &Path, target: &Path) -> bool {
    use std::path::Component;
    if target.is_absolute() {
        return false;
    }
    let mut depth: i64 = link.components().count() as i64 - 1;
    for part in target.components() {
        match part {
            Component::ParentDir => depth -= 1,
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return false,
        }
        if depth < 0 {
            return false;
        }
    }
    true
}

/// Reads the whole archive without writing anything: `Some(reason)` if it is damaged or incomplete, a download to
/// load again, `None` if it is intact or not a known archive type
///
/// # Arguments
/// * `archive_path` - &Path
///
/// # Returns
/// Option<String>
pub fn archive_damage(archive_path: &Path) -> Option<String> {
    let format = archive_format(archive_path)?;
    let file = match std::fs::File::open(archive_path) {
        Ok(file) => file,
        Err(e) => return Some(error_chain(&e)),
    };
    let result: Result<(), String> = match format {
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarXz => {
            let decoder = tar_reader(format, file);
            let mut archive = tar::Archive::new(decoder);
            (|| {
                for entry in archive.entries().map_err(|e| error_chain(&e))? {
                    let mut entry = entry.map_err(|e| error_chain(&e))?;
                    std::io::copy(&mut entry, &mut std::io::sink()).map_err(|e| error_chain(&e))?;
                }
                // The compressed stream must end properly too, a cut-off file can still hold whole tar entries
                let mut rest = archive.into_inner();
                std::io::copy(&mut rest, &mut std::io::sink()).map_err(|e| error_chain(&e))?;
                Ok(())
            })()
        }
        ArchiveFormat::Zip => (|| {
            let mut archive = zip::ZipArchive::new(file).map_err(|e| error_chain(&e))?;
            for index in 0..archive.len() {
                let mut entry = archive.by_index(index).map_err(|e| error_chain(&e))?;
                std::io::copy(&mut entry, &mut std::io::sink()).map_err(|e| error_chain(&e))?;
            }
            Ok(())
        })(),
    };
    result.err()
}
#[cfg(test)]
#[path = "../../tests/library/execution_test.rs"]
mod tests;
