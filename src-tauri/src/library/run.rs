use serde::{Deserialize, Serialize};
use crate::overlay::host::{
    wait_for_display_file, GamescopeDisplays, OverlayHost, OverlayLaunch, DISPLAY_WRAPPER_SCRIPT,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

use crate::library::config::{self, ConfigStore, ExecutorConfig, Scope};
use crate::library::execution::{
    fream_uuid_to_numid, BackgroundProcesses, ExecutionContext, ExecutionPlan, ExecutionRunner, LobbyPeerContext,
    PlanError, PlanErrorDetail, PlanField, StepPhase, StepType, LobbyRole};
use crate::multiplayer::virtual_lan::{LobbyContext, MultiplayerManager};
use crate::library::storage;
use crate::library::savegame::{self, SaveResolution, SaveSetup, SyncPhase};
use crate::streaming::game_audio::VirtualAudioSink;

/// Runtime as the server sends it, only the needed fields
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
struct BackendRuntimeEntity {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub version_tag: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default, rename = "mediaUUID")]
    pub media_uuid: Option<String>,
    #[serde(default)]
    pub archive_filename: Option<String>,
}

/// Runtime a launch still needs
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingRuntimeInfo {
    pub runtime_id: String,
    pub name: String,
    pub kind: String,
    pub version: String,
    pub download_url: Option<String>,
    pub archive_type: Option<String>,
}

/// Why a game cannot start
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "reason", rename_all = "camelCase")]
pub enum LaunchError {
    NotInstalled,
    AlreadyRunning,
    MissingExePath,
    MissingExecutor,
    #[serde(rename_all = "camelCase")]
    ExeNotFound { path: String },
    #[serde(rename_all = "camelCase")]
    RuntimeMissing {
        executor_id: String,
        missing_runtimes: Vec<MissingRuntimeInfo>,
    },
    #[serde(rename_all = "camelCase")]
    ExecutorBroken {
        executor_id: String,
        message: Option<String>,
    },
    /// A step of the executor's execution plan failed, unknown placeholder, missing program
    #[serde(rename_all = "camelCase")]
    PlanFailed {
        executor_id: String,
        executor_name: String,
        error: PlanError,
    },
    /// Saves differ locally and in the cloud and both changed since the last sync: the caller asks the player
    /// and launches again with `save_resolutions`, by entry name
    #[serde(rename_all = "camelCase")]
    SaveConflict { conflicts: Vec<crate::library::savegame::EntrySyncResult> },
    #[serde(rename_all = "camelCase")]
    Failed { message: String },
}

impl std::fmt::Display for LaunchError {
    /// Readable text of the error
    ///
    /// # Arguments
    /// * `f` - formatter
    ///
    /// # Returns
    /// fmt::Result
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LaunchError::NotInstalled => write!(f, "game is not installed"),
            LaunchError::AlreadyRunning => write!(f, "game is already running"),
            LaunchError::MissingExePath => write!(f, "no executable configured"),
            LaunchError::MissingExecutor => write!(f, "no executor selected"),
            LaunchError::ExeNotFound { path } => write!(f, "executable not found: {}", path),
            LaunchError::RuntimeMissing { executor_id, missing_runtimes } => {
                let ids: Vec<&str> = missing_runtimes.iter().map(|r| r.runtime_id.as_str()).collect();
                write!(f, "executor {} needs runtimes that are not installed: {}", executor_id, ids.join(", "))
            }
            LaunchError::ExecutorBroken { executor_id, message } => {
                write!(f, "executor {} is broken: {}", executor_id, message.as_deref().unwrap_or("-"))
            }
            LaunchError::PlanFailed { executor_id, executor_name, error } => {
                write!(f, "execution plan of executor '{}' ({}): {}", executor_name, executor_id, error)
            }
            LaunchError::SaveConflict { conflicts } => {
                let names: Vec<&str> = conflicts.iter().map(|c| c.entry.name.as_str()).collect();
                write!(f, "saves in conflict: {}", names.join(", "))
            }
            LaunchError::Failed { message } => write!(f, "{}", message),
        }
    }
}

impl LaunchError {
    /// Helper Method: Failed with a message
    ///
    /// # Arguments
    /// * `error` - cause
    ///
    /// # Returns
    /// LaunchError::Failed
    fn failed<E: std::fmt::Display>(error: E) -> Self {
        LaunchError::Failed {
            message: error.to_string(),
        }
    }
}

/// Started game for the UI
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchInfo {
    pub game_id: String,
    pub pid: u32,
    pub executor_id: Option<String>,
    pub prefix_created: bool,
}

/// Whether a game can start and what is missing
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Readiness {
    pub ready: bool,
    pub running: bool,
    pub issue: Option<LaunchError>,
}

/// Running game with its kill switch and plan
struct RunningGameEntry {
    kill_tx: Option<oneshot::Sender<()>>,
    server_url: String,
    jwt: String,
    execution_plan: ExecutionPlan,
    execution_context: ExecutionContext,
    /// Set when the game runs for Remote Play inside a headless gamescope
    headless: Option<HeadlessGame>,
    /// Keeps the screensaver, screen lock and idle suspend away until the entry is removed
    _idle_inhibit: crate::system::idle_inhibit::IdleInhibit,
}

/// A game running inside a headless gamescope, Remote Play: invisible on the host, its picture is the
/// gamescope PipeWire video node and its sound goes to its own virtual audio output
#[derive(Clone, Debug)]
pub struct HeadlessGame {
    /// gamescope's PipeWire video stream, frames in exactly `size`
    pub node_id: u32,
    pub size: (u32, u32),
    /// Frame rate it renders at, 0 = unlimited
    pub max_fps: u32,
    pub audio: Arc<VirtualAudioSink>,
    /// gamescope's emulated-input, libei socket: keyboard/mouse go only into this gamescope
    pub ei_socket: Option<PathBuf>,
    /// gamescope's Xwayland display, e.g. `:2`, where the game's windows live
    pub x_display: Option<String>,
}

/// Running games of the app
#[derive(Default)]
pub struct RunManager {
    running: Mutex<HashMap<String, RunningGameEntry>>,
}

impl RunManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Helper Method: Game runs
    ///
    /// # Arguments
    /// * `game_id` - id of the game
    ///
    /// # Returns
    /// true if running
    fn is_running(&self, game_id: &str) -> bool {
        self.running.lock().unwrap().contains_key(game_id)
    }

    /// The headless gamescope of a game started for Remote Play, `None`: not running, or running normally
    ///
    /// # Arguments
    /// * `game_id` - &str
    ///
    /// # Returns
    /// Option<HeadlessGame>
    pub fn headless_game(&self, game_id: &str) -> Option<HeadlessGame> {
        self.running.lock().unwrap().get(game_id).and_then(|e| e.headless.clone())
    }

    /// Plans and contexts of the running games
    ///
    /// # Returns
    /// Game id, owning game, executor, plan and context per game
    pub fn active_executions(
        &self,
    ) -> Vec<(String, String, String, ExecutionPlan, ExecutionContext)> {
        self.running
            .lock()
            .unwrap()
            .iter()
            .map(|(id, entry)| {
                (
                    id.clone(),
                    entry.server_url.clone(),
                    entry.jwt.clone(),
                    entry.execution_plan.clone(),
                    entry.execution_context.clone(),
                )
            })
            .collect()
    }
}

/// A prefix counts as set up once it has content: ON_GAME_INSTALL ran for it, the first start skips it then. A
/// failed ON_GAME_INSTALL removes the prefix again so the next start repeats it
///
/// # Arguments
/// * `dir` - &Path prefix folder
///
/// # Returns
/// bool
pub(crate) fn prefix_is_set_up(dir: &Path) -> bool {
    dir.join("pfx").join("system.reg").exists() || dir_has_content(dir)
}

/// Helper Method: Folder exists and is not empty
///
/// # Arguments
/// * `path` - path
///
/// # Returns
/// true if it has entries
fn dir_has_content(path: &Path) -> bool {
    fs::read_dir(path)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

/// Ends the plan's background programs when dropped, launch failed, unless they were taken for the game's watcher
struct BackgroundGuard(Option<BackgroundProcesses>);

impl Drop for BackgroundGuard {
    /// Ends the background programs unless taken
    fn drop(&mut self) {
        if let Some(bg) = self.0.take() {
            bg.stop();
        }
    }
}

/// Helper Method: Puts the connected lobby into `ctx`: virtual LAN, peers, and who hosts it, `{LOBBY_NAME}`, `{LOBBY_HOST_IP}`,
/// `RunOn`. The host is the lobby's creator, `hostId` of `/api/multiplayer/networks`
///
/// # Arguments
/// * `ctx` - &mut ExecutionContext
/// * `lobby` - &LobbyContext
/// * `server_url` - &str
/// * `jwt` - &str
/// * `user_id` - &str
async fn apply_lobby_context(ctx: &mut ExecutionContext, lobby: &LobbyContext, server_url: &str, jwt: &str, user_id: &str) {
    ctx.virtual_ip = lobby.virtual_ip.clone();
    ctx.virtual_broadcast = lobby.broadcast.clone();
    ctx.lobby_peers = build_lobby_peers_context(server_url, jwt, &lobby.peers).await;
    ctx.lobby_role = LobbyRole::None;
    ctx.lobby_name = None;
    ctx.lobby_host_ip = None;
    let (Some(network_id), Some(own_ip)) = (lobby.network_id.as_deref(), lobby.virtual_ip.as_deref()) else {
        return;
    };
    let info = fetch_lobby_info(server_url, jwt, network_id).await;
    let host_id = info.as_ref().map(|(_, host)| host.clone());
    let is_host = host_id.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(user_id));
    ctx.lobby_role = if is_host { LobbyRole::Host } else { LobbyRole::Guest };
    ctx.lobby_name = info.map(|(name, _)| name);
    ctx.lobby_host_ip = if is_host {
        Some(own_ip.to_string())
    } else {
        host_id.and_then(|h| lobby.peers.iter().find(|(id, _)| id.eq_ignore_ascii_case(&h)).map(|(_, ip)| ip.clone()))
    };
    println!(
        "[RunManager] lobby {} ({:?}): {:?}, host address {:?}",
        network_id, ctx.lobby_name, ctx.lobby_role, ctx.lobby_host_ip
    );
}

/// Helper Method: Name and host, user id of lobby `network_id`.
///
/// # Arguments
/// * `server_url` - &str
/// * `jwt` - &str
/// * `network_id` - &str
///
/// # Returns
/// Option<(String, String)>
async fn fetch_lobby_info(server_url: &str, jwt: &str, network_id: &str) -> Option<(String, String)> {
    let url = format!("{}/api/multiplayer/networks", server_url.trim_end_matches('/'));
    let res = reqwest::Client::new()
        .get(&url)
        .header("Authorization", format!("Bearer {}", jwt.trim_matches('"')))
        .timeout(Duration::from_millis(3000))
        .send()
        .await
        .ok()?;
    let networks: Vec<serde_json::Value> = res.error_for_status().ok()?.json().await.ok()?;
    let network = networks.iter().find(|n| n.get("id").and_then(|v| v.as_str()) == Some(network_id))?;
    let text = |key: &str| network.get(key).and_then(|v| v.as_str()).map(str::to_string);
    Some((text("name").unwrap_or_default(), text("hostId")?))
}

/// Helper Method: Names and addresses of the lobby members for the plan
///
/// # Arguments
/// * `server_url` - server
/// * `jwt` - JWT of the user
/// * `raw_peers` - user id and virtual IP per member
///
/// # Returns
/// Context per member
async fn build_lobby_peers_context(
    server_url: &str,
    jwt: &str,
    raw_peers: &[(String, String)],
) -> Vec<LobbyPeerContext> {
    let mut out = Vec::with_capacity(raw_peers.len());
    for (peer_uid, peer_ip) in raw_peers {
        let name = resolve_fream_username(server_url, peer_uid, jwt).await;
        let numid = fream_uuid_to_numid(peer_uid).to_string();
        out.push(LobbyPeerContext {
            uuid: peer_uid.clone(),
            numid,
            name,
            ip: peer_ip.clone(),
        });
    }
    out
}

/// Called by `MultiplayerManager` whenever Virtual LAN peers join, leave, or change IPs
/// Triggers `StepPhase::OnMultiplayerLobbyChange` for all currently running games
///
/// # Arguments
/// * `app` - &AppHandle
pub async fn notify_multiplayer_lobby_changed(app: &AppHandle) {
    let Some(run_manager) = app.try_state::<RunManager>() else {
        return;
    };
    let active_list = run_manager.active_executions();
    if active_list.is_empty() {
        return;
    }

    let lobby = match app.try_state::<MultiplayerManager>() {
        Some(mp) => mp.get_active_lobby_context().await,
        None => Default::default(),
    };
    println!(
        "[RunManager] lobby changed ({} peer(s), own address {:?}): OnMultiplayerLobbyChange for {} running game(s)",
        lobby.peers.len(),
        lobby.virtual_ip,
        active_list.len()
    );

    for (game_id, server_url, jwt, plan, mut ctx) in active_list {
        let user_id = ctx.user_id.clone().unwrap_or_default();
        apply_lobby_context(&mut ctx, &lobby, &server_url, &jwt, &user_id).await;

        if let Err(err) =
            ExecutionRunner::run_phase(StepPhase::OnMultiplayerLobbyChange, &plan, &ctx).await
        {
            eprintln!(
                "[RunManager WARNING] OnMultiplayerLobbyChange failed for running game {}: {}",
                game_id, err
            );
        }
    }
}

/// Helper Method: Username of a user, user id if the server does not answer
///
/// # Arguments
/// * `server_url` - server
/// * `user_id` - user
/// * `jwt` - JWT of the user
///
/// # Returns
/// Username
async fn resolve_fream_username(server_url: &str, user_id: &str, jwt: &str) -> String {
    let clean_url = server_url.trim_end_matches('/');
    let url = format!("{}/api/user/name?userUUID={}", clean_url, user_id);
    if let Ok(res) = reqwest::Client::new()
        .get(&url)
        .header("Authorization", format!("Bearer {}", jwt.trim_matches('"')))
        .timeout(Duration::from_millis(2000))
        .send()
        .await
    {
        if res.status().is_success() {
            if let Ok(text) = res.text().await {
                let trimmed = text.trim().trim_matches('"').to_string();
                if !trimmed.is_empty()
                    && trimmed != "Not found"
                    && !trimmed.contains("(User not found)")
                {
                    return trimmed;
                }
            }
        }
    }
    format!("Player_{}", &user_id.chars().take(6).collect::<String>())
}

const NET_ISOLATE_C_SOURCE: &str = r#"
#define _GNU_SOURCE
#include <dlfcn.h>
#include <sys/types.h>
#include <sys/socket.h>
#include <ifaddrs.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <string.h>
#include <stdlib.h>

static int (*real_getifaddrs)(struct ifaddrs **ifap) = NULL;
static int (*real_bind)(int sockfd, const struct sockaddr *addr, socklen_t addrlen) = NULL;
static int (*real_getsockname)(int sockfd, struct sockaddr *addr, socklen_t *addrlen) = NULL;

/* Lobby subnet (FREAM_VIRTUAL_SUBNET = "a.b.c.d/n"): addresses inside it are already virtual and stay as they are. */
static int in_virtual_subnet(uint32_t ip_host) {
    const char *subnet = getenv("FREAM_VIRTUAL_SUBNET");
    if (!subnet || !*subnet) return 0;
    char buf[32];
    strncpy(buf, subnet, sizeof(buf) - 1);
    buf[sizeof(buf) - 1] = 0;
    char *slash = strchr(buf, '/');
    if (!slash) return 0;
    *slash = 0;
    int prefix = atoi(slash + 1);
    struct in_addr net;
    if (prefix < 0 || prefix > 32 || inet_pton(AF_INET, buf, &net) != 1) return 0;
    uint32_t mask = prefix == 0 ? 0 : 0xFFFFFFFFu << (32 - prefix);
    return (ip_host & mask) == (ntohl(net.s_addr) & mask);
}

int getifaddrs(struct ifaddrs **ifap) {
    if (!real_getifaddrs) real_getifaddrs = dlsym(RTLD_NEXT, "getifaddrs");
    int res = real_getifaddrs(ifap);
    if (res != 0 || !ifap || !*ifap) return res;

    const char *keep_iface = getenv("FREAM_ISOLATE_IFACE");
    if (!keep_iface || !*keep_iface) keep_iface = "fream0";

    struct ifaddrs *curr = *ifap;
    while (curr) {
        int keep = 0;
        if (curr->ifa_name) {
            if (strcmp(curr->ifa_name, "lo") == 0 || strcmp(curr->ifa_name, keep_iface) == 0) {
                keep = 1;
            }
        }
        if (!keep && curr->ifa_addr && curr->ifa_addr->sa_family == AF_INET) {
            struct sockaddr_in *sin = (struct sockaddr_in *)curr->ifa_addr;
            const char *vip = getenv("FREAM_VIRTUAL_IP");
            if (vip && *vip) {
                inet_pton(AF_INET, vip, &sin->sin_addr);
                const char *vbcast = getenv("FREAM_VIRTUAL_BCAST");
                if (vbcast && *vbcast && curr->ifa_broadaddr && curr->ifa_broadaddr->sa_family == AF_INET) {
                    struct sockaddr_in *bcast = (struct sockaddr_in *)curr->ifa_broadaddr;
                    inet_pton(AF_INET, vbcast, &bcast->sin_addr);
                }
            }
        }
        curr = curr->ifa_next;
    }
    return 0;
}

int bind(int sockfd, const struct sockaddr *addr, socklen_t addrlen) {
    if (!real_bind) real_bind = dlsym(RTLD_NEXT, "bind");
    if (addr && addr->sa_family == AF_INET && addrlen >= sizeof(struct sockaddr_in)) {
        const char *vip = getenv("FREAM_VIRTUAL_IP");
        if (vip && *vip) {
            struct sockaddr_in copy;
            memcpy(&copy, addr, sizeof(struct sockaddr_in));
            uint32_t ip_host = ntohl(copy.sin_addr.s_addr);
            if (ip_host != INADDR_ANY && ip_host != INADDR_BROADCAST &&
                (ip_host >> 24) != 127 && !in_virtual_subnet(ip_host)) {
                inet_pton(AF_INET, vip, &copy.sin_addr);
                return real_bind(sockfd, (const struct sockaddr *)&copy, sizeof(struct sockaddr_in));
            }
        }
    }
    return real_bind(sockfd, addr, addrlen);
}

int getsockname(int sockfd, struct sockaddr *addr, socklen_t *addrlen) {
    if (!real_getsockname) real_getsockname = dlsym(RTLD_NEXT, "getsockname");
    int r = real_getsockname(sockfd, addr, addrlen);
    if (r == 0 && addr && addr->sa_family == AF_INET && addrlen && *addrlen >= sizeof(struct sockaddr_in)) {
        const char *vip = getenv("FREAM_VIRTUAL_IP");
        if (vip && *vip) {
            struct sockaddr_in *sin = (struct sockaddr_in *)addr;
            uint32_t ip_host = ntohl(sin->sin_addr.s_addr);
            if (ip_host != INADDR_ANY && (ip_host >> 24) != 127 && !in_virtual_subnet(ip_host)) {
                inet_pton(AF_INET, vip, &sin->sin_addr);
            }
        }
    }
    return r;
}
"#;

/// Helper Method: `virtual_lan` = our address in the active lobby and the lobby's subnet, `None` when not in a lobby, then the
/// game's view of the network is not rewritten
///
/// # Arguments
/// * `exe_dir` - &Path
/// * `game_dir` - &Path
/// * `virtual_lan` - Option<(&str, crate::multiplayer::net_config::Ipv4Net)>
///
/// # Returns
/// Vec<(String, String)>
fn prepare_network_isolation(
    exe_dir: &Path,
    game_dir: &Path,
    virtual_lan: Option<(&str, crate::multiplayer::net_config::Ipv4Net)>,
) -> Vec<(String, String)> {
    let mut envs = Vec::new();
    envs.push(("FREAM_ISOLATE_IFACE".to_string(), "fream0".to_string()));
    let Some((vip, subnet)) = virtual_lan else {
        return envs;
    };
    envs.push(("FREAM_VIRTUAL_IP".to_string(), vip.to_string()));
    envs.push(("FREAM_VIRTUAL_SUBNET".to_string(), subnet.to_string()));
    envs.push(("FREAM_VIRTUAL_BCAST".to_string(), subnet.broadcast().to_string()));

    for dir in [exe_dir, game_dir] {
        let server_cfg = dir.join("server.cfg");
        if server_cfg.is_file() {
            if let Ok(content) = fs::read_to_string(&server_cfg) {
                let mut lines: Vec<String> = content
                    .lines()
                    .filter(|l| {
                        let trimmed = l.trim();
                        !trimmed.starts_with("ADDR=") && !trimmed.starts_with("TRUST=")
                    })
                    .map(String::from)
                    .collect();

                lines.push(format!("ADDR={}", vip));
                lines.push("TRUST=255.255.255.255".to_string());
                let new_content = lines.join("\r\n") + "\r\n";
                let _ = fs::write(&server_cfg, new_content);
            }
        }
    }

    // Versioned file name: an older build of the shim, e.g. with the fixed 10.0.0.x subnet is never reused
    let c_path = PathBuf::from("/tmp/fream_net_isolate_v2.c");
    let so_path = PathBuf::from("/tmp/fream_net_isolate_v2.so");

    if !so_path.exists() {
        if fs::write(&c_path, NET_ISOLATE_C_SOURCE).is_ok() {
            let _ = crate::system::host_env::command("gcc")
                .args([
                    "-shared",
                    "-fPIC",
                    "-O2",
                    c_path.to_str().unwrap_or_default(),
                    "-o",
                    so_path.to_str().unwrap_or_default(),
                    "-ldl",
                ])
                .status();
        }
    }

    if so_path.exists() {
        envs.push((
            "LD_PRELOAD".to_string(),
            so_path.to_string_lossy().into_owned(),
        ));
    }

    envs
}

/// Helper Method: Tells the server that a game started or stopped
///
/// # Arguments
/// * `server_url` - server
/// * `jwt` - JWT of the user
/// * `action` - start or stop
/// * `owning_game_id` - id of the owned game
async fn send_gaming_status(server_url: &str, jwt: &str, action: &str, owning_game_id: &str) {
    let url = format!(
        "{}/api/profile/gaming/{}/{}",
        server_url.trim_end_matches('/'),
        action,
        owning_game_id
    );
    let client = reqwest::Client::new();
    let _ = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", jwt))
        .send()
        .await;
}

/// File extension the downloaded runtime keeps, `{DOWNLOADED_ENTITY_n}` = `<task id><extension>`: known archives with
/// their full extension, `.tar.gz`, any other file with its own, an uploaded firmware such as `PS3UPDAT.PUP` stays
/// `.PUP`, none without one. Archives from release sources always have a name
///
/// # Arguments
/// * `archive_filename` - Option<&str>
///
/// # Returns
/// String
pub(crate) fn detect_archive_type(archive_filename: Option<&str>) -> String {
    let Some(name) = archive_filename.map(str::trim).filter(|n| !n.is_empty()) else {
        return ".tar.gz".to_string();
    };
    let lower = name.to_lowercase();
    for (suffix, kept) in [
        (".tar.gz", ".tar.gz"),
        (".tgz", ".tar.gz"),
        (".tar.xz", ".tar.xz"),
        (".tar.zst", ".tar.zst"),
        (".tar.bz2", ".tar.bz2"),
        (".appimage", ".AppImage"),
    ] {
        if lower.ends_with(suffix) {
            return kept.to_string();
        }
    }
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match file.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < file.len() => file[dot..].to_string(),
        _ => String::new(),
    }
}

/// Helper Method: Download information, name, URL, archive type of runtimes that are not installed, from the server's list
///
/// # Arguments
/// * `scope` - &Scope
/// * `jwt` - Option<&str>
/// * `missing_runtime_ids` - Vec<String>
///
/// # Returns
/// Vec<MissingRuntimeInfo>
async fn describe_missing_runtimes(
    scope: &Scope,
    jwt: Option<&str>,
    missing_runtime_ids: Vec<String>,
) -> Vec<MissingRuntimeInfo> {
    let server_runtimes = fetch_installed_runtimes_from_server(&scope.server_url, jwt).await;
    let mut missing_runtimes = Vec::new();

    for r_id in missing_runtime_ids {
        if let Some(matched) = server_runtimes
            .iter()
            .find(|r| r.id.eq_ignore_ascii_case(&r_id))
        {
            let kind = matched
                .category
                .clone()
                .unwrap_or_else(|| "proton".to_string())
                .to_lowercase();
            let name = matched
                .name
                .clone()
                .unwrap_or_else(|| matched.version_tag.clone());
            let download_url = matched.media_uuid.as_ref().map(|media_id| {
                format!(
                    "{}/api/media/{}?token={}",
                    scope.server_url.trim_end_matches('/'),
                    media_id,
                    jwt.unwrap_or_default().trim_matches('"')
                )
            });
            let archive_type = Some(detect_archive_type(matched.archive_filename.as_deref()));

            missing_runtimes.push(MissingRuntimeInfo {
                runtime_id: r_id,
                name,
                kind,
                version: matched.version_tag.clone(),
                download_url,
                archive_type,
            });
        } else {
            missing_runtimes.push(MissingRuntimeInfo {
                runtime_id: r_id.clone(),
                name: r_id.clone(),
                kind: "proton".to_string(),
                version: r_id,
                download_url: None,
                archive_type: None,
            });
        }
    }
    missing_runtimes
}

/// Runtimes of an executor that are not installed yet, with what is needed to download them, the executor
/// page downloads runtimes through this, the executor's ON_RUNTIME_INSTALL steps then set them up
///
/// # Arguments
/// * `app` - AppHandle
/// * `base_path` - String
/// * `server_url` - String
/// * `user_id` - String
/// * `executor_id` - String
/// * `jwt` - String
///
/// # Returns
/// Result<Vec<MissingRuntimeInfo>, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn executor_missing_runtimes(
    app: AppHandle,
    base_path: String,
    server_url: String,
    user_id: String,
    executor_id: String,
    jwt: String,
) -> Result<Vec<MissingRuntimeInfo>, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let store = app.state::<ConfigStore>();
    let exec_cfg = store
        .executor_config(&scope, executor_id.trim())
        .ok_or_else(|| format!("Executor {} not found in local store", executor_id))?;
    let missing = store.runtimes_to_set_up(&scope, executor_id.trim(), &exec_cfg);
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    let clean_jwt = jwt.trim_matches('"');
    Ok(describe_missing_runtimes(&scope, Some(clean_jwt), missing).await)
}

/// Helper Method: Runtimes the server has installed
///
/// # Arguments
/// * `server_url` - server
/// * `jwt` - JWT, None without login
///
/// # Returns
/// List of runtimes, empty on errors
async fn fetch_installed_runtimes_from_server(
    server_url: &str,
    jwt: Option<&str>,
) -> Vec<BackendRuntimeEntity> {
    let Some(token) = jwt else {
        return Vec::new();
    };
    let url = format!("{}/api/gm/runtimes/installed", server_url.trim_end_matches('/'));
    let Ok(res) = reqwest::Client::new()
        .get(&url)
        .header("Authorization", format!("Bearer {}", token.trim_matches('"')))
        .send()
        .await
    else {
        return Vec::new();
    };

    if !res.status().is_success() {
        return Vec::new();
    }

    res.json::<Vec<BackendRuntimeEntity>>().await.unwrap_or_default()
}

/// Executor with plan from the server
///
/// # Arguments
/// * `server_url` - server
/// * `jwt` - JWT, None without login
/// * `executor_id` - id of the executor
///
/// # Returns
/// ExecutorConfig, None on errors
pub async fn fetch_executor_from_server(
    server_url: &str,
    jwt: Option<&str>,
    executor_id: &str,
) -> Option<ExecutorConfig> {
    let token = jwt?.trim_matches('"');
    let clean_base = server_url.trim_end_matches('/');

    let direct_url = format!("{}/api/gm/executor/{}", clean_base, executor_id);
    if let Ok(res) = reqwest::Client::new()
        .get(&direct_url)
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
    {
        if res.status().is_success() {
            if let Ok(mut exec) = res.json::<ExecutorConfig>().await {
                if exec.id.trim().is_empty() {
                    exec.id = executor_id.to_string();
                }
                return Some(exec);
            }
        }
    }

    let all_url = format!("{}/api/gm/executors", clean_base);
    let res = reqwest::Client::new()
        .get(&all_url)
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .ok()?;

    if !res.status().is_success() {
        return None;
    }

    let mut map = res.json::<HashMap<String, ExecutorConfig>>().await.ok()?;
    let mut exec = map.remove(executor_id)?;
    if exec.id.trim().is_empty() {
        exec.id = executor_id.to_string();
    }
    Some(exec)
}

/// Everything a launch needs, executor, plan, paths and context
struct PreparedExecution {
    executor_id: String,
    executor_name: String,
    is_native: bool,
    prefix_created: bool,
    isolate_network: bool,
    execution_plan: ExecutionPlan,
    execution_context: ExecutionContext,
    exe_dir: PathBuf,
    game_root: PathBuf,
}

/// Helper Method: Resolves executor, runtimes, paths and context of a game
///
/// # Arguments
/// * `store` - config store
/// * `scope` - storage scope
/// * `game_id` - id of the game
/// * `jwt` - JWT, None without login
///
/// # Returns
/// PreparedExecution
///
/// # Errors
/// LaunchError when something is missing
async fn prepare_execution(
    store: &ConfigStore,
    scope: &Scope,
    game_id: &str,
    jwt: Option<&str>,
) -> Result<PreparedExecution, LaunchError> {
    let config = store.game_config(scope, game_id);

    if !config.installed {
        return Err(LaunchError::NotInstalled);
    }

    let relative_exe = config
        .exe_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or(LaunchError::MissingExePath)?;

    let game_dir = scope.game_dir(game_id);
    let game_root = game_dir.canonicalize().map_err(|_| LaunchError::ExeNotFound {
        path: game_dir.to_string_lossy().into_owned(),
    })?;

    let clean_relative = relative_exe.trim_start_matches(|c| c == '/' || c == '\\');
    let candidate_exe = game_root.join(clean_relative);
    let exe = candidate_exe.canonicalize().map_err(|_| LaunchError::ExeNotFound {
        path: candidate_exe.to_string_lossy().into_owned(),
    })?;

    let exe_dir = exe.parent().unwrap_or(&game_root).to_path_buf();

    let executor_id = config
        .executor_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or(LaunchError::MissingExecutor)?
        .to_string();

    let mut exec_opt = store.executor_config(scope, &executor_id);
    if exec_opt.is_none() || exec_opt.as_ref().and_then(|e| e.execution_plan.as_ref()).is_none() {
        if let Some(fetched) = fetch_executor_from_server(&scope.server_url, jwt, &executor_id).await {
            let _ = store.upsert_executor(scope, fetched.clone());
            exec_opt = Some(fetched);
        }
    }

    let exec_cfg = exec_opt.ok_or_else(|| LaunchError::ExecutorBroken {
        executor_id: executor_id.clone(),
        message: Some("Executor not found".to_string()),
    })?;

    let is_native = exec_cfg.operator_type.eq_ignore_ascii_case("NativeOperator");

    // Not downloaded, or downloaded without this executor's ON_RUNTIME_INSTALL steps: downloaded again, they run then
    let missing_runtime_ids = store.runtimes_to_set_up(scope, &executor_id, &exec_cfg);
    let runtime_paths: Vec<PathBuf> = if is_native {
        Vec::new()
    } else {
        exec_cfg
            .runtime_ids
            .iter()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty())
            .map(|id| scope.runtime_dir(id))
            .collect()
    };

    if !missing_runtime_ids.is_empty() {
        let missing_runtimes = describe_missing_runtimes(scope, jwt, missing_runtime_ids).await;
        return Err(LaunchError::RuntimeMissing {
            executor_id,
            missing_runtimes,
        });
    }

    let execution_plan = exec_cfg.execution_plan.ok_or_else(|| LaunchError::ExecutorBroken {
        executor_id: executor_id.clone(),
        message: Some("Execution plan is missing on executor".to_string()),
    })?;

    // No prefix, native, or a plan without one: nothing to set up on the first start
    let prefix_path = if is_native { None } else { execution_plan.prefix_path(scope.prefix_dir(game_id, &executor_id)) };
    let prefix_existed = match &prefix_path {
        None => true,
        Some(dir) => prefix_is_set_up(dir),
    };

    let ctx = ExecutionContext {
        runtime_paths,
        downloaded_entities: HashMap::new(),
        game_dir: Some(game_root.clone()),
        game_exe: Some(exe),
        exe_dir: Some(exe_dir.clone()),
        prefix_path,
        launch_options: config.start_options,
        user_id: Some(scope.user_id.clone()),
        username: None,
        virtual_ip: None,
        virtual_broadcast: None,
        lobby_peers: Vec::new(),
        fream_bridge: None,
        lobby_role: LobbyRole::None,
        lobby_name: None,
        lobby_host_ip: None,
        user_avatar: None,
    };

    Ok(PreparedExecution {
        executor_id,
        executor_name: exec_cfg.name.clone(),
        is_native,
        prefix_created: prefix_existed,
        isolate_network: config.isolate_network,
        execution_plan,
        execution_context: ctx,
        exe_dir,
        game_root,
    })
}

/// Helper Method: Tells the UI how the saves of a game were synchronised, `save-sync-report`: game, phase, report
///
/// # Arguments
/// * `app` - &AppHandle
/// * `game_id` - &str
/// * `phase` - &str
/// * `report` - &savegame::SyncReport
fn emit_save_report(app: &AppHandle, game_id: &str, phase: &str, report: &savegame::SyncReport) {
    if report.entries.is_empty() {
        return;
    }
    let _ = app.emit(
        "save-sync-report",
        serde_json::json!({ "gameId": game_id, "phase": phase, "report": report }),
    );
}

/// Helper Method: Opens the log file of a game
///
/// # Arguments
/// * `scope` - storage scope
/// * `game_id` - id of the game
///
/// # Returns
/// File to write
///
/// # Errors
/// LaunchError when it cannot be created
fn open_log(scope: &Scope, game_id: &str) -> Result<std::fs::File, LaunchError> {
    let logs = storage::logs_dir(&scope.base_path, &scope.server_url, &scope.user_id);
    std::fs::create_dir_all(&logs).map_err(LaunchError::failed)?;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(storage::log_file(
            &scope.base_path,
            &scope.server_url,
            &scope.user_id,
            game_id,
        ))
        .map_err(LaunchError::failed)
}

/// Checks whether a game can start
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
/// * `jwt` - JWT of the user
/// * `store` - config store of the app
/// * `runner` - run manager of the app
///
/// # Returns
/// Readiness with what is missing
///
/// # Errors
/// Err when the store fails
#[tauri::command]
pub async fn check_game_readiness(
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    jwt: String,
    store: tauri::State<'_, ConfigStore>,
    runner: tauri::State<'_, RunManager>,
) -> Result<Readiness, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let running = runner.is_running(&game_id);
    let clean_jwt = jwt.trim_matches('"');

    match prepare_execution(&store, &scope, &game_id, Some(clean_jwt)).await {
        Ok(_) => Ok(Readiness {
            ready: true,
            running,
            issue: None,
        }),
        Err(issue) => Ok(Readiness {
            ready: false,
            running,
            issue: Some(issue),
        }),
    }
}

/// Terminates every process still belonging to the Wine prefix `prefix_dir` (matched via the process'
/// `STEAM_COMPAT_DATA_PATH` / `WINEPREFIX`). Needed because killing gamescope at the end of a Remote Play
/// session left orphaned Wine processes, `winedevice.exe` under a `gamescopereaper` running for hours,
/// attached to a display that no longer existed, the next launch in the same prefix then joined that dead
/// Wine session: Proton exited immediately, "Primary child shut down", gamescope closed and the session
/// ended. Returns how many processes were found. Blocking, waits up to ~1.5 s, use `spawn_blocking`.
///
/// # Arguments
/// * `prefix_dir` - &Path
///
/// # Returns
/// usize
pub fn kill_leftover_prefix_processes(prefix_dir: &Path) -> usize {
    let norm = |p: &str| p.trim_end_matches('/').to_string();
    let prefix = norm(&prefix_dir.to_string_lossy());
    if prefix.len() < 8 {
        return 0;
    }
    let own_pid = std::process::id();
    let mut pids: Vec<i32> = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
                continue;
            };
            if pid as u32 == own_pid {
                continue;
            }
            let Ok(environ) = std::fs::read(format!("/proc/{}/environ", pid)) else {
                continue;
            };
            let belongs = environ.split(|b| *b == 0).any(|kv| {
                let kv = String::from_utf8_lossy(kv);
                let Some((k, v)) = kv.split_once('=') else { return false };
                (k == "STEAM_COMPAT_DATA_PATH" || k == "WINEPREFIX") && {
                    let v = norm(v);
                    v == prefix || v.starts_with(&format!("{}/", prefix))
                }
            });
            if belongs {
                pids.push(pid);
            }
        }
    }
    if pids.is_empty() {
        return 0;
    }
    println!("[RunManager] Terminating {} leftover process(es) of prefix {}: {:?}", pids.len(), prefix, pids);
    for &pid in &pids {
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
    for _ in 0..15 {
        std::thread::sleep(Duration::from_millis(100));
        if pids.iter().all(|&pid| !Path::new(&format!("/proc/{}", pid)).exists()) {
            return pids.len();
        }
    }
    for &pid in &pids {
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
    pids.len()
}

/// What a process of a Wine prefix is, judged by its executable
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WineRole {
    /// `wineserver`: while it runs, the prefix's Wine session is alive
    Server,
    /// A Wine program, `wine`, `wine64`, `wine-preloader`, `wine64-preloader`: every `.exe` of the session
    Client,
    /// Anything else, Proton's Python script, gamescope, a shell
    Other,
}

/// Role of a program in a Wine session
///
/// # Arguments
/// * `exe_name` - program name
///
/// # Returns
/// WineRole
pub fn wine_role(exe_name: &str) -> WineRole {
    match exe_name {
        "wineserver" => WineRole::Server,
        "wine" | "wine64" | "wine-preloader" | "wine64-preloader" => WineRole::Client,
        _ => WineRole::Other,
    }
}

/// Wine programs of `prefix_dir` whose wineserver is gone, `[]` while a wineserver of the prefix runs
///
/// Such a process can never do anything again, but it may also never exit: measured with LLBlaze (GE-Proton
/// 10-6, fsync): after the game quit, the whole session ended within 0.5 s except one `winedevice.exe`
/// (winebus.sys with its SDL/udev threads, waiting on fsync futexes that need no server), without a server
/// it ignores SIGTERM, Wine's handler needs the server, as a child of gamescopereaper it kept gamescope and
/// its empty window open, and Fream showed the game as running until "Stop".
///
/// # Arguments
/// * `prefix_dir` - &Path
///
/// # Returns
/// Vec<i32>
pub fn orphaned_wine_clients(prefix_dir: &Path) -> Vec<i32> {
    let norm = |p: &str| p.trim_end_matches('/').to_string();
    let prefix = norm(&prefix_dir.to_string_lossy());
    if prefix.len() < 8 {
        return Vec::new();
    }
    let mut clients = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else { return clients };
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        // Cheap filter first: only Wine executables are of interest, the environment is read only for those
        let Ok(exe) = std::fs::read_link(format!("/proc/{}/exe", pid)) else {
            continue;
        };
        let role = wine_role(exe.file_name().and_then(|n| n.to_str()).unwrap_or(""));
        if role == WineRole::Other {
            continue;
        }
        let Ok(environ) = std::fs::read(format!("/proc/{}/environ", pid)) else {
            continue;
        };
        let belongs = environ.split(|b| *b == 0).any(|kv| {
            let kv = String::from_utf8_lossy(kv);
            let Some((k, v)) = kv.split_once('=') else { return false };
            (k == "STEAM_COMPAT_DATA_PATH" || k == "WINEPREFIX") && {
                let v = norm(v);
                v == prefix || v.starts_with(&format!("{}/", prefix))
            }
        });
        if !belongs {
            continue;
        }
        if role == WineRole::Server {
            return Vec::new();
        }
        clients.push(pid);
    }
    clients
}

/// Helper Method: Runs while a Wine game runs: kills Wine programs of its prefix that outlived their wineserver (see
/// `orphaned_wine_clients`), so the game's process, gamescope / Proton can end. A process must be seen
/// orphaned twice in a row, ~2 s apart, so a short gap while Proton restarts its server is never hit
/// Never returns
///
/// # Arguments
/// * `prefix_dir` - PathBuf
/// * `game_id` - String
async fn reap_orphaned_wine_clients(prefix_dir: PathBuf, game_id: String) {
    let mut interval = tokio::time::interval(Duration::from_secs(2));
    let mut previous: Vec<i32> = Vec::new();
    loop {
        interval.tick().await;
        let dir = prefix_dir.clone();
        let current = tokio::task::spawn_blocking(move || orphaned_wine_clients(&dir)).await.unwrap_or_default();
        let confirmed: Vec<i32> = current.iter().copied().filter(|pid| previous.contains(pid)).collect();
        if !confirmed.is_empty() {
            println!(
                "[RunManager] game {}: wineserver ended, killing {} orphaned Wine process(es) {:?}",
                game_id,
                confirmed.len(),
                confirmed
            );
            for &pid in &confirmed {
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        previous = current;
    }
}

/// Starts a game, saves are synced first
///
/// # Arguments
/// * `app` - app handle
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
/// * `owning_game_id` - id of the owned game
/// * `jwt` - JWT of the user
/// * `extra_launch_args` - start options of the user
/// * `save_resolutions` - choice per save conflict
///
/// # Returns
/// LaunchInfo
///
/// # Errors
/// LaunchError when the game cannot start
#[tauri::command]
pub async fn launch_game(
    app: AppHandle,
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    owning_game_id: String,
    jwt: String,
    extra_launch_args: Option<String>,
    save_resolutions: Option<HashMap<String, SaveResolution>>,
) -> Result<LaunchInfo, LaunchError> {
    println!("[RunManager] launching game {}", game_id);
    let id = game_id.clone();
    let result = launch_game_inner(
        app, base_path, server_url, user_id, game_id, owning_game_id, jwt, extra_launch_args,
        save_resolutions.unwrap_or_default(),
    )
        .await;
    if let Err(error) = &result {
        // Plan errors were already logged in detail by the ExecutionRunner, this line ties them to the launch
        eprintln!("[RunManager ERROR] launch of game {} failed: {}", id, error);
    }
    result
}

/// Helper Method: Runs the start phases of the plan and watches the game
///
/// # Arguments
/// * `app` - app handle
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
/// * `owning_game_id` - id of the owned game
/// * `jwt` - JWT of the user
/// * `extra_launch_args` - start options of the user
/// * `save_resolutions` - choice per save conflict
///
/// # Returns
/// LaunchInfo
///
/// # Errors
/// LaunchError when the game cannot start
async fn launch_game_inner(
    app: AppHandle,
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    owning_game_id: String,
    jwt: String,
    extra_launch_args: Option<String>,
    save_resolutions: HashMap<String, SaveResolution>,
) -> Result<LaunchInfo, LaunchError> {
    let scope = Scope::new(&base_path, &server_url, &user_id);

    if app.state::<RunManager>().is_running(&game_id) {
        return Err(LaunchError::AlreadyRunning);
    }

    let log = open_log(&scope, &game_id)?;
    let mut prepared = {
        let store = app.state::<ConfigStore>();
        prepare_execution(&store, &scope, &game_id, Some(&jwt)).await?
    };

    // The game is not running, checked above, so anything still alive in its Wine prefix is a leftover of an
    // earlier run and would make this launch fail, see `kill_leftover_prefix_processes`
    if !prepared.is_native {
        if let Some(pfx) = prepared.execution_context.prefix_path.clone() {
            let _ = tokio::task::spawn_blocking(move || kill_leftover_prefix_processes(&pfx)).await;
        }
    }

    // Enrich ExecutionContext with live Fream Username & Virtual LAN Peers
    let mp_manager = app.state::<MultiplayerManager>();
    let lobby = mp_manager.get_active_lobby_context().await;
    let username = resolve_fream_username(&server_url, &user_id, &jwt).await;

    prepared.execution_context.username = Some(username);
    prepared.execution_context.user_avatar = Some(crate::library::user_avatar::prepare(&scope, &jwt).await);
    apply_lobby_context(&mut prepared.execution_context, &lobby, &server_url, &jwt, &user_id).await;
    // Game invites: the plan hands this to its emulator, `{FREAM_BRIDGE}`, see `multiplayer::game_bridge`
    prepared.execution_context.fream_bridge = app.state::<crate::multiplayer::game_bridge::GameBridge>().address(&game_id);

    let plan_failed = |error: PlanError| LaunchError::PlanFailed {
        executor_id: prepared.executor_id.clone(),
        executor_name: prepared.executor_name.clone(),
        error,
    };

    // 1. Run OnGameInstall if prefix did not exist yet
    if !prepared.is_native {
        if let Some(ref pfx_dir) = prepared.execution_context.prefix_path {
            std::fs::create_dir_all(pfx_dir).map_err(|e| {
                LaunchError::failed(format!("cannot create prefix {}: {}", pfx_dir.display(), e))
            })?;
        }
        if !prepared.prefix_created {
            if let Err(err) = ExecutionRunner::run_phase(
                StepPhase::OnGameInstall,
                &prepared.execution_plan,
                &prepared.execution_context,
            )
                .await
            {
                // The prefix did not exist before this run: remove the half set up one, otherwise the next
                // launch would think it is ready and skip OnGameInstall
                if let Some(ref pfx_dir) = prepared.execution_context.prefix_path {
                    eprintln!("[RunManager] OnGameInstall failed, removing incomplete prefix {}", pfx_dir.display());
                    let _ = std::fs::remove_dir_all(pfx_dir);
                }
                return Err(plan_failed(err));
            }
        }
    }

    // 2. Saves: after the prefix exists, before the plan's start steps (a download must not overwrite what they
    // prepare, e.g. per-session values in an emulator's config), a conflict goes back to the caller
    let save_setup = SaveSetup {
        plan: Some(prepared.execution_plan.clone()),
        ctx: prepared.execution_context.clone(),
        executor_id: Some(prepared.executor_id.clone()),
    };
    let save_report = {
        let store = app.state::<ConfigStore>();
        savegame::sync_game(&store, &scope, &game_id, &owning_game_id, &jwt, &save_setup, SyncPhase::BeforeStart,
            &save_resolutions, None).await
    };
    let conflicts: Vec<savegame::EntrySyncResult> = save_report.open_conflicts().into_iter().cloned().collect();
    if !conflicts.is_empty() {
        return Err(LaunchError::SaveConflict { conflicts });
    }
    emit_save_report(&app, &game_id, "beforeStart", &save_report);

    // 3. Run pre-launch steps in OnGameStart and extract final launch command
    let launch_cmd = ExecutionRunner::run_pre_launch_and_extract_launch_step(
        &prepared.execution_plan,
        &prepared.execution_context,
    )
        .await
        .map_err(plan_failed)?;
    // Programs of `background` steps end when the game ends, or now if the launch fails below
    let mut background_guard = BackgroundGuard(Some(launch_cmd.background.clone()));
    let launch_step_error = |detail: PlanErrorDetail| {
        let error = PlanError {
            phase: StepPhase::OnGameStart,
            step: Some(launch_cmd.step),
            step_type: Some(StepType::ExecuteCommand),
            field: PlanField::Command,
            env_var: None,
            template: launch_cmd.template.clone(),
            detail,
        };
        eprintln!("[RunManager ERROR] {}", error);
        plan_failed(error)
    };

    let mut parsed_args = ExecutionRunner::split_args(&launch_cmd.command_str);
    if parsed_args.is_empty() {
        return Err(LaunchError::MissingExePath);
    }

    let raw_binary = parsed_args.remove(0);
    let binary = PathBuf::from(raw_binary.trim_matches('"'));
    // A missing program would only fail at spawn with a bare "No such file or directory": say which file and which
    // step, inside a runtime it means the runtime installation is incomplete, e.g. its setup was interrupted, or the
    // runtime was downloaded without its executor's ON_RUNTIME_INSTALL steps
    if binary.is_absolute() && !binary.exists() {
        return Err(launch_step_error(ExecutionRunner::missing_program_detail(
            &binary,
            &prepared.execution_context.runtime_paths,
        )));
    }
    ExecutionRunner::ensure_executable(&binary);
    parsed_args.retain(|arg| !arg.trim().is_empty() && arg != "{LAUNCH_OPTIONS}");

    // Remote Play: the game runs inside a headless gamescope at the viewer's resolution and frame rate, see
    // `HeadlessGame`
    let remote_play_target = crate::streaming::remote_play::get_remote_play_target(&game_id).await;
    let remote_play_res = remote_play_target.map(|t| (t.width, t.height));
    if remote_play_res.is_some() && !crate::streaming::remote_play::is_gamescope_available() {
        return Err(LaunchError::failed("ERR_REMOTE_PLAY_GAMESCOPE_MISSING"));
    }
    if remote_play_res.is_none() {
        if let Some(ref extra) = extra_launch_args {
            parsed_args.extend(ExecutionRunner::split_args(extra));
        }
    }

    let mut working_dir = launch_cmd
        .working_directory
        .as_deref()
        .filter(|w| !w.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| prepared.exe_dir.clone());

    if !working_dir.is_dir() {
        working_dir = prepared.exe_dir.clone();
    }

    let mut env_vars = launch_cmd.env_vars;
    // Start options with `%command%`: variables and wrapper programs around the start command
    let start_options = crate::library::launch_options::LaunchOptions::parse(
        prepared.execution_context.launch_options.as_deref().unwrap_or_default(),
    );

    // Optional Virtual LAN Network Isolation, `fream0`
    if prepared.isolate_network {
        let lan_subnet = mp_manager.active_lan_subnet().await;
        let iso_envs = prepare_network_isolation(
            &prepared.exe_dir,
            &prepared.game_root,
            lobby.virtual_ip.as_deref().zip(lan_subnet),
        );
        for (k, v) in iso_envs {
            if k == "LD_PRELOAD" {
                if let Some(existing) = env_vars.get("LD_PRELOAD").cloned() {
                    if !existing.is_empty() {
                        env_vars.insert(k, format!("{}:{}", v, existing));
                        continue;
                    }
                }
            }
            env_vars.insert(k, v);
        }
    }

    // In-game overlay, Shift+Tab: the game runs inside gamescope, which composites the overlay over it
    // Not during Remote Play, the viewer has its own menu
    let overlay_launch = if remote_play_target.is_none() {
        app.state::<OverlayHost>().plan_launch(&app, &game_id)
    } else {
        None
    };

    // gamescope uses a US keymap unless told otherwise: the game and the overlay get the desktop's layout
    let keyboard_env = if remote_play_target.is_some() || matches!(overlay_launch, Some(OverlayLaunch::Nested { .. })) {
        let layout = tokio::task::spawn_blocking(crate::system::keyboard::host_keyboard_layout).await.ok().flatten();
        println!("[RunManager] launch_game({}): keyboard layout for gamescope: {:?}", game_id, layout);
        layout.map(|l| l.gamescope_env()).unwrap_or_default()
    } else {
        Vec::new()
    };

    start_options.apply_env(&mut env_vars);
    if !start_options.env.is_empty() || !start_options.wrapper.is_empty() {
        println!(
            "[RunManager] launch_game({}): start options: env {:?}, wrapper {:?}",
            game_id, start_options.env, start_options.wrapper
        );
    }
    // Inside gamescope too: `gamescope  -- [overlay wrapper] <wrapper> <start command>`.
    let (binary, parsed_args) = start_options.wrap(binary, parsed_args);

    let mut audio_sink: Option<Arc<VirtualAudioSink>> = None;
    let mut command = if let Some(target) = remote_play_target {
        let (rw, rh) = (target.width, target.height);
        // gamescope's frame rate: the viewer's limit, "unlimited" = as fast as anyone could display, 240 Hz
        let refresh = if target.max_fps == 0 { 240 } else { target.max_fps.clamp(24, 240) };
        rp_log!("[RP-DIAG] launch_game({}): headless gamescope {}x{} @ {} Hz", game_id, rw, rh, refresh);
        let tag = game_id.clone();
        let sink = tokio::task::spawn_blocking(move || VirtualAudioSink::create(&tag))
            .await
            .map_err(LaunchError::failed)?
            .map_err(|e| LaunchError::failed(format!("ERR_REMOTE_PLAY_AUDIO: {}", e)))?;
        let mut gs_cmd = crate::system::host_env::async_command("gamescope");
        // Never let the game reach the host's desktop: without the host's Wayland socket every client
        // (also native SDL/Wayland games) ends up in gamescope's own Xwayland
        gs_cmd.env_remove("WAYLAND_DISPLAY");
        // The viewer's controllers REPLACE the host's: the game may only use Fream's virtual pads (uinput,
        // XInput pad ids 045e:028e), physical host pads are grabbed via EVIOCGRAB, but Proton/SDL also read pads
        // through /dev/hidraw*, which bypasses the grab, and Fream can't chmod root-owned device nodes
        // These SDL hints are honoured by Proton's winebus, it runs SDL inside the game's Wine session
        gs_cmd.env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x045e/0x028e");
        gs_cmd.env("SDL_JOYSTICK_HIDAPI", "0");
        gs_cmd.envs(keyboard_env.iter().map(|(k, v)| (*k, v.as_str())));
        gs_cmd.args([
            "--backend",
            "headless",
            "-W",
            &rw.to_string(),
            "-H",
            &rh.to_string(),
            "-w",
            &rw.to_string(),
            "-h",
            &rh.to_string(),
            "-r",
            &refresh.to_string(),
            // Games that start WINDOWED, e.g. FIFA 18 opens a 1280x768 window would otherwise only fill part
            // of the picture: force every window to the full size, = the viewer's resolution
            "--force-windows-fullscreen",
            "--",
        ]);
        gs_cmd.arg(&binary);
        gs_cmd.args(&parsed_args);
        audio_sink = Some(Arc::new(sink));
        gs_cmd
    } else if let Some(OverlayLaunch::Nested { width, height, display_file }) = &overlay_launch {
        println!("[Overlay] launch_game({}): inside gamescope {}x{} (for the in-game overlay)", game_id, width, height);
        let mut gs_cmd = crate::system::host_env::async_command("gamescope");
        gs_cmd.envs(keyboard_env.iter().map(|(k, v)| (*k, v.as_str())));
        let (w, h) = (width.to_string(), height.to_string());
        // Full-screen gamescope window at the screen's size, the game renders at the same size, two Xwayland
        // servers: one for the overlay, one for the game, see `DISPLAY_WRAPPER_SCRIPT`
        gs_cmd.args(["-W", &w, "-H", &h, "-w", &w, "-h", &h, "-f", "--xwayland-count", "2", "--force-grab-cursor", "--"]);
        // FPS for the overlay: Fream's frame time layer, switched on for the GAME only, `env` after `--`:
        // gamescope itself is a Vulkan program and must not count its own frames
        if let Some(dir) = crate::system::vkfps::install() {
            gs_cmd.arg("env");
            gs_cmd.args(crate::system::vkfps::game_env(&dir).into_iter().map(|(k, v)| format!("{k}={v}")));
        }
        // Tell Fream gamescope's X display, for the overlay, then become the game
        gs_cmd.args(["sh", "-c", DISPLAY_WRAPPER_SCRIPT]);
        gs_cmd.arg(display_file);
        gs_cmd.arg(&binary);
        gs_cmd.args(&parsed_args);
        gs_cmd
    } else {
        let mut std_cmd = crate::system::host_env::async_command(&binary);
        std_cmd.args(&parsed_args);
        // Overlay in an existing gamescope, gaming mode of a handheld: the game gets the frame time layer directly
        if matches!(overlay_launch, Some(OverlayLaunch::ExistingGamescope { .. })) {
            if let Some(dir) = crate::system::vkfps::install() {
                std_cmd.envs(crate::system::vkfps::game_env(&dir));
            }
        }
        std_cmd
    };
    command.envs(&env_vars);
    if let Some(sink) = &audio_sink {
        // After the plan's own variables: the game's sound must go to its virtual output
        command.envs(sink.env());
    }

    // gamescope announces its PipeWire node on stderr: it is read here, and copied to the game log
    let mut child = command
        .current_dir(&working_dir)
        .stdout(Stdio::from(log.try_clone().map_err(LaunchError::failed)?))
        .stderr(if audio_sink.is_some() {
            Stdio::piped()
        } else {
            Stdio::from(log.try_clone().map_err(LaunchError::failed)?)
        })
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound && audio_sink.is_none() {
                launch_step_error(PlanErrorDetail::ProgramNotFound { path: binary.to_string_lossy().into_owned() })
            } else {
                LaunchError::failed(e)
            }
        })?;

    let pid = child.id().unwrap_or_default();
    let headless = match (audio_sink, remote_play_target) {
        (Some(audio), Some(target)) => {
            let size = (target.width, target.height);
            let stderr = child.stderr.take().ok_or_else(|| LaunchError::failed("gamescope: no stderr"))?;
            let ready = tokio::select! {
                ready = wait_for_gamescope(stderr, log.try_clone().map_err(LaunchError::failed)?) => ready,
                _ = child.wait() => None,
            };
            let Some(GamescopeReady { node_id, display, x_display }) = ready else {
                let _ = child.start_kill();
                let _ = child.wait().await;
                rp_log!("[RP-DIAG] launch_game({}): headless gamescope announced no PipeWire stream", game_id);
                return Err(LaunchError::failed("ERR_REMOTE_PLAY_GAMESCOPE_FAILED"));
            };
            let ei_socket = display.and_then(|d| {
                std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join(format!("{}-ei", d)))
            });
            rp_log!(
                "[RP-DIAG] launch_game({}): headless gamescope pid={} node={} input={:?}",
                game_id, pid, node_id, ei_socket
            );
            Some(HeadlessGame { node_id, size, max_fps: target.max_fps, audio, ei_socket, x_display })
        }
        _ => None,
    };
    send_gaming_status(&server_url, &jwt, "start", &owning_game_id).await;

    let heartbeat_server_url = server_url.clone();
    let heartbeat_jwt = jwt.clone();
    let heartbeat_owning_id = owning_game_id.clone();
    let (stop_heartbeat_tx, mut stop_heartbeat_rx) = oneshot::channel::<()>();

    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(25));
        interval.tick().await;

        loop {
            tokio::select! {
                _ = interval.tick() => {
                    send_gaming_status(&heartbeat_server_url, &heartbeat_jwt, "start", &heartbeat_owning_id).await;
                }
                _ = &mut stop_heartbeat_rx => {
                    break;
                }
            }
        }
    });

    let (kill_tx, kill_rx) = oneshot::channel::<()>();

    app.state::<RunManager>()
        .running
        .lock()
        .unwrap()
        .insert(
            game_id.clone(),
            RunningGameEntry {
                kill_tx: Some(kill_tx),
                headless,
                server_url: server_url.clone(),
                jwt: jwt.clone(),
                execution_plan: prepared.execution_plan.clone(),
                execution_context: prepared.execution_context.clone(),
                _idle_inhibit: crate::system::idle_inhibit::inhibit("A game is running".to_string()),
            },
        );

    let _ = app.emit(
        "game-started",
        serde_json::json!({ "gameId": game_id, "pid": pid }),
    );

    if let Some(launch) = overlay_launch {
        let overlay_app = app.clone();
        let overlay_game = game_id.clone();
        tokio::task::spawn_blocking(move || {
            let displays = match launch {
                // gamescope draws overlays only from its server 0, Steam's in gaming mode: the overlay goes
                // there, the game stays on Fream's server
                OverlayLaunch::ExistingGamescope { display } => {
                    let root = crate::overlay::x11::gamescope_root_display(&display);
                    println!("[Overlay] existing gamescope: overlay on {}, game on {}", root, display);
                    let game = (root != display).then_some(display);
                    Some(GamescopeDisplays { overlay: root, game })
                }
                OverlayLaunch::Nested { display_file, .. } => wait_for_display_file(&display_file),
            };
            let Some(displays) = displays else {
                eprintln!("[Overlay] gamescope of {} reported no X display: no overlay", overlay_game);
                return;
            };
            // The game may already be gone again
            if !overlay_app.state::<RunManager>().running.lock().unwrap().contains_key(&overlay_game) {
                return;
            }
            if let Err(e) = overlay_app.state::<OverlayHost>().start_session(
                &overlay_app,
                &overlay_game,
                &displays.overlay,
                displays.game.as_deref(),
            ) {
                eprintln!("[Overlay] could not start the overlay of {}: {}", overlay_game, e);
            }
        });
    }

    let watcher_app = app.clone();
    let watcher_scope = scope.clone();
    let watcher_id = game_id.clone();
    let watcher_jwt = jwt.clone();
    let watcher_owning_id = owning_game_id.clone();
    let watcher_server_url = server_url.clone();
    let close_plan = prepared.execution_plan.clone();
    let watcher_prefix = if prepared.is_native { None } else { prepared.execution_context.prefix_path.clone() };
    let close_ctx = prepared.execution_context.clone();
    let background = background_guard.0.take().unwrap_or_default();

    tokio::spawn(async move {
        let started = Instant::now();

        // Wine games: orphaned Wine programs would keep the game's process alive forever, see
        // `orphaned_wine_clients`, killing them lets it end on its own
        let orphan_reaper = async {
            match watcher_prefix.clone() {
                Some(pfx) => reap_orphaned_wine_clients(pfx, watcher_id.clone()).await,
                None => std::future::pending::<()>().await,
            }
        };

        let exit_code = tokio::select! {
            status = child.wait() => status.ok().and_then(|status| status.code()),
            _ = kill_rx => {
                let _ = child.start_kill();
                child.wait().await.ok().and_then(|status| status.code())
            }
            _ = orphan_reaper => None,
        };

        let _ = stop_heartbeat_tx.send(());
        send_gaming_status(&watcher_server_url, &watcher_jwt, "stop", &watcher_owning_id).await;

        if let Err(err) =
            ExecutionRunner::run_phase(StepPhase::OnGameClose, &close_plan, &close_ctx).await
        {
            eprintln!("[RunManager WARNING] OnGameClose phase failed: {}", err);
        }

        let seconds = started.elapsed().as_secs();
        let store = watcher_app.state::<ConfigStore>();
        let _ = store.mutate(&watcher_scope, |config| {
            if let Some(game) = config.games.get_mut(&watcher_id) {
                game.last_played = Some(config::now_secs());
                game.playtime_seconds += seconds;
            }
        });

        // Game ended, or was stopped: make sure no Wine process of it survives, orphans kept running for hours after
        // Remote Play sessions and broke the next launch
        if let Some(pfx) = watcher_prefix.clone() {
            let _ = tokio::task::spawn_blocking(move || kill_leftover_prefix_processes(&pfx)).await;
        }

        background.stop();
        crate::overlay::host::on_game_ended(&watcher_app, &watcher_id);
        let entry = watcher_app.state::<RunManager>().running.lock().unwrap().remove(&watcher_id);
        // Removes the game's virtual audio output, runs pactl
        let _ = tokio::task::spawn_blocking(move || drop(entry)).await;

        let save_report = {
            let store = watcher_app.state::<ConfigStore>();
            savegame::sync_game(&store, &watcher_scope, &watcher_id, &watcher_owning_id, &watcher_jwt, &save_setup,
                SyncPhase::AfterEnd, &HashMap::new(), None).await
        };
        emit_save_report(&watcher_app, &watcher_id, "afterEnd", &save_report);

        let _ = watcher_app.emit(
            "game-exited",
            serde_json::json!({
                "gameId": watcher_id,
                "exitCode": exit_code,
                "playedSeconds": seconds,
            }),
        );

        crate::streaming::remote_play::notify_game_exited_for_remote_play(&watcher_app, &watcher_id).await;
    });

    Ok(LaunchInfo {
        game_id,
        pid,
        executor_id: Some(prepared.executor_id),
        prefix_created: prepared.prefix_created,
    })
}

/// Helper Method: Copies gamescope's stderr to the game log and returns the PipeWire node it announces
/// (`pipewire: stream available on node ID: <id>`) plus its Wayland display name (`Running compositor on
/// wayland display 'gamescope-N'`, announced before the node, names the libei socket `gamescope-N-ei`)
/// `None` if gamescope ends or takes longer than 20 s
///
/// # Arguments
/// * `stderr` - tokio::process::ChildStderr
/// * `log` - std::fs::File
///
/// # Returns
/// Option<GamescopeReady>
async fn wait_for_gamescope(stderr: tokio::process::ChildStderr, log: std::fs::File) -> Option<GamescopeReady> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let (tx, rx) = oneshot::channel::<GamescopeReady>();
    tokio::spawn(async move {
        let mut tx = Some(tx);
        let mut display: Option<String> = None;
        let mut x_display: Option<String> = None;
        let mut log = log;
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            use std::io::Write;
            let _ = writeln!(log, "{}", line);
            if tx.is_some() {
                if display.is_none() {
                    display = parse_gamescope_display(&line);
                }
                if x_display.is_none() {
                    x_display = parse_gamescope_xwayland(&line);
                }
                if let Some(node_id) = parse_gamescope_node(&line) {
                    let ready = GamescopeReady { node_id, display: display.clone(), x_display: x_display.clone() };
                    let _ = tx.take().map(|t| t.send(ready));
                }
            }
        }
    });
    tokio::time::timeout(Duration::from_secs(20), rx).await.ok()?.ok()
}

/// What a freshly started headless gamescope announced, all before its PipeWire node
struct GamescopeReady {
    node_id: u32,
    display: Option<String>,
    x_display: Option<String>,
}

/// Helper Method: Wayland display from a gamescope log line
///
/// # Arguments
/// * `line` - log line
///
/// # Returns
/// Display name, None if not in the line
fn parse_gamescope_display(line: &str) -> Option<String> {
    let rest = line.split("wayland display '").nth(1)?;
    let name = rest.split('\'').next()?;
    (!name.is_empty() && !name.contains('/')).then(|| name.to_string())
}

/// Helper Method: ` [xwayland/server.c:108] Starting Xwayland on :2` -> `:2`.
///
/// # Arguments
/// * `line` - &str
///
/// # Returns
/// Option<String>
fn parse_gamescope_xwayland(line: &str) -> Option<String> {
    let rest = line.split("Starting Xwayland on ").nth(1)?;
    let digits: String = rest.trim().strip_prefix(':')?.chars().take_while(|c| c.is_ascii_digit()).collect();
    (!digits.is_empty()).then(|| format!(":{}", digits))
}

/// Helper Method: PipeWire node from a gamescope log line
///
/// # Arguments
/// * `line` - log line
///
/// # Returns
/// Node id, None if not in the line
fn parse_gamescope_node(line: &str) -> Option<u32> {
    let rest = line.split("stream available on node ID:").nth(1)?;
    let digits: String = rest.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Ids of the running games
///
/// # Arguments
/// * `runner` - run manager of the app
///
/// # Returns
/// List of game ids
#[tauri::command]
pub fn running_games(runner: tauri::State<'_, RunManager>) -> Vec<String> {
    runner.running.lock().unwrap().keys().cloned().collect()
}

/// Stops a running game
///
/// # Arguments
/// * `game_id` - id of the game
/// * `runner` - run manager of the app
///
/// # Returns
/// Ok when told to stop
///
/// # Errors
/// Err when the game does not run
#[tauri::command]
pub fn stop_game(game_id: String, runner: tauri::State<'_, RunManager>) -> Result<(), String> {
    let mut running = runner.running.lock().unwrap();
    let Some(entry) = running.get_mut(&game_id) else {
        return Err(format!("{} is not running", game_id));
    };
    match entry.kill_tx.take() {
        Some(sender) => {
            let _ = sender.send(());
            Ok(())
        }
        None => Err(format!("{} is already stopping", game_id)),
    }
}

/// Runs an installer in the prefix of a game
///
/// # Arguments
/// * `app` - app handle
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `game_id` - id of the game
/// * `file_path` - installer
///
/// # Returns
/// Ok when it ended
///
/// # Errors
/// Err when the start fails
#[tauri::command]
pub async fn run_installer_in_prefix(
    app: AppHandle,
    base_path: String,
    server_url: String,
    user_id: String,
    game_id: String,
    file_path: String,
) -> Result<(), String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let store = app.state::<ConfigStore>();
    let config = store.game_config(&scope, &game_id);

    if !config.installed {
        return Err("Game is not installed".to_string());
    }

    let installer_path = PathBuf::from(&file_path);
    if !installer_path.exists() {
        return Err(format!("File does not exist: {}", file_path));
    }

    let executor_id = config
        .executor_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "No executor selected for this game".to_string())?;

    let exec_cfg = store
        .executor_config(&scope, executor_id)
        .ok_or_else(|| format!("Executor {} not found in local store", executor_id))?;

    let is_native = exec_cfg.operator_type.eq_ignore_ascii_case("NativeOperator");
    let runtime_paths = store.resolve_runtime_paths(&scope, &exec_cfg.runtime_ids);

    let not_ready = store.runtimes_to_set_up(&scope, executor_id, &exec_cfg);
    if !not_ready.is_empty() {
        return Err(format!("Runtimes not downloaded or not set up for this executor: {}", not_ready.join(", ")));
    }

    let execution_plan = exec_cfg
        .execution_plan
        .ok_or_else(|| format!("Execution plan missing for executor {}", exec_cfg.name))?;

    let game_dir = scope.game_dir(&game_id);
    let game_root = game_dir.canonicalize().unwrap_or(game_dir);
    let parent_dir = installer_path.parent().unwrap_or(&game_root).to_path_buf();
    let prefix_path = if is_native { None } else { execution_plan.prefix_path(scope.prefix_dir(&game_id, executor_id)) };
    let prefix_existed = match &prefix_path {
        None => true,
        Some(dir) => prefix_is_set_up(dir),
    };

    let ctx = ExecutionContext {
        runtime_paths,
        downloaded_entities: HashMap::new(),
        game_dir: Some(game_root),
        game_exe: Some(installer_path.clone()),
        exe_dir: Some(parent_dir.clone()),
        prefix_path: prefix_path.clone(),
        user_id: Some(user_id),
        ..Default::default()
    };

    if let Some(dir) = &prefix_path {
        let _ = std::fs::create_dir_all(dir);
        if !prefix_existed {
            ExecutionRunner::run_phase(StepPhase::OnGameInstall, &execution_plan, &ctx)
                .await
                .map_err(|e| e.to_string())?;
        }
    }

    let launch_cmd = ExecutionRunner::run_pre_launch_and_extract_launch_step(&execution_plan, &ctx)
        .await
        .map_err(|e| e.to_string())?;
    let mut background_guard = BackgroundGuard(Some(launch_cmd.background.clone()));
    let mut parsed_args = ExecutionRunner::split_args(&launch_cmd.command_str);
    if parsed_args.is_empty() {
        return Err("Failed to generate command line".to_string());
    }

    let raw_binary = parsed_args.remove(0);
    let binary = PathBuf::from(raw_binary.trim_matches('"'));
    ExecutionRunner::ensure_executable(&binary);
    parsed_args.retain(|arg| !arg.trim().is_empty() && arg != "{LAUNCH_OPTIONS}");

    let mut command = crate::system::host_env::async_command(&binary);
    command.args(&parsed_args);
    command.envs(&launch_cmd.env_vars);
    command.current_dir(&parent_dir);

    let background = background_guard.0.take().unwrap_or_default();
    tokio::spawn(async move {
        if let Ok(mut child) = command.spawn() {
            let _ = child.wait().await;
        }
        background.stop();
    });

    Ok(())
}
#[cfg(test)]
#[path = "../../tests/library/run_test.rs"]
mod tests;
