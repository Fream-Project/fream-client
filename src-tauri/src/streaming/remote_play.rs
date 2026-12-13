//! Remote Play, `streaming/remote_play.rs`
//!
//! Host: the game runs inside a HEADLESS gamescope at exactly the viewer's resolution, `library::run`,
//! [`crate::library::run::HeadlessGame`]: it never appears on the host's screen, the host can keep using the machine,
//! and the stream captures gamescope's own PipeWire video node, no portal, no dialog, no monitor changes, no
//! cropping, the game's sound goes to its own virtual audio output, which is streamed
//!
//! Flow, host: `start_remote_play_host`, P2P tunnel, Wi-Fi, virtual pads -> the frontend launches the game
//! (`launch_game` sees the registered resolution and starts the headless gamescope) -> `begin_remote_play_stream`
//! (capture + audio), attaching to a game that already runs headless, earlier session skips the launch

use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{mpsc, watch, RwLock};

use crate::multiplayer::call::{CallManager, CallTransport};
use crate::system::wifi_tuning::WifiLowLatencyGuard;
use crate::multiplayer::connection::{
    create_p2p_udp_socket, spawn_p2p_connection_tasks, PeerInfo, SignalingMessage,
};
use crate::input::ei_injector::EiInjector;
use crate::streaming::{
    build_stream_state_packet, start_capture_helper, CaptureHelper, CaptureSource, PeerInputMode, RemotePlayKbm,
    StreamConfig,
};

static GLOBAL_REMOTE_PLAY: OnceLock<RemotePlayManager> = OnceLock::new();

/// Checks if Valve's `gamescope` compositor is installed on the host Linux system
///
/// # Returns
/// bool
pub fn is_gamescope_available() -> bool {
    if Path::new("/usr/bin/gamescope").exists() || Path::new("/bin/gamescope").exists() {
        return true;
    }
    crate::system::host_env::command("which")
        .arg("gamescope")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Host: what is being streamed, set by `begin_remote_play_stream`
#[derive(Clone, Copy)]
struct HostCapture {
    /// gamescope's PipeWire video node
    node_id: u32,
    /// Its frame size, = the resolution the game renders at
    size: (u32, u32),
    /// Its frame rate, 0 = unlimited
    max_fps: u32,
}

/// Running remote play session
struct EphemeralRemotePlaySession {
    session_id: String,
    game_id: String,
    our_peer_id: String,
    is_host: bool,
    /// Host only: the viewer's resolution, the headless gamescope's size when the game is launched for this session
    /// `None` on the viewer, which never renders for anyone else
    target_size: Option<(u32, u32)>,
    /// Host: the viewer's device id
    viewer_id: String,
    /// Host: start bitrate requested by the viewer
    bitrate_kbps: u32,
    /// Host: max, frame rate requested by the viewer, 0 = unlimited, the headless gamescope renders at it
    max_fps: u32,
    /// Host: codec of the running pipeline, `jpeg` | `h264`, switchable live by the viewer. Before the stream
    /// starts: the codec the viewer asked for
    codec: &'static str,
    /// Host, H.264 only: constant-quality QP of the running pipeline, 0 = bitrate mode
    h264_qp: u32,
    /// Host: `Some` while streaming
    capture: Option<HostCapture>,
    stop_tx: watch::Sender<bool>,
    /// Wi-Fi BSSID lock + power save off for the session, both host and viewer
    _wifi: Option<WifiLowLatencyGuard>,
}

/// Remote play session of the app
#[derive(Default)]
pub struct RemotePlayManager {
    active: Arc<RwLock<Option<EphemeralRemotePlaySession>>>,
}

impl RemotePlayManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Manager of the app
    ///
    /// # Returns
    /// RemotePlayManager
    pub fn global() -> &'static RemotePlayManager {
        GLOBAL_REMOTE_PLAY.get_or_init(RemotePlayManager::new)
    }

    /// Ends the session, on the host the game keeps running in its headless gamescope, so the viewer can
    /// reconnect to it, "stream anyway", the host stops it from the library like any running game
    ///
    /// # Arguments
    /// * `call_mgr` - &CallManager
    /// * `app` - Option<&AppHandle>
    pub async fn stop_internal(&self, call_mgr: &CallManager, app: Option<&AppHandle>) {
        let prev = {
            let mut guard = self.active.write().await;
            guard.take()
        };

        if let Some(mut session) = prev {
            rp_log!("[RP-DIAG] session {} stopping (host={})", session.session_id, session.is_host);
            let stream_mgr = call_mgr.stream_manager();
            if session.is_host {
                let updated = {
                    let arc = stream_mgr.stream_config_arc();
                    let mut cfg = arc.lock().unwrap();
                    cfg.active = false;
                    cfg.clone()
                };
                stream_mgr.stop_stream_engine();
                stream_mgr.set_remote_play_pads(false);
                stream_mgr.set_remote_play_audio_source(None);
                stream_mgr.set_remote_play_kbm(RemotePlayKbm::Uinput);
                let pkt = build_stream_state_packet(&session.our_peer_id, &updated);
                stream_mgr.broadcast_packet(&pkt).await;
            }
            call_mgr.detach_session();
            let _ = session.stop_tx.send(true);
            if let Some(app_handle) = app {
                let _ = app_handle.emit("fream://remote-play-stopped", &session.game_id);
            }
            // Restoring Wi-Fi reconnects once, runs nmcli: off the async runtime, after the stream is down
            if let Some(wifi_guard) = session._wifi.take() {
                let _ = tokio::task::spawn_blocking(move || drop(wifi_guard)).await;
            }
            crate::streaming::log::end_session("stopped");
        }
    }
}

static CODEC_SWITCH_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Serializes capture restarts, codec switches, released on drop
struct PipelineChangeGuard;
impl PipelineChangeGuard {
    /// Helper Method: Takes the guard if free
    ///
    /// # Returns
    /// Guard, None if a change runs
    fn try_acquire() -> Option<Self> {
        (!CODEC_SWITCH_BUSY.swap(true, std::sync::atomic::Ordering::AcqRel)).then_some(Self)
    }
}
impl Drop for PipelineChangeGuard {
    /// Frees the guard
    fn drop(&mut self) {
        CODEC_SWITCH_BUSY.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Host: switches the running Remote Play stream to `codec` (and, for H.264, constant-quality `qp`, 0 = bitrate
/// mode), as requested live by the viewer, a new QP within QP mode is applied live, everything else restarts
/// the capture helper, game, controllers and P2P tunnel stay, the viewer detects the new codec from the frame
/// headers by itself, on failure the previous codec is started again
///
/// # Arguments
/// * `app` - AppHandle
/// * `codec` - &str
/// * `qp` - u32
pub async fn switch_host_codec(app: AppHandle, codec: &'static str, qp: u32) {
    let qp = if codec == "h264" { qp.min(51) } else { 0 };
    let Some(_busy) = PipelineChangeGuard::try_acquire() else {
        rp_log!("[RP-DIAG] HOST: pipeline change already in progress, ignoring request for {}", codec);
        return;
    };

    let rp_mgr = RemotePlayManager::global();
    let (session_id, old_codec, old_qp) = {
        let guard = rp_mgr.active.read().await;
        match guard.as_ref() {
            Some(s) if s.is_host && s.capture.is_some() => (s.session_id.clone(), s.codec, s.h264_qp),
            _ => return,
        }
    };
    let call_state = app.state::<CallManager>();
    let stream_mgr = call_state.stream_manager();
    if old_codec == codec && (qp > 0) == (old_qp > 0) {
        if qp > 0 && qp != old_qp {
            // Same mode, new QP: live, no restart, measured: works while PLAYING
            stream_mgr.send_portal_control(&format!("H264QP:{}", qp));
            if let Some(s) = rp_mgr.active.write().await.as_mut() {
                if s.session_id == session_id {
                    s.h264_qp = qp;
                }
            }
            rp_log!("[RP-DIAG] HOST session={}: H.264 QP {} -> {} (live)", session_id, old_qp, qp);
        } else {
            rp_log!("[RP-DIAG] HOST: stream already uses {} (qp={}), nothing to switch", codec, qp);
        }
        return;
    }
    if !stream_mgr.get_config().active {
        return;
    }
    rp_log!(
        "[RP-DIAG] HOST session={}: restarting capture {} (qp={}) -> {} (qp={})",
        session_id, old_codec, old_qp, codec, qp
    );
    restart_capture(&app, &session_id, (codec, qp), (old_codec, old_qp)).await;
}

/// Helper Method: Starts the capture helper on gamescope's node, blocking work off the async runtime
///
/// # Arguments
/// * `cap` - HostCapture
/// * `kbps` - u32
/// * `codec` - &str
/// * `qp` - u32
///
/// # Returns
/// Result<CaptureHelper, String>
///
/// # Errors
/// Err with the reason when it fails
async fn start_capture(cap: HostCapture, kbps: u32, codec: &'static str, qp: u32) -> Result<CaptureHelper, String> {
    let (w, h) = cap.size;
    let source = CaptureSource::Node { node_id: cap.node_id, max_fps: cap.max_fps };
    tokio::task::spawn_blocking(move || start_capture_helper(source, kbps, w, h, codec, qp, None))
        .await
        .map_err(|e| e.to_string())?
}

/// Helper Method: Stops the capture helper and starts it again with `want`, codec, qp, falling back to `fallback` if that
/// fails. Caller holds the [`PipelineChangeGuard`].
///
/// # Arguments
/// * `app` - &AppHandle
/// * `session_id` - &str
/// * `want` - (&str, u32)
/// * `fallback` - (&str, u32)
///
/// # Returns
/// bool
async fn restart_capture(app: &AppHandle, session_id: &str, want: (&'static str, u32), fallback: (&'static str, u32)) -> bool {
    let rp_mgr = RemotePlayManager::global();
    let cap = {
        let guard = rp_mgr.active.read().await;
        match guard.as_ref() {
            Some(s) if s.is_host && s.session_id == session_id => s.capture,
            _ => None,
        }
    };
    let Some(cap) = cap else { return false };
    let call_state = app.state::<CallManager>();
    let stream_mgr = call_state.stream_manager();
    let br = stream_mgr.get_config().bitrate_kbps;

    let mgr_stop = stream_mgr.clone();
    let _ = tokio::task::spawn_blocking(move || mgr_stop.stop_video_pipeline()).await;

    let mut started = start_capture(cap, br, want.0, want.1).await;
    if let (Err(e), true) = (&started, fallback != want) {
        rp_log!("[RP-DIAG] HOST: starting {} (qp={}) failed ({}), falling back to {}", want.0, want.1, e, fallback.0);
        started = start_capture(cap, br, fallback.0, fallback.1).await;
    }
    let Ok(helper) = started else {
        rp_log!("[RP-DIAG] HOST: could not restart the capture");
        return false;
    };
    // The helper may have fallen back to MJPEG, no working H.264 encoder: store what really runs
    let used = if helper.codec == want.0 { want } else if helper.codec == fallback.0 { fallback } else { (helper.codec, 0) };

    // The session may have ended while the capture was restarting
    let still_ours = {
        let mut guard = rp_mgr.active.write().await;
        match guard.as_mut() {
            Some(s) if s.is_host && s.session_id == session_id => {
                s.codec = used.0;
                s.h264_qp = used.1;
                true
            }
            _ => false,
        }
    };
    let CaptureHelper { mut child, stdin, stdout, node_id, .. } = helper;
    if !still_ours {
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        return false;
    }

    stream_mgr.store_portal_session(child, stdin, node_id);
    stream_mgr.start_stream_engine_with_stdout(stdout);
    // The new helper starts with defaults: restore the viewer's picture settings
    stream_mgr.replay_portal_controls();
    rp_log!("[RP-DIAG] HOST session={}: capture restarted with {} (qp={})", session_id, used.0, used.1);
    true
}

/// What a game launched for Remote Play renders: the viewer's resolution and max, frame rate, 0 = unlimited
#[derive(Clone, Copy, Debug)]
pub struct RemotePlayTarget {
    pub width: u32,
    pub height: u32,
    pub max_fps: u32,
}

/// `Some` if `game_id` is currently being launched for Remote Play: `launch_game` then starts it inside a
/// headless gamescope of exactly this size and frame rate
///
/// # Arguments
/// * `game_id` - &str
///
/// # Returns
/// Option<RemotePlayTarget>
pub async fn get_remote_play_target(game_id: &str) -> Option<RemotePlayTarget> {
    let rp_mgr = RemotePlayManager::global();
    let guard = rp_mgr.active.read().await;
    let s = guard.as_ref().filter(|s| s.is_host && s.game_id == game_id)?;
    let (width, height) = s.target_size?;
    Some(RemotePlayTarget { width, height, max_fps: s.max_fps })
}

/// Ends the session when its game exits
///
/// # Arguments
/// * `app` - app handle
/// * `exited_game_id` - id of the game
pub async fn notify_game_exited_for_remote_play(app: &AppHandle, exited_game_id: &str) {
    let rp_mgr = RemotePlayManager::global();
    let should_stop = {
        let guard = rp_mgr.active.read().await;
        guard
            .as_ref()
            .map(|s| s.is_host && s.game_id == exited_game_id)
            .unwrap_or(false)
    };

    if should_stop {
        if let Some(call_mgr) = app.try_state::<CallManager>() {
            rp_mgr.stop_internal(&call_mgr, Some(app)).await;
        }
    }
}

/// Helper Method: Opens a direct P2P / Relay connection between `our_peer_id`, this device's UUID
/// and `remote_peer_id`, the other device's UUID, identical to Multiplayer Lobby peer routing!
///
/// # Arguments
/// * `app` - &AppHandle
/// * `server_url` - String
/// * `jwt` - String
/// * `our_peer_id` - String
/// * `remote_peer_id` - String
/// * `session_id` - String
/// * `stop_rx` - watch::Receiver<bool>
/// * `call_mgr` - &CallManager
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
async fn setup_ephemeral_p2p_tunnel(
    app: &AppHandle,
    server_url: String,
    jwt: String,
    our_peer_id: String,
    remote_peer_id: String,
    session_id: String,
    stop_rx: watch::Receiver<bool>,
    call_mgr: &CallManager,
) -> Result<(), String> {
    let p2p_config = crate::multiplayer::net_config::fetch_p2p_config(&server_url, &jwt).await;
    let (udp_socket, local_port, candidate_payload) = create_p2p_udp_socket(&p2p_config).await?;
    rp_log!(
        "[RP-DIAG] session={} our_peer={} remote_peer={}: UDP socket bound on port {}, candidates=[{}]",
        session_id, our_peer_id, remote_peer_id, local_port, candidate_payload
    );
    let (ws_outbound_tx, ws_outbound_rx) = mpsc::unbounded_channel::<SignalingMessage>();

    let peers_map: Arc<RwLock<HashMap<String, PeerInfo>>> = Arc::new(RwLock::new(HashMap::new()));
    {
        let mut guard = peers_map.write().await;
        guard.insert(
            remote_peer_id.clone(),
            // Remote Play has no virtual LAN, no TAP: address fields are unused, no lobby presence either, so
            // the other device counts as online from the start
            PeerInfo::new(
                remote_peer_id,
                String::new(),
                "02:00:00:00:00:02".to_string(),
                [2, 0, 0, 0, 0, 2],
                true,
            ),
        );
    }

    let ping_samples: Arc<Mutex<HashMap<String, Vec<f32>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let signaling_connected = Arc::new(std::sync::atomic::AtomicBool::new(false));

    call_mgr.attach_session(
        app,
        CallTransport {
            user_id: our_peer_id.clone(),
            network_id: session_id.clone(),
            udp_socket: udp_socket.clone(),
            ws_outbound_tx: ws_outbound_tx.clone(),
            peers: peers_map.clone(),
            signaling_connected: signaling_connected.clone(),
            own_candidates: crate::multiplayer::virtual_lan::split_candidates(&candidate_payload),
        },
    );

    spawn_p2p_connection_tasks(
        app.clone(),
        server_url,
        jwt,
        our_peer_id,
        session_id,
        candidate_payload,
        p2p_config,
        udp_socket,
        peers_map,
        None,
        ping_samples,
        call_mgr.clone(),
        ws_outbound_tx,
        ws_outbound_rx,
        stop_rx,
        signaling_connected,
    );

    Ok(())
}

/// Host phase 1: registers the viewer's resolution, for `launch_game`, engages low-latency Wi-Fi, opens the P2P
/// tunnel and creates the viewer's Player-1 controller, nothing is captured yet
///
/// # Arguments
/// * `app` - AppHandle
/// * `server_url` - String
/// * `jwt` - String
/// * `our_device_id` - String
/// * `remote_device_id` - String
/// * `game_id` - String
/// * `session_id` - String
/// * `client_width` - u32
/// * `client_height` - u32
/// * `bitrate_kbps` - Option<u32>
/// * `codec` - Option<String>
/// * `max_fps` - Option<u32>
/// * `call_state` - State<, CallManager>
///
/// # Returns
/// Result<StreamConfig, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn start_remote_play_host(
    app: AppHandle,
    server_url: String,
    jwt: String,
    our_device_id: String,
    remote_device_id: String,
    game_id: String,
    session_id: String,
    client_width: u32,
    client_height: u32,
    bitrate_kbps: Option<u32>,
    codec: Option<String>,
    max_fps: Option<u32>,
    call_state: State<'_, CallManager>,
) -> Result<StreamConfig, String> {
    let rp_mgr = RemotePlayManager::global();
    rp_mgr.stop_internal(&call_state, Some(&app)).await;
    let max_fps = max_fps.unwrap_or(60).min(1000);

    // Optional H.264, opt-in on the viewer, anything else = MJPEG, default
    let codec: &'static str = if codec.as_deref() == Some("h264") { "h264" } else { "jpeg" };

    // Any resolution: the headless gamescope renders exactly this, independent of the host's monitors
    let tw = client_width.clamp(640, 7680) & !1;
    let th = client_height.clamp(360, 4320) & !1;
    // Up to 50 Mbit/s for H.264 on a strong LAN/Wi-Fi, MJPEG ignores the bitrate except for its "auto" quality
    let br = bitrate_kbps.unwrap_or(10000).clamp(500, 50000);

    crate::streaming::log::begin_session(
        "host",
        &session_id,
        &format!(
            "game={} viewer_device={} codec={} bitrate={}kbps target={}x{} max_fps={}",
            game_id, remote_device_id, codec, br, tw, th, max_fps
        ),
    );
    rp_log!(
        "[RP-DIAG] HOST start: session={} host_peer={} client_peer={} game={} target_res={}x{} max_fps={}",
        session_id, our_device_id, remote_device_id, game_id, tw, th, max_fps
    );

    let (stop_tx, stop_rx) = watch::channel(false);

    // 1. Register the target resolution before the first slow `.await`: `launch_game` asks
    //    `get_remote_play_resolution` for it
    {
        let mut guard = rp_mgr.active.write().await;
        *guard = Some(EphemeralRemotePlaySession {
            session_id: session_id.clone(),
            game_id: game_id.clone(),
            our_peer_id: our_device_id.clone(),
            is_host: true,
            target_size: Some((tw, th)),
            viewer_id: remote_device_id.clone(),
            bitrate_kbps: br,
            max_fps,
            codec,
            h264_qp: 0,
            capture: None,
            stop_tx: stop_tx.clone(),
            _wifi: None,
        });
    }

    // 2. Low-latency Wi-Fi, BSSID lock = no background scans, power save off, costs one short reconnect, so it
    //    MUST happen before the P2P tunnel exists, no-op without connected Wi-Fi
    let wifi = tokio::task::spawn_blocking(WifiLowLatencyGuard::engage)
        .await
        .ok()
        .flatten();
    {
        let mut guard = rp_mgr.active.write().await;
        match guard.as_mut() {
            Some(session) if session.session_id == session_id => session._wifi = wifi,
            _ => {
                drop(guard);
                let _ = tokio::task::spawn_blocking(move || drop(wifi)).await;
                return Err("ERR_REMOTE_PLAY_SESSION_ENDED".to_string());
            }
        }
    }

    // 3. Open ephemeral P2P tunnel, slow: STUN discovery + WS signaling connect
    setup_ephemeral_p2p_tunnel(
        &app,
        server_url,
        jwt,
        our_device_id.clone(),
        remote_device_id,
        session_id.clone(),
        stop_rx,
        &call_state,
    )
    .await?;

    let stream_mgr = call_state.stream_manager();
    let ws_port = stream_mgr.ensure_local_ws_server();
    stream_mgr.stop_stream_engine();
    // 4. The viewer's controllers REPLACE the host's: viewer pad 1 = Player 1. Create the Player-1 device and
    //    hide physical host pads NOW, before the game is launched, so it enumerates our Player-1 device first
    stream_mgr.set_remote_play_pads(true);
    stream_mgr.activate_player1_guarantee(&our_device_id);

    let still_ours = rp_mgr.active.read().await.as_ref().is_some_and(|s| s.session_id == session_id);
    if !still_ours {
        stream_mgr.stop_stream_engine();
        stream_mgr.set_remote_play_pads(false);
        return Err("ERR_REMOTE_PLAY_SESSION_ENDED".to_string());
    }

    rp_log!(
        "[RP-DIAG] HOST session={}: prepared (ws_port={}), waiting for the game and begin_remote_play_stream",
        session_id, ws_port
    );
    Ok(stream_mgr.get_config())
}

/// Host phase 2: called by the host's frontend once the game runs, launched for this session, or already running
/// headless from an earlier one, captures gamescope's video node and the game's virtual audio output
///
/// # Arguments
/// * `app` - AppHandle
/// * `session_id` - String
/// * `call_state` - State<, CallManager>
///
/// # Returns
/// Result<StreamConfig, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn begin_remote_play_stream(
    app: AppHandle,
    session_id: String,
    call_state: State<'_, CallManager>,
) -> Result<StreamConfig, String> {
    let rp_mgr = RemotePlayManager::global();
    let (our_peer_id, game_id, viewer_id, br, codec) = {
        let guard = rp_mgr.active.read().await;
        match guard.as_ref() {
            Some(s) if s.is_host && s.session_id == session_id => {
                (s.our_peer_id.clone(), s.game_id.clone(), s.viewer_id.clone(), s.bitrate_kbps, s.codec)
            }
            _ => return Err("ERR_REMOTE_PLAY_SESSION_ENDED".to_string()),
        }
    };

    // Only a game in a headless gamescope can be streamed, a game running normally on the host's desktop must be
    // closed there first
    let Some(game) = app.state::<crate::library::run::RunManager>().headless_game(&game_id) else {
        rp_log!("[RP-DIAG] HOST session={}: game {} does not run in a headless gamescope", session_id, game_id);
        return Err("ERR_REMOTE_PLAY_GAME_NOT_HEADLESS".to_string());
    };
    let cap = HostCapture { node_id: game.node_id, size: game.size, max_fps: game.max_fps };
    rp_log!(
        "[RP-DIAG] HOST session={}: capturing gamescope node {} ({}x{} @ {}), audio from {}",
        session_id,
        cap.node_id,
        cap.size.0,
        cap.size.1,
        if cap.max_fps == 0 { "unlimited fps".to_string() } else { format!("{} fps", cap.max_fps) },
        game.audio.monitor()
    );

    let helper = start_capture(cap, br, codec, 0).await?;
    let CaptureHelper { child, stdin, stdout, node_id, codec: used_codec } = helper;

    let stream_mgr = call_state.stream_manager();
    let still_ours = {
        let mut guard = rp_mgr.active.write().await;
        match guard.as_mut() {
            Some(s) if s.is_host && s.session_id == session_id => {
                s.capture = Some(cap);
                s.codec = used_codec;
                true
            }
            _ => false,
        }
    };
    stream_mgr.store_portal_session(child, stdin, node_id);
    if !still_ours {
        stream_mgr.stop_video_pipeline();
        return Err("ERR_REMOTE_PLAY_SESSION_ENDED".to_string());
    }

    let ws_port = stream_mgr.ensure_local_ws_server();
    // Mark stream active and pre-authorize Controller, Player 1..4 + Keyboard + Mouse inputs for the viewer
    let updated_cfg = {
        let arc = stream_mgr.stream_config_arc();
        let mut cfg = arc.lock().unwrap();
        cfg.active = true;
        cfg.source_id = Some(format!("pipewire:{}", node_id));
        cfg.source_title = Some("Remote Play".to_string());
        cfg.bitrate_kbps = br;
        cfg.audio_volume = 1.0;
        cfg.ws_port = ws_port;
        cfg.target_width = cap.size.0;
        cfg.target_height = cap.size.1;
        cfg.peer_input_modes.insert(viewer_id.clone(), PeerInputMode::All);
        cfg.peer_mouse_enabled.insert(viewer_id, true);
        cfg.clone()
    };

    stream_mgr.set_remote_play_audio_source(Some(game.audio.monitor()));
    // Keyboard/mouse: only into this gamescope, libei, without that connection they are dropped, a uinput
    // keyboard would type into the host's desktop
    let kbm = match game.ei_socket.clone() {
        Some(socket) => match tokio::task::spawn_blocking(move || EiInjector::connect(&socket, cap.size)).await {
            Ok(Ok(ei)) => {
                rp_log!("[RP-INPUT] keyboard/mouse go exclusively into gamescope ({})", ei.socket().display());
                RemotePlayKbm::Ei(Arc::new(ei))
            }
            Ok(Err(e)) => {
                rp_log!("[RP-INPUT] no libei connection to gamescope ({}): keyboard/mouse disabled", e);
                RemotePlayKbm::Disabled
            }
            Err(e) => {
                rp_log!("[RP-INPUT] libei connect task failed ({}): keyboard/mouse disabled", e);
                RemotePlayKbm::Disabled
            }
        },
        None => {
            rp_log!("[RP-INPUT] gamescope announced no Wayland display (no libei socket): keyboard/mouse disabled");
            RemotePlayKbm::Disabled
        }
    };
    stream_mgr.set_remote_play_kbm(kbm);
    stream_mgr.start_stream_engine_with_stdout(stdout);
    // A game that already shows a static picture, e.g. a launcher, or "stream anyway" on a running game
    // would give the new capture no frame at all until something changes, see `repaint`
    if let Some(display) = game.x_display.clone() {
        super::input_diag::watch_game_focus(display.clone());
        super::repaint::nudge_after_capture_start(display);
    }

    let pkt = build_stream_state_packet(&our_peer_id, &updated_cfg);
    stream_mgr.broadcast_packet(&pkt).await;

    rp_log!(
        "[RP-DIAG] HOST session={}: stream engine started, codec={} ws_port={} peer_input_modes={:?}",
        session_id, used_codec, updated_cfg.ws_port, updated_cfg.peer_input_modes
    );
    Ok(updated_cfg)
}

/// Starts watching and controlling a game on another device
///
/// # Arguments
/// * `app` - app handle
/// * `server_url` - server
/// * `jwt` - JWT of the user
/// * `our_device_id` - own device
/// * `remote_device_id` - host device
/// * `game_id` - id of the game
/// * `session_id` - session
/// * `call_state` - call manager of the app
///
/// # Returns
/// Stream config
///
/// # Errors
/// Err when connecting fails
#[tauri::command]
pub async fn start_remote_play_client(
    app: AppHandle,
    server_url: String,
    jwt: String,
    our_device_id: String,
    remote_device_id: String,
    game_id: String,
    session_id: String,
    call_state: State<'_, CallManager>,
) -> Result<StreamConfig, String> {
    let rp_mgr = RemotePlayManager::global();
    rp_mgr.stop_internal(&call_state, Some(&app)).await;

    crate::streaming::log::begin_session("viewer", &session_id, &format!("game={} host_device={}", game_id, remote_device_id));
    rp_log!(
        "[RP-DIAG] CLIENT start: session={} client_peer={} host_peer={} game={}",
        session_id, our_device_id, remote_device_id, game_id
    );

    let (stop_tx, stop_rx) = watch::channel(false);

    // Low-latency Wi-Fi, BSSID lock = no background scans, power save off, costs one short reconnect,
    // so it MUST happen before the P2P tunnel exists, no-op without connected Wi-Fi
    let wifi = tokio::task::spawn_blocking(WifiLowLatencyGuard::engage)
        .await
        .ok()
        .flatten();

    if let Err(e) = setup_ephemeral_p2p_tunnel(
        &app,
        server_url,
        jwt,
        our_device_id.clone(),
        remote_device_id.clone(),
        session_id.clone(),
        stop_rx,
        &call_state,
    )
    .await
    {
        let _ = tokio::task::spawn_blocking(move || drop(wifi)).await;
        return Err(e);
    }

    let stream_mgr = call_state.stream_manager();
    let ws_port = stream_mgr.ensure_local_ws_server();

    let updated_cfg = {
        let arc = stream_mgr.stream_config_arc();
        let mut cfg = arc.lock().unwrap();
        cfg.watching_peer_id = Some(remote_device_id.clone());
        cfg.watching_volume = 1.0;
        cfg.ws_port = ws_port;
        cfg.clone()
    };

    rp_log!(
        "[RP-DIAG] CLIENT session={}: local WS server on port {}, watching_peer_id={:?}",
        session_id, ws_port, updated_cfg.watching_peer_id
    );

    call_state.retain_stream_jitter_buffers(Some(remote_device_id.as_str()));

    let mut guard = rp_mgr.active.write().await;
    *guard = Some(EphemeralRemotePlaySession {
        session_id,
        game_id,
        our_peer_id: our_device_id,
        is_host: false,
        target_size: None,
        viewer_id: String::new(),
        bitrate_kbps: 0,
        max_fps: 0,
        codec: "jpeg",
        h264_qp: 0,
        capture: None,
        stop_tx,
        _wifi: wifi,
    });

    Ok(updated_cfg)
}

/// Ends the remote play session
///
/// # Arguments
/// * `app` - app handle
/// * `call_state` - call manager of the app
///
/// # Returns
/// Ok
///
/// # Errors
/// never
#[tauri::command]
pub async fn stop_remote_play_session(
    app: AppHandle,
    call_state: State<'_, CallManager>,
) -> Result<(), String> {
    let rp_mgr = RemotePlayManager::global();
    rp_mgr.stop_internal(&call_state, Some(&app)).await;
    Ok(())
}

/// Connection state of remote play for the UI
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePlayPeerDiagStatus {
    pub signaling_connected: bool,
    pub peer_known: bool,
    pub connected: bool,
    pub relayed: bool,
    /// Address of the direct, P2P link to the peer, `None` while connecting or over the relay
    pub peer_endpoint: Option<String>,
    /// Own addresses offered for P2P, `ip:port`
    pub own_candidates: Vec<String>,
}

/// Diagnostic query, live P2P state of `peer_id` and whether the own signaling WebSocket is up
/// Works for the multiplayer or Remote Play session attached to the shared `CallManager`
/// Polled by `StreamViewer.svelte` while it waits for the first video frame
///
/// # Arguments
/// * `peer_id` - String
/// * `call_state` - State<, CallManager>
///
/// # Returns
/// Result<RemotePlayPeerDiagStatus, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn get_remote_play_peer_status(
    peer_id: String,
    call_state: State<'_, CallManager>,
) -> Result<RemotePlayPeerDiagStatus, String> {
    let Some(transport) = call_state.get_transport() else {
        return Ok(RemotePlayPeerDiagStatus {
            signaling_connected: false,
            peer_known: false,
            connected: false,
            relayed: false,
            peer_endpoint: None,
            own_candidates: Vec::new(),
        });
    };

    let signaling_connected = transport
        .signaling_connected
        .load(std::sync::atomic::Ordering::Relaxed);

    let guard = transport.peers.read().await;
    if let Some(peer) = guard.get(&peer_id) {
        Ok(RemotePlayPeerDiagStatus {
            signaling_connected,
            peer_known: true,
            connected: peer.connected,
            relayed: peer.relayed,
            peer_endpoint: (peer.connected && !peer.relayed)
                .then(|| peer.endpoint.map(|e| e.to_string()))
                .flatten(),
            own_candidates: transport.own_candidates.clone(),
        })
    } else {
        Ok(RemotePlayPeerDiagStatus {
            signaling_connected,
            peer_known: false,
            connected: false,
            relayed: false,
            peer_endpoint: None,
            own_candidates: transport.own_candidates.clone(),
        })
    }
}