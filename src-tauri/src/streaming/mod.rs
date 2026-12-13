//! Stream & Remote-Input Manager (`streaming/mod.rs`, submodules: protocol, assembler, capture, game_audio,
//! remote_play, log, uinput devices live in `input/virtual_devices.rs`)
//! Ultra-Low-Latency 60 FPS Screen/Window Sharing (persistent XDG Desktop Portal with `restore_token` +
//! multi-threaded C GStreamer with zero-backlog frame dropping, local TCP_NODELAY Binary WebSocket streaming,
//! WMM AC_VO DSCP EF QoS, live microsecond telemetry probes, and isolated App-Audio)
//! and per-peer single-syscall Linux `/dev/uinput` Virtual Controllers, any number of players + Virtual Keyboard/Mouse injection
//! with Player-1 physical gamepad cloaking/forwarding, `EVIOCGRAB`

#[macro_use]
pub mod log;
pub mod remote_play;
mod assembler;
pub mod capture;
pub mod game_audio;
pub mod protocol;
pub mod repaint;
pub mod input_diag;
#[cfg(test)]
#[path = "../../tests/streaming/engine_test.rs"]
mod engine_test;

use assembler::*;
pub use capture::*;
pub use protocol::*;
pub(crate) use crate::input::virtual_devices::*;

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::os::fd::AsRawFd;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, State};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::{accept_async, tungstenite::protocol::Message};

use crate::multiplayer::call::{
    base64_encode, find_target_app_audio_serial, query_pipewire_app_audio_streams, CallManager,
    CallTransport, VOICE_FRAME_SAMPLES,
};
use crate::multiplayer::virtual_lan::build_relay_message;


/// Helper Method: Serde default 1.0
///
/// # Returns
/// 1.0
fn default_one() -> f32 {
    1.0
}

/// Helper Method: Serde default width
///
/// # Returns
/// 1280
fn default_width() -> u32 {
    1280
}

/// Helper Method: Serde default height
///
/// # Returns
/// 720
fn default_height() -> u32 {
    720
}

/// Unix time
///
/// # Returns
/// u64
pub(crate) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Helper Method: Unix time
///
/// # Returns
/// Microseconds since 1970
fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}


/// Helper Method: Applies Wi-Fi WMM Voice/Video hardware queue prioritization, DSCP EF `0xb8` + `SO_PRIORITY = 6`
/// and enlarged kernel socket buffers so UDP video bursts and controller inputs bypass Best-Effort aggregation
///
/// # Arguments
/// * `fd` - libc::c_int
fn apply_low_latency_udp_qos(fd: libc::c_int) {
    unsafe {
        let tos: libc::c_int = 0xb8;
        let _ = libc::setsockopt(
            fd,
            libc::IPPROTO_IP,
            libc::IP_TOS,
            &tos as *const _ as *const libc::c_void,
            std::mem::size_of_val(&tos) as libc::socklen_t,
        );

        let prio: libc::c_int = 6;
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PRIORITY,
            &prio as *const _ as *const libc::c_void,
            std::mem::size_of_val(&prio) as libc::socklen_t,
        );

        let rcvbuf: libc::c_int = 4 * 1024 * 1024;
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVBUF,
            &rcvbuf as *const _ as *const libc::c_void,
            std::mem::size_of_val(&rcvbuf) as libc::socklen_t,
        );

        let sndbuf: libc::c_int = 2 * 1024 * 1024;
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            &sndbuf as *const _ as *const libc::c_void,
            std::mem::size_of_val(&sndbuf) as libc::socklen_t,
        );
    }
}

/// What input a viewer may send
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PeerInputMode {
    Off,
    Controller,
    Keyboard,
    All,
}

impl Default for PeerInputMode {
    fn default() -> Self {
        Self::Off
    }
}

/// Audio source the host can share
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareableSource {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub pid: Option<u32>,
}

/// Settings and state of the own stream and the watched one
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamConfig {
    pub active: bool,
    pub source_id: Option<String>,
    pub source_title: Option<String>,
    #[serde(default)]
    pub audio_source_id: Option<String>,
    pub bitrate_kbps: u32,
    pub audio_volume: f32,
    pub peer_input_modes: HashMap<String, PeerInputMode>,
    #[serde(default)]
    pub peer_mouse_enabled: HashMap<String, bool>,
    #[serde(default)]
    pub watching_peer_id: Option<String>,
    #[serde(default = "default_one")]
    pub watching_volume: f32,
    #[serde(default)]
    pub ws_port: u16,
    #[serde(default = "default_width")]
    pub target_width: u32,
    #[serde(default = "default_height")]
    pub target_height: u32,
    /// Screen sharing: video codec chosen by the streamer, `jpeg` | `h264`, what really runs
    #[serde(default = "default_codec")]
    pub codec: String,
    /// Screen sharing, MJPEG: fixed JPEG quality chosen by the streamer, `None` = derived from the bitrate
    #[serde(default)]
    pub jpeg_quality: Option<u32>,
    /// Screen sharing: player, 0-based, 0 = the streamer's own controller, so viewers get 1 and up the
    /// streamer assigned to a viewer controller `"<peer_id>:<pad_id>"`. Controllers without an entry get the
    /// next free player automatically
    #[serde(default)]
    pub pad_players: HashMap<String, u8>,
    /// Screen sharing, H.264: constant quality, QP, lower = better, 0 = bitrate mode
    #[serde(default)]
    pub h264_qp: u32,
    /// Screen sharing, MJPEG: full colour resolution, 4:4:4 instead of 4:2:0
    #[serde(default)]
    pub chroma_444: bool,
    /// Screen sharing: frame rate limit, 0 = unlimited
    #[serde(default = "default_share_fps")]
    pub max_fps: u32,
    /// Screen sharing: cap of the transmitted resolution, `full` or `<w>x<h>`
    #[serde(default = "default_share_res")]
    pub max_res: String,
}

/// Helper Method: Serde default codec
///
/// # Returns
/// jpeg
fn default_codec() -> String {
    "jpeg".to_string()
}

/// Helper Method: Serde default frame rate
///
/// # Returns
/// 60
fn default_share_fps() -> u32 {
    60
}

/// Helper Method: Until the streamer chooses otherwise, the share stays at the size it always had, 720p
///
/// # Returns
/// String
fn default_share_res() -> String {
    "1280x720".to_string()
}

/// Helper Method: `full` / `<w>x<h>` -> resolution cap for the capture helper, `None` = the source's own size
///
/// # Arguments
/// * `v` - &str
///
/// # Returns
/// Option<(u32, u32)>
fn parse_share_res(v: &str) -> Option<(u32, u32)> {
    let (w, h) = v.trim().to_ascii_lowercase().split_once('x').map(|(w, h)| (w.to_string(), h.to_string()))?;
    let (w, h) = (w.parse::<u32>().ok()?, h.parse::<u32>().ok()?);
    (w >= 320 && h >= 180 && w <= 7680 && h <= 4320).then_some((w, h))
}

/// Helper Method: `<peer>/<pad>=<player>,`, from a streamer's `FREAM_SS:` packet -> the entries of viewer `our_id`.
///
/// # Arguments
/// * `assignments` - &str
/// * `our_id` - &str
///
/// # Returns
/// HashMap<u8, u8>
fn parse_pad_assignments(assignments: &str, our_id: &str) -> HashMap<u8, u8> {
    assignments
        .split(',')
        .filter_map(|entry| {
            let (who, player) = entry.trim().split_once('=')?;
            let (peer, pad) = who.rsplit_once('/')?;
            (peer == our_id).then_some(())?;
            Some((pad.parse().ok()?, player.parse().ok()?))
        })
        .collect()
}

/// Screen sharing: which inputs a streamer accepts from one viewer, announced in its `FREAM_SS:` packets, so the
/// viewer only captures what actually arrives: a mouse that is not accepted must never be grabbed
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputPermissions {
    pub controller: bool,
    pub keyboard: bool,
    pub mouse: bool,
}

impl InputPermissions {
    pub const ALL: InputPermissions = InputPermissions { controller: true, keyboard: true, mouse: true };

    /// Helper Method: Same rules the streamer applies to incoming input, `handle_incoming_packet`
    ///
    /// # Arguments
    /// * `cfg` - &StreamConfig
    /// * `peer` - &str
    /// * `same_account` - bool
    ///
    /// # Returns
    /// Self
    fn of(cfg: &StreamConfig, peer: &str, same_account: bool) -> Self {
        let mode = cfg
            .peer_input_modes
            .get(peer)
            .copied()
            .unwrap_or(if same_account { PeerInputMode::All } else { PeerInputMode::Off });
        let keyboard = matches!(mode, PeerInputMode::Keyboard | PeerInputMode::All);
        InputPermissions {
            controller: matches!(mode, PeerInputMode::Controller | PeerInputMode::All),
            keyboard,
            mouse: keyboard
                && (same_account || mode == PeerInputMode::All || cfg.peer_mouse_enabled.get(peer).copied().unwrap_or(false)),
        }
    }

    /// Helper Method: Allowed input as short letters for the log
    ///
    /// # Returns
    /// Letters, empty for none
    fn letters(&self) -> String {
        let mut s = String::new();
        if self.controller {
            s.push('c');
        }
        if self.keyboard {
            s.push('k');
        }
        if self.mouse {
            s.push('m');
        }
        s
    }
}

/// Helper Method: `<peer>=<letters>,` for every viewer with an explicit input mode, letters `c` controller, `k` keyboard,
/// `m` mouse. Viewers without an entry get nothing, except devices of the streamer's own account
///
/// # Arguments
/// * `cfg` - &StreamConfig
/// * `own_id` - &str
///
/// # Returns
/// String
fn input_permissions_list(cfg: &StreamConfig, own_id: &str) -> String {
    let mut peers: Vec<&String> = cfg.peer_input_modes.keys().collect();
    peers.sort();
    peers
        .into_iter()
        .map(|peer| format!("{}={}", peer, InputPermissions::of(cfg, peer, peer == own_id).letters()))
        .collect::<Vec<_>>()
        .join(",")
}

/// Helper Method: Viewer `our_id`'s entry in a streamer's permission list, see `input_permissions_list`
///
/// # Arguments
/// * `list` - &str
/// * `streamer_id` - &str
/// * `our_id` - &str
///
/// # Returns
/// InputPermissions
fn parse_input_permissions(list: &str, streamer_id: &str, our_id: &str) -> InputPermissions {
    let own = list.split(',').find_map(|entry| {
        let (peer, letters) = entry.trim().split_once('=')?;
        (peer == our_id).then(|| InputPermissions {
            controller: letters.contains('c'),
            keyboard: letters.contains('k'),
            mouse: letters.contains('m'),
        })
    });
    own.unwrap_or(if streamer_id == our_id { InputPermissions::ALL } else { InputPermissions::default() })
}

/// Largest size the screen share is ever scaled to, the actual limit is `StreamConfig::max_res`.
const SHARE_BASE_SIZE: (u32, u32) = (7680, 4320);

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            active: false,
            source_id: None,
            source_title: None,
            audio_source_id: None,
            bitrate_kbps: 6000,
            audio_volume: 1.0,
            peer_input_modes: HashMap::new(),
            peer_mouse_enabled: HashMap::new(),
            watching_peer_id: None,
            watching_volume: 1.0,
            ws_port: 0,
            target_width: 1280,
            target_height: 720,
            codec: default_codec(),
            jpeg_quality: None,
            pad_players: HashMap::new(),
            h264_qp: 0,
            chroma_444: false,
            max_fps: default_share_fps(),
            max_res: default_share_res(),
        }
    }
}

/// Screen sharing: a viewer controller and the player it controls, streamer's input settings
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamControllerInfo {
    pub peer_id: String,
    pub pad_id: u8,
    /// 0-based player number
    pub player: u8,
    /// Assigned by the streamer, `false` = automatic
    pub manual: bool,
}

/// Clean Controller + Keyboard/Mouse state transmitted from the viewer
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RemoteInputPayload {
    #[serde(default)]
    pub pad_id: u8,
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    pub buttons: u32,
    #[serde(default)]
    pub lx: f32,
    #[serde(default)]
    pub ly: f32,
    #[serde(default)]
    pub rx: f32,
    #[serde(default)]
    pub ry: f32,
    #[serde(default)]
    pub lt: f32,
    #[serde(default)]
    pub rt: f32,
    #[serde(default)]
    pub mouse_dx: i32,
    #[serde(default)]
    pub mouse_dy: i32,
    #[serde(default)]
    pub mouse_wheel: i32,
    #[serde(default)]
    pub mouse_buttons: u8,
}

impl RemoteInputPayload {
    /// Controller part only: nothing pressed, sticks and triggers at rest
    ///
    /// # Returns
    /// bool
    pub fn is_neutral(&self) -> bool {
        self.buttons == 0
            && self.lx == 0.0
            && self.ly == 0.0
            && self.rx == 0.0
            && self.ry == 0.0
            && self.lt == 0.0
            && self.rt == 0.0
    }

    /// Pad state as 28 bytes
    ///
    /// # Returns
    /// Packed bytes
    pub fn to_compact_binary(&self) -> [u8; 28] {
        let mut out = [0u8; 28];
        out[0..4].copy_from_slice(&self.buttons.to_be_bytes());
        out[4..8].copy_from_slice(&self.lx.to_be_bytes());
        out[8..12].copy_from_slice(&self.ly.to_be_bytes());
        out[12..16].copy_from_slice(&self.rx.to_be_bytes());
        out[16..20].copy_from_slice(&self.ry.to_be_bytes());
        out[20..24].copy_from_slice(&self.lt.to_be_bytes());
        out[24..28].copy_from_slice(&self.rt.to_be_bytes());
        out
    }

    /// Pad state from 28 bytes
    ///
    /// # Arguments
    /// * `pad_id` - pad slot
    /// * `b` - packed bytes
    ///
    /// # Returns
    /// Payload, None if too short
    pub fn from_compact_binary(pad_id: u8, b: &[u8]) -> Option<Self> {
        if b.len() < 28 {
            return None;
        }
        Some(Self {
            pad_id,
            keys: Vec::new(),
            buttons: u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            lx: f32::from_be_bytes([b[4], b[5], b[6], b[7]]),
            ly: f32::from_be_bytes([b[8], b[9], b[10], b[11]]),
            rx: f32::from_be_bytes([b[12], b[13], b[14], b[15]]),
            ry: f32::from_be_bytes([b[16], b[17], b[18], b[19]]),
            lt: f32::from_be_bytes([b[20], b[21], b[22], b[23]]),
            rt: f32::from_be_bytes([b[24], b[25], b[26], b[27]]),
            mouse_dx: 0,
            mouse_dy: 0,
            mouse_wheel: 0,
            mouse_buttons: 0,
        })
    }
}

/// Frame sent to the UI as data URL
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamFrameEvent {
    pub sender_id: String,
    pub data_url: String,
}

/// Assembled frame of a peer waiting for the render worker
#[derive(Clone)]
struct CompletedRemoteFrame {
    sender_id: String,
    frame_id: u32,
    burst_us: u32,
    total_chunks: u16,
    jpeg_bytes: Arc<Vec<u8>>,
}

/// A complete H.264 access unit received from a peer, delivered to the viewer IN ORDER
#[derive(Clone)]
struct CompletedH264Frame {
    sender_id: String,
    frame_id: u32,
    burst_us: u32,
    total_chunks: u16,
    flags: u8,
    data: Arc<Vec<u8>>,
}

/// One encoded H.264 access unit produced by the local portal helper
struct EncodedH264Frame {
    id: u32,
    flags: u8,
    data: Vec<u8>,
}



/// Packet telling peers whether the user streams
///
/// # Arguments
/// * `user_id` - own user
/// * `cfg` - stream config
///
/// # Returns
/// Packet bytes
pub fn build_stream_state_packet(user_id: &str, cfg: &StreamConfig) -> Vec<u8> {
    let payload = format!("{}:{}", user_id, if cfg.active { 1 } else { 0 });
    let mut pkt = Vec::with_capacity(MAGIC_SSTATE.len() + payload.len());
    pkt.extend_from_slice(MAGIC_SSTATE);
    pkt.extend_from_slice(payload.as_bytes());
    pkt
}

/// Sender id of the streamer's own frames on the local viewer WebSocket, see `StreamRuntime::self_view`
pub const LOCAL_PREVIEW_ID: &str = "local-preview";

/// The streamer watching its own stream
#[derive(Clone)]
pub struct SelfView {
    /// `Some` = the stream's sound is played locally, into these call audio buffers, `stream:<LOCAL_PREVIEW_ID>`
    audio: Option<Arc<Mutex<HashMap<String, VecDeque<f32>>>>>,
}

/// Keyboard/mouse target of a peer's input
pub enum RemotePlayKbm {
    /// Screen sharing in a call: a uinput keyboard/mouse, shared control of the host's desktop
    Uinput,
    /// Remote Play: straight into the game's headless gamescope, exclusive, see `input::ei_injector`
    Ei(Arc<crate::input::ei_injector::EiInjector>),
    /// Remote Play without a libei connection: dropped, a uinput device would type into the host's desktop
    Disabled,
}

/// Shared state of streaming, transport, threads and buffers
struct StreamRuntime {
    transport: Mutex<Option<CallTransport>>,
    stream_stop_tx: Mutex<Option<Arc<AtomicBool>>>,
    receiver_render_stop_tx: Mutex<Option<Arc<AtomicBool>>>,
    remote_frame_tx: watch::Sender<Option<CompletedRemoteFrame>>,
    /// Optional H.264: every completed frame IN ORDER, the decoder needs all of them
    remote_h264_tx: broadcast::Sender<CompletedH264Frame>,
    h264_assemblies: Arc<Mutex<HashMap<String, PeerVideoAssembler>>>,
    stream_child_pids: Arc<Mutex<Vec<u32>>>,
    portal_session_child: Mutex<Option<std::process::Child>>,
    portal_stdin: Mutex<Option<std::process::ChildStdin>>,
    portal_node_id: Mutex<Option<u32>>,
    pub stream_config: Arc<Mutex<StreamConfig>>,
    video_assemblies: Arc<Mutex<HashMap<String, PeerVideoAssembler>>>,
    virtual_devices: Arc<Mutex<HashMap<String, VirtualInputDevice>>>,
    virtual_kbm_devices: Arc<Mutex<HashMap<String, VirtualKbmDevice>>>,
    /// Where the viewer's keyboard/mouse go, see [`RemotePlayKbm`]
    rp_kbm: Mutex<RemotePlayKbm>,
    /// The streamer watches its own stream, `Some`: every frame sent to the viewers is also delivered, unchanged, to
    /// the local viewer WebSocket with the sender id [`LOCAL_PREVIEW_ID`] (call: the streamer's preview, Remote Play:
    /// the host's "watch the stream here" window, which also plays the sound)
    self_view: Arc<Mutex<Option<SelfView>>>,
    /// Self view: when the viewer's cursor position was last passed on, ms, throttles the event
    self_view_cursor_ms: AtomicU64,
    /// Screen sharing: players given automatically to viewer controllers, `"<peer>:<pad>"` -> player, stable
    /// for the session, the streamer's own assignments, `StreamConfig::pad_players` take precedence
    auto_pad_players: Mutex<HashMap<String, u8>>,
    /// Viewer in a call: per streamer, which player, 0-based each of OUR controllers, pad id = local slot is
    /// on the streamer's side, as announced in its `FREAM_SS:` packets
    streamer_pad_players: Mutex<HashMap<String, HashMap<u8, u8>>>,
    /// Viewer in a call: per streamer, which of OUR inputs it accepts, from its `FREAM_SS:` packets
    streamer_input_permissions: Mutex<HashMap<String, InputPermissions>>,
    host_controller_grabber: Mutex<Option<HostControllerGrabber>>,
    /// Remote Play host: the viewer's controllers REPLACE the host's (viewer pad N = Player N+1, sharing the
    /// pre-created Player-1 device) instead of being added after them, physical host pads are grabbed but
    /// not forwarded, off for screen sharing in a call, shared control keeps the additive behaviour
    remote_play_pads: AtomicBool,
    /// Last picture settings sent to the portal helper, `QUALITY:`, `CHROMA:`, `FPS:`, `RES:`, `H264QP:`,
    /// replayed after the capture helper is restarted, codec switch
    sticky_controls: Mutex<HashMap<String, String>>,
    /// Remote Play host audio: `None` = normal screen share, any app / chosen source, `Some(source)` = the
    /// monitor of the game's virtual audio output, see `game_audio::VirtualAudioSink`
    rp_audio_source: Arc<Mutex<Option<String>>>,
    /// Diagnostics: virtual controllers that already logged their first input this session
    logged_pad_inputs: Mutex<std::collections::HashSet<String>>,
    ws_port: AtomicU16,
    ws_started: AtomicBool,
    ws_client_count: Arc<AtomicUsize>,
    net_one_way_us: Arc<AtomicU64>,
    last_probe_sent_ms: AtomicU64,
    /// Host: the last frames sent, so chunks lost on a direct link can be re-sent, `MAGIC_NACK`
    sent_video: Arc<Mutex<VecDeque<SentVideoFrame>>>,
    /// Viewer: automatic quality control, only when the viewer chose "automatic".
    auto_quality: Mutex<Option<AutoQuality>>,
}

/// A frame the host sent recently, kept for re-sending lost chunks
struct SentVideoFrame {
    h264: bool,
    frame_id: u32,
    flags: u8,
    data: Arc<Vec<u8>>,
}

const SENT_VIDEO_KEEP: usize = 16;

/// Helper Method: Keeps the last sent frames for NACK resends
///
/// # Arguments
/// * `buf` - ring of sent frames
/// * `frame` - sent frame
fn remember_sent_frame(buf: &Arc<Mutex<VecDeque<SentVideoFrame>>>, frame: SentVideoFrame) {
    if let Ok(mut q) = buf.lock() {
        if q.len() >= SENT_VIDEO_KEEP {
            q.pop_front();
        }
        q.push_back(frame);
    }
}

/// Helper Method: One video chunk packet, MJPEG: `MAGIC_VIDEO`, H.264: `MAGIC_VIDEO_H264` + flags byte
///
/// # Arguments
/// * `h264` - bool
/// * `uid` - &str
/// * `frame_id` - u32
/// * `idx` - u16
/// * `total` - u16
/// * `flags` - u8
/// * `chunk` - &[u8]
///
/// # Returns
/// Vec<u8>
fn build_video_chunk_packet(h264: bool, uid: &str, frame_id: u32, idx: u16, total: u16, flags: u8, chunk: &[u8]) -> Vec<u8> {
    let magic = if h264 { MAGIC_VIDEO_H264 } else { MAGIC_VIDEO };
    let mut pkt = Vec::with_capacity(magic.len() + uid.len() + 10 + chunk.len());
    pkt.extend_from_slice(magic);
    pkt.extend_from_slice(uid.as_bytes());
    pkt.push(b':');
    pkt.extend_from_slice(&frame_id.to_be_bytes());
    pkt.extend_from_slice(&idx.to_be_bytes());
    pkt.extend_from_slice(&total.to_be_bytes());
    if h264 {
        pkt.push(flags);
    }
    pkt.extend_from_slice(chunk);
    pkt
}

/// Viewer-side automatic quality: adapts the H.264 bitrate resp, the JPEG quality to what the link delivers
/// The decision is sent to the frontend, `fream://stream-auto-quality`, which requests it from the host
/// together with the other picture settings
struct AutoQuality {
    peer: String,
    kbps: u32,
    jpeg_quality: u32,
    clean_secs: u32,
    last_change: std::time::Instant,
    /// Lowest one-way delay seen, baseline for queueing delay
    min_one_way_us: u64,
    /// The viewer's H.264 decoder fell behind since the last control step, reported by the UI
    decoder_lag: bool,
    /// Bitrate ceiling after the decoder fell behind, device-independent: learned, not configured, and
    /// since when it applies. Expires after [`AUTO_DECODER_CAP_FOR`] so a busy moment does not cap forever
    decoder_cap: Option<(u32, std::time::Instant)>,
    /// Hysteresis: when a step up is followed by a step down shortly after, the link sits right at its
    /// limit, the next step up then waits `up_hold`, doubling up to [`AUTO_UP_HOLD_MAX`] instead of
    /// flapping between two levels every few seconds
    last_up: Option<std::time::Instant>,
    last_down: Option<std::time::Instant>,
    up_hold: Duration,
}

const AUTO_KBPS_MIN: u32 = 2000;
const AUTO_DECODER_CAP_FOR: Duration = Duration::from_secs(120);
/// A step down within this time after a step up counts as a failed probe, raises the hold
const AUTO_FAILED_PROBE_WINDOW: Duration = Duration::from_secs(10);
const AUTO_UP_HOLD_MIN: Duration = Duration::from_secs(15);
const AUTO_UP_HOLD_MAX: Duration = Duration::from_secs(120);
/// A step up that survives this long proves the level, the hold is reset
const AUTO_UP_PROVEN_AFTER: Duration = Duration::from_secs(30);
const AUTO_KBPS_MAX_DIRECT: u32 = 40000;
const AUTO_KBPS_MAX_RELAY: u32 = 12000;
const AUTO_JPEG_LADDER: [u32; 8] = [90, 85, 80, 75, 70, 65, 60, 50];

/// Streaming of the own screen and receiving of peers
#[derive(Clone)]
pub struct StreamManager {
    inner: Arc<StreamRuntime>,
}

impl Default for StreamManager {
    fn default() -> Self {
        let (remote_frame_tx, _) = watch::channel(None);
        let (remote_h264_tx, _) = broadcast::channel(64);
        Self {
            inner: Arc::new(StreamRuntime {
                transport: Mutex::new(None),
                stream_stop_tx: Mutex::new(None),
                receiver_render_stop_tx: Mutex::new(None),
                remote_frame_tx,
                remote_h264_tx,
                h264_assemblies: Arc::new(Mutex::new(HashMap::new())),
                stream_child_pids: Arc::new(Mutex::new(Vec::new())),
                portal_session_child: Mutex::new(None),
                portal_stdin: Mutex::new(None),
                portal_node_id: Mutex::new(None),
                stream_config: Arc::new(Mutex::new(StreamConfig::default())),
                video_assemblies: Arc::new(Mutex::new(HashMap::new())),
                virtual_devices: Arc::new(Mutex::new(HashMap::new())),
                virtual_kbm_devices: Arc::new(Mutex::new(HashMap::new())),
                rp_kbm: Mutex::new(RemotePlayKbm::Uinput),
                self_view: Arc::new(Mutex::new(None)),
                self_view_cursor_ms: AtomicU64::new(0),
                auto_pad_players: Mutex::new(HashMap::new()),
                streamer_pad_players: Mutex::new(HashMap::new()),
                streamer_input_permissions: Mutex::new(HashMap::new()),
                host_controller_grabber: Mutex::new(None),
                remote_play_pads: AtomicBool::new(false),
                sticky_controls: Mutex::new(HashMap::new()),
                logged_pad_inputs: Mutex::new(std::collections::HashSet::new()),
                rp_audio_source: Arc::new(Mutex::new(None)),
                ws_port: AtomicU16::new(0),
                ws_started: AtomicBool::new(false),
                ws_client_count: Arc::new(AtomicUsize::new(0)),
                net_one_way_us: Arc::new(AtomicU64::new(2000)),
                last_probe_sent_ms: AtomicU64::new(0),
                sent_video: Arc::new(Mutex::new(VecDeque::new())),
                auto_quality: Mutex::new(None),
            }),
        }
    }
}

/// How `send_to_peer` delivered a packet, or why it could not
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SendRoute {
    Direct,
    Relay,
    NoTransport,
    UnknownPeer,
    NotConnected,
    SendFailed,
}

/// Kind of remote input packet
#[derive(Debug, Clone, Copy)]
enum InputKind {
    Pad,
    Kbm,
    Abs,
}

impl StreamManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Packet belongs to streaming
    ///
    /// # Arguments
    /// * `data` - packet
    ///
    /// # Returns
    /// true for video, audio and stream control packets
    pub fn is_stream_packet(data: &[u8]) -> bool {
        data.starts_with(MAGIC_VIDEO)
            || data.starts_with(MAGIC_SAUDIO)
            || data.starts_with(MAGIC_SSTATE)
            || data.starts_with(MAGIC_RINPUT)
            || data.starts_with(MAGIC_SPING)
            || data.starts_with(MAGIC_SPONG)
            || data.starts_with(MAGIC_BRQ)
            || data.starts_with(MAGIC_QUALITY_REQ)
            || data.starts_with(MAGIC_CODEC_REQ)
            || data.starts_with(MAGIC_VIDEO_H264)
            || data.starts_with(MAGIC_KEYFRAME_REQ)
            || data.starts_with(MAGIC_NACK)
    }

    /// Writes one control line, e.g. `QUALITY:80`, `CONFIG:8000` to the running capture helper's stdin
    ///
    /// # Arguments
    /// * `line` - &str
    ///
    /// # Returns
    /// bool
    pub fn send_portal_control(&self, line: &str) -> bool {
        if let Some((key, _)) = line.split_once(':') {
            if matches!(key, "QUALITY" | "CHROMA" | "FPS" | "RES" | "H264QP") {
                if let Ok(mut sticky) = self.inner.sticky_controls.lock() {
                    sticky.insert(key.to_string(), line.to_string());
                }
            }
        }
        if let Ok(mut stdin_guard) = self.inner.portal_stdin.lock() {
            if let Some(stdin) = stdin_guard.as_mut() {
                let ok = writeln!(stdin, "{}", line).is_ok();
                let _ = stdin.flush();
                return ok;
            }
        }
        false
    }

    /// Remote Play host: stream the audio of this source, the game's virtual output monitor only
    ///
    /// # Arguments
    /// * `source` - Option<String>
    pub fn set_remote_play_audio_source(&self, source: Option<String>) {
        if let Ok(mut r) = self.inner.rp_audio_source.lock() {
            *r = source;
        }
    }

    /// Re-sends the last picture settings to a freshly started portal helper
    pub fn replay_portal_controls(&self) {
        let lines: Vec<String> = self
            .inner
            .sticky_controls
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        for line in lines {
            self.send_portal_control(&line);
        }
    }

    /// Shared stream config
    ///
    /// # Returns
    /// Arc of the config
    pub fn stream_config_arc(&self) -> Arc<Mutex<StreamConfig>> {
        self.inner.stream_config.clone()
    }

    /// Stream config with the local WS port
    ///
    /// # Returns
    /// Copy of the config
    pub fn get_config(&self) -> StreamConfig {
        let port = self.ensure_local_ws_server();
        let mut cfg = self.inner.stream_config.lock().unwrap();
        cfg.ws_port = port;
        cfg.clone()
    }

    /// Activates the Player-1 Guarantee, `EVIOCGRAB` on physical host controllers + pre-creating Player-1 virtual pad
    ///
    /// # Arguments
    /// * `primary_peer_id` - &str
    pub fn activate_player1_guarantee(&self, primary_peer_id: &str) {
        let key = format!("{}:pad0", primary_peer_id);
        // Remote Play: the game runs headless and only accepts Fream's virtual pads (SDL hints in
        // `launch_game`), the host keeps its own controllers for whatever it does meanwhile. So only the
        // Player-1 pad is created, nothing is grabbed
        if self.inner.remote_play_pads.load(Ordering::Relaxed) {
            ensure_player1_pad(&self.inner.virtual_devices, &key);
            return;
        }
        let mut guard = self.inner.host_controller_grabber.lock().unwrap();
        // Already active: keep it, re-grabbing while the old grabber still holds the devices would fail and
        // record the cloaked 000 mode as "original".
        if guard.is_some() {
            return;
        }
        *guard = Some(HostControllerGrabber::activate(self.inner.virtual_devices.clone(), key));
    }

    /// Remote Play host: where the viewer's keyboard/mouse go, `Uinput` again when the session ends
    ///
    /// # Arguments
    /// * `target` - RemotePlayKbm
    pub fn set_remote_play_kbm(&self, target: RemotePlayKbm) {
        *self.inner.rp_kbm.lock().unwrap() = target;
    }

    /// Screen sharing: applies the streamer's picture settings to the running capture helper, the H.264 QP is part of
    /// the codec choice, see `set_screen_stream_codec`
    ///
    /// # Arguments
    /// * `cfg` - &StreamConfig
    pub fn apply_streamer_picture(&self, cfg: &StreamConfig) {
        match cfg.jpeg_quality {
            Some(q) => self.send_portal_control(&format!("QUALITY:{}", q)),
            None => self.send_portal_control("QUALITY:auto"),
        };
        self.send_portal_control(&format!("CHROMA:{}", if cfg.chroma_444 { "444" } else { "420" }));
        self.send_portal_control(&format!("FPS:{}", cfg.max_fps));
        match parse_share_res(&cfg.max_res) {
            Some((w, h)) => self.send_portal_control(&format!("RES:{}x{}", w, h)),
            None => self.send_portal_control("RES:full"),
        };
    }

    /// `FREAM_SS:` packet of this device. Screen sharing in a call additionally tells every viewer which
    /// player each of its controllers is and which inputs it accepts from it:
    /// `<uid>:<0|1>:<peer>/<pad>=<player>,:<peer>=<c|k|m>,`, players 0-based
    ///
    /// # Arguments
    /// * `user_id` - &str
    ///
    /// # Returns
    /// Vec<u8>
    pub fn stream_state_packet(&self, user_id: &str) -> Vec<u8> {
        let cfg = self.inner.stream_config.lock().unwrap().clone();
        let mut pkt = build_stream_state_packet(user_id, &cfg);
        if cfg.active && !self.inner.remote_play_pads.load(Ordering::Relaxed) {
            let list: Vec<String> = self
                .stream_controllers()
                .into_iter()
                .map(|c| format!("{}/{}={}", c.peer_id, c.pad_id, c.player))
                .collect();
            pkt.push(b':');
            pkt.extend_from_slice(list.join(",").as_bytes());
            pkt.push(b':');
            pkt.extend_from_slice(input_permissions_list(&cfg, user_id).as_bytes());
        }
        pkt
    }

    /// Shows the own outgoing stream locally, `None` = off, see `StreamRuntime::self_view`.
    ///
    /// # Arguments
    /// * `view` - Option<SelfView>
    pub fn set_self_view(&self, view: Option<SelfView>) {
        let on = view.is_some();
        *self.inner.self_view.lock().unwrap() = view;
        if on {
            // The local H.264 decoder starts with a keyframe
            self.send_portal_control("KEYFRAME");
        }
    }

    /// Remote Play host: viewer controllers replace the host's, see `remote_play_pads`
    ///
    /// # Arguments
    /// * `on` - bool
    pub fn set_remote_play_pads(&self, on: bool) {
        self.inner.remote_play_pads.store(on, Ordering::Relaxed);
    }

    /// Starts the local Binary WebSocket server, `ws://127.0.0.1:<port>` with `TCP_NODELAY`.
    /// Delivers raw JPEG binary frames + telemetry headers to the viewer window without Base64/Tauri-IPC,
    /// and receives 250 Hz binary controller, any number of players and keyboard/mouse inputs from the viewer window
    ///
    /// # Returns
    /// u16
    pub fn ensure_local_ws_server(&self) -> u16 {
        let existing_port = self.inner.ws_port.load(Ordering::Relaxed);
        if existing_port != 0 {
            return existing_port;
        }

        if self
            .inner
            .ws_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return self.inner.ws_port.load(Ordering::Relaxed);
        }

        let std_listener = match std::net::TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(_) => {
                self.inner.ws_started.store(false, Ordering::SeqCst);
                return 0;
            }
        };
        let _ = std_listener.set_nonblocking(true);
        let port = std_listener.local_addr().map(|a| a.port()).unwrap_or(0);
        self.inner.ws_port.store(port, Ordering::Relaxed);

        let mgr = self.clone();
        tauri::async_runtime::spawn(async move {
            let Ok(listener) = TcpListener::from_std(std_listener) else {
                return;
            };

            // Every viewer window, stream viewer, the streamer's preview, the Remote Play host's own view is served
            // at the same time: each connection runs in its own task. (Serving them one after another blocked every
            // further window until the first one closed: no picture, preview stuck.)
            while let Ok((tcp_stream, _)) = listener.accept().await {
                let _ = tcp_stream.set_nodelay(true);
                let mgr = mgr.clone();
                tokio::spawn(async move {
                    let Ok(ws_stream) = accept_async(tcp_stream).await else {
                        return;
                    };

                    mgr.inner.ws_client_count.fetch_add(1, Ordering::Relaxed);
                    let client_count_ref = mgr.inner.ws_client_count.clone();
                    let mut frame_rx = mgr.inner.remote_frame_tx.subscribe();
                    let mut h264_rx = mgr.inner.remote_h264_tx.subscribe();
                    let net_us_ref = mgr.inner.net_one_way_us.clone();
                    let mgr_in = mgr.clone();

                    let (mut ws_write, mut ws_read) = ws_stream.split();

                    rp_log!("[RP-DIAG] local binary WebSocket client connected (viewer window attached)");

                    // Outbound Task: Push latest raw JPEG + 20-byte telemetry header over TCP_NODELAY WebSocket
                    let write_task = tokio::spawn(async move {
                        let mut logged_first_ws_push = false;
                        loop {
                            // Optional H.264 frames arrive on their own ordered channel, forward them as they come
                            let jpeg_changed = tokio::select! {
                                changed = frame_rx.changed() => {
                                    if changed.is_err() {
                                        break;
                                    }
                                    true
                                }
                                h264 = h264_rx.recv() => {
                                    match h264 {
                                        Ok(f) => {
                                            let sender_bytes = f.sender_id.as_bytes();
                                            let sender_len = sender_bytes.len().min(u16::MAX as usize) as u16;
                                            let net_us = net_us_ref.load(Ordering::Relaxed).min(u32::MAX as u64) as u32;
                                            let mut bin = Vec::with_capacity(20 + sender_len as usize + f.data.len());
                                            bin.extend_from_slice(&f.frame_id.to_be_bytes());
                                            bin.extend_from_slice(&net_us.to_be_bytes());
                                            bin.extend_from_slice(&f.burst_us.to_be_bytes());
                                            bin.extend_from_slice(&f.total_chunks.to_be_bytes());
                                            bin.extend_from_slice(&sender_len.to_be_bytes());
                                            // Header bytes 16..20: frame flags, 0 = JPEG, low nibble 1 = H.264
                                            bin.extend_from_slice(&(f.flags as u32).to_be_bytes());
                                            bin.extend_from_slice(&sender_bytes[..sender_len as usize]);
                                            bin.extend_from_slice(&f.data);
                                            if ws_write.send(Message::Binary(bin.into())).await.is_err() {
                                                break;
                                            }
                                        }
                                        // Lost frames: the viewer sees the frame_id gap and requests a keyframe
                                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                                        Err(broadcast::error::RecvError::Closed) => break,
                                    }
                                    false
                                }
                            };
                            if !jpeg_changed {
                                continue;
                            }
                            let frame_opt = frame_rx.borrow_and_update().clone();
                            let Some(frame) = frame_opt else {
                                continue;
                            };

                            if !logged_first_ws_push {
                                logged_first_ws_push = true;
                                rp_log!(
                                    "[RP-DIAG] forwarding first video frame from sender={} to local viewer WebSocket ({} bytes)",
                                    frame.sender_id,
                                    frame.jpeg_bytes.len()
                                );
                            }

                            let sender_bytes = frame.sender_id.as_bytes();
                            let sender_len = sender_bytes.len().min(u16::MAX as usize) as u16;
                            let net_us =
                                net_us_ref.load(Ordering::Relaxed).min(u32::MAX as u64) as u32;

                            let mut bin = Vec::with_capacity(
                                20 + (sender_len as usize) + frame.jpeg_bytes.len(),
                            );
                            bin.extend_from_slice(&frame.frame_id.to_be_bytes());
                            bin.extend_from_slice(&net_us.to_be_bytes());
                            bin.extend_from_slice(&frame.burst_us.to_be_bytes());
                            bin.extend_from_slice(&frame.total_chunks.to_be_bytes());
                            bin.extend_from_slice(&sender_len.to_be_bytes());
                            // reserved
                            bin.extend_from_slice(&0u32.to_be_bytes());
                            bin.extend_from_slice(&sender_bytes[..sender_len as usize]);
                            bin.extend_from_slice(&frame.jpeg_bytes);

                            if ws_write.send(Message::Binary(bin.into())).await.is_err() {
                                break;
                            }
                        }
                    });

                    // Inbound Task: Receive 250 Hz Binary Controller, 'I' & Keyboard/Mouse, 'K' Inputs
                    while let Some(Ok(msg)) = ws_read.next().await {
                        match msg {
                            Message::Binary(b) => {
                                if b.len() > 31 && b[0] == b'I' {
                                    // Multi-Controller Binary Packet, 31 + t_len bytes:
                                    // [0] = b'I', [1] = t_len, [2] = pad_id, 0..255, [3..31] = 28-byte compact input, [31..31+t_len] = target_user_id
                                    let t_len = b[1] as usize;
                                    let pad_id = b[2];
                                    input_diag::count("viewer.ws_pad");
                                    if b.len() >= 31 + t_len {
                                        if let Ok(target_id) =
                                            std::str::from_utf8(&b[31..31 + t_len])
                                        {
                                            let compact = &b[3..31];
                                            mgr_in
                                                .send_compact_input_bytes(target_id, pad_id, compact)
                                                .await;
                                        }
                                    }
                                } else if b.len() >= 6 && b[0] == b'A' {
                                    // Absolute mouse position, viewer shows its own cursor:
                                    // [0] = b'A', [1] = t_len, [2..4] = x, u16, 0..65535 of the picture width,
                                    // [4..6] = y, u16, [6..6+t_len] = target_id
                                    let t_len = b[1] as usize;
                                    input_diag::count("viewer.ws_abs");
                                    if b.len() >= 6 + t_len {
                                        if let Ok(target_id) = std::str::from_utf8(&b[6..6 + t_len]) {
                                            mgr_in.send_compact_abs_bytes(target_id, [b[2], b[3], b[4], b[5]]).await;
                                        }
                                    }
                                } else if b.len() >= 10 && b[0] == b'K' {
                                    // Keyboard & Mouse Binary Packet:
                                    // [0] = b'K', [1] = t_len, [2..4] = dx, i16, [4..6] = dy, i16, [6..8] = wheel, i16,
                                    // [8] = mouse_btns, u8, [9] = key_str_len, u8, [10..10+t_len] = target_id, [10+t_len..] = comma-separated DOM key codes
                                    let t_len = b[1] as usize;
                                    if b.len() >= 10 + t_len {
                                        let dx = i16::from_be_bytes([b[2], b[3]]);
                                        let dy = i16::from_be_bytes([b[4], b[5]]);
                                        let wheel = i16::from_be_bytes([b[6], b[7]]);
                                        let mbtns = b[8];
                                        if let Ok(target_id) =
                                            std::str::from_utf8(&b[10..10 + t_len])
                                        {
                                            let keys_csv =
                                                std::str::from_utf8(&b[10 + t_len..]).unwrap_or("");
                                            input_diag::count("viewer.ws_kbm");
                                            for code in keys_csv.split(',').filter(|s| !s.is_empty()) {
                                                if dom_code_to_linux_key(code).is_none() {
                                                    input_diag::once(&format!("unmapped-{}", code), || {
                                                        format!("[RP-INPUT] key '{}' has no Linux keycode: not forwarded", code)
                                                    });
                                                }
                                            }
                                            let keycodes: Vec<u16> = keys_csv
                                                .split(',')
                                                .filter(|s| !s.is_empty())
                                                .filter_map(dom_code_to_linux_key)
                                                .take(32)
                                                .collect();
                                            mgr_in
                                                .send_compact_kbm_bytes(
                                                    target_id, dx, dy, wheel, mbtns, &keycodes,
                                                )
                                                .await;
                                        }
                                    }
                                }
                            }
                            Message::Close(_) => break,
                            _ => {}
                        }
                    }

                    write_task.abort();
                    client_count_ref.fetch_sub(1, Ordering::Relaxed);
                });
            }
        });

        port
    }

    /// Sends a pad state to the host
    ///
    /// # Arguments
    /// * `target_user_id` - host
    /// * `pad_id` - pad slot
    /// * `compact_28` - packed pad state
    pub async fn send_compact_input_bytes(
        &self,
        target_user_id: &str,
        pad_id: u8,
        compact_28: &[u8],
    ) {
        let Some(transport) = self.get_transport() else {
            return;
        };
        if compact_28.len() < 28 {
            return;
        }

        // Fast binary wire format v2: FREAM_INP:<our_user_id>:\x01<pad_id><28_bytes>
        let mut pkt = Vec::with_capacity(MAGIC_RINPUT.len() + transport.user_id.len() + 3 + 28);
        pkt.extend_from_slice(MAGIC_RINPUT);
        pkt.extend_from_slice(transport.user_id.as_bytes());
        pkt.push(b':');
        pkt.push(1u8);
        pkt.push(pad_id);
        pkt.extend_from_slice(&compact_28[..28]);

        if compact_28[..28].iter().any(|b| *b != 0) {
            input_diag::count("viewer.tx_pad_pressed");
        }
        self.send_input_to_peer(target_user_id, &pkt, InputKind::Pad).await;
    }

    /// Absolute mouse position for the streaming peer: `FREAM_INP:<our_user_id>:\x03<x:u16><y:u16>`.
    ///
    /// # Arguments
    /// * `target_user_id` - &str
    /// * `xy` - [u8, 4]
    pub async fn send_compact_abs_bytes(&self, target_user_id: &str, xy: [u8; 4]) {
        let Some(transport) = self.get_transport() else {
            return;
        };
        let mut pkt = Vec::with_capacity(MAGIC_RINPUT.len() + transport.user_id.len() + 6);
        pkt.extend_from_slice(MAGIC_RINPUT);
        pkt.extend_from_slice(transport.user_id.as_bytes());
        pkt.push(b':');
        pkt.push(3u8);
        pkt.extend_from_slice(&xy);
        self.send_input_to_peer(target_user_id, &pkt, InputKind::Abs).await;
    }

    /// Sends keyboard and mouse to the host
    ///
    /// # Arguments
    /// * `target_user_id` - host
    /// * `dx` - mouse x move
    /// * `dy` - mouse y move
    /// * `wheel` - wheel steps
    /// * `mouse_buttons` - button bits
    /// * `linux_keycodes` - pressed keys
    pub async fn send_compact_kbm_bytes(
        &self,
        target_user_id: &str,
        dx: i16,
        dy: i16,
        wheel: i16,
        mouse_buttons: u8,
        linux_keycodes: &[u16],
    ) {
        let Some(transport) = self.get_transport() else {
            return;
        };
        let k_count = linux_keycodes.len().min(32) as u8;

        // Fast binary wire format for KBM:
        // FREAM_INP:<our_user_id>:\x02<dx:i16><dy:i16><wheel:i16><mbtns:u8><k_count:u8><keycodes:u16>
        let mut pkt = Vec::with_capacity(
            MAGIC_RINPUT.len() + transport.user_id.len() + 10 + (k_count as usize) * 2,
        );
        pkt.extend_from_slice(MAGIC_RINPUT);
        pkt.extend_from_slice(transport.user_id.as_bytes());
        pkt.push(b':');
        pkt.push(2u8);
        pkt.extend_from_slice(&dx.to_be_bytes());
        pkt.extend_from_slice(&dy.to_be_bytes());
        pkt.extend_from_slice(&wheel.to_be_bytes());
        pkt.push(mouse_buttons);
        pkt.push(k_count);
        for &kc in &linux_keycodes[..k_count as usize] {
            pkt.extend_from_slice(&kc.to_be_bytes());
        }

        if k_count > 0 {
            input_diag::count("viewer.tx_kbm_keys_held");
        }
        self.send_input_to_peer(target_user_id, &pkt, InputKind::Kbm).await;
    }

    /// Sends a live bitrate/quality change request to `target_user_id`, used by Remote Play, where the
    /// WATCHING device, not the streaming host decides quality, directly from the stream window
    ///
    /// # Arguments
    /// * `target_user_id` - &str
    /// * `kbps` - u32
    pub async fn send_bitrate_request(&self, target_user_id: &str, kbps: u32) {
        let Some(transport) = self.get_transport() else {
            return;
        };
        let payload = format!("{}:{}", transport.user_id, kbps);
        let mut pkt = Vec::with_capacity(MAGIC_BRQ.len() + payload.len());
        pkt.extend_from_slice(MAGIC_BRQ);
        pkt.extend_from_slice(payload.as_bytes());
        self.send_to_peer(target_user_id, &pkt).await;
    }

    /// Asks the streaming peer for a fixed JPEG quality, `None` = derived from the bitrate and
    /// optionally full chroma resolution, 4:4:4
    ///
    /// # Arguments
    /// * `target_user_id` - &str
    /// * `jpeg_quality` - Option<u32>
    /// * `chroma_444` - bool
    /// * `max_fps` - u32
    /// * `max_res` - Option<(u32, u32)>
    pub async fn send_quality_request(
        &self,
        target_user_id: &str,
        jpeg_quality: Option<u32>,
        chroma_444: bool,
        max_fps: u32,
        max_res: Option<(u32, u32)>,
    ) {
        let Some(transport) = self.get_transport() else {
            return;
        };
        let res = max_res
            .filter(|(w, h)| *w >= 320 && *h >= 180)
            .map(|(w, h)| format!("{}x{}", w, h))
            .unwrap_or_else(|| "full".to_string());
        let q = jpeg_quality
            .map(|q| q.clamp(10, 100).to_string())
            .unwrap_or_else(|| "auto".to_string());
        let payload = format!(
            "{}:{}:{}:{}:{}",
            transport.user_id,
            q,
            if chroma_444 { "444" } else { "420" },
            max_fps.min(1000),
            res
        );
        let mut pkt = Vec::with_capacity(MAGIC_QUALITY_REQ.len() + payload.len());
        pkt.extend_from_slice(MAGIC_QUALITY_REQ);
        pkt.extend_from_slice(payload.as_bytes());
        self.send_to_peer(target_user_id, &pkt).await;
    }

    /// Asks the streaming peer, Remote Play host to switch the running stream to `codec`.
    ///
    /// # Arguments
    /// * `target_user_id` - &str
    /// * `codec` - &str
    /// * `h264_qp` - u32
    pub async fn send_codec_request(&self, target_user_id: &str, codec: &str, h264_qp: u32) {
        let Some(transport) = self.get_transport() else {
            return;
        };
        let codec = if codec == "h264" { "h264" } else { "jpeg" };
        let payload = format!("{}:{}:{}", transport.user_id, codec, h264_qp.min(51));
        let mut pkt = Vec::with_capacity(MAGIC_CODEC_REQ.len() + payload.len());
        pkt.extend_from_slice(MAGIC_CODEC_REQ);
        pkt.extend_from_slice(payload.as_bytes());
        self.send_to_peer(target_user_id, &pkt).await;
    }

    /// Stops only the video pipeline, portal helper + reader threads and keeps everything else, virtual
    /// controllers, keyboard/mouse, controller grab, so the game doesn't see devices disappear, used for
    /// restarting the pipeline with another codec, blocking, waits up to 1 s for the helper to exit
    pub fn stop_video_pipeline(&self) {
        if let Ok(mut guard) = self.inner.stream_stop_tx.lock() {
            if let Some(old_stop) = guard.take() {
                old_stop.store(true, Ordering::Relaxed);
            }
        }
        if let Ok(mut stdin_guard) = self.inner.portal_stdin.lock() {
            if let Some(mut stdin) = stdin_guard.take() {
                let _ = writeln!(stdin, "STOP");
                let _ = stdin.flush();
            }
        }
        kill_tracked_stream_pids(&self.inner.stream_child_pids);
        let child = self.inner.portal_session_child.lock().ok().and_then(|mut g| g.take());
        if let Some(mut child) = child {
            // Let the helper end its portal session cleanly, then make sure it is gone
            for _ in 0..20 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Asks the streaming peer for a fresh H.264 keyframe, viewer lost a frame or, restarted its decoder
    ///
    /// # Arguments
    /// * `target_user_id` - &str
    pub async fn send_keyframe_request(&self, target_user_id: &str) {
        let Some(transport) = self.get_transport() else {
            return;
        };
        if target_user_id == LOCAL_PREVIEW_ID {
            // The streamer's own preview / viewer window, self view
            self.send_portal_control("KEYFRAME");
            return;
        }
        let mut pkt = Vec::with_capacity(MAGIC_KEYFRAME_REQ.len() + transport.user_id.len());
        pkt.extend_from_slice(MAGIC_KEYFRAME_REQ);
        pkt.extend_from_slice(transport.user_id.as_bytes());
        self.send_to_peer(target_user_id, &pkt).await;
    }

    /// Helper Method: Sends a packet direct or through the relay
    ///
    /// # Arguments
    /// * `target_user_id` - peer
    /// * `pkt` - packet
    ///
    /// # Returns
    /// Route the packet took
    async fn send_to_peer(&self, target_user_id: &str, pkt: &[u8]) -> SendRoute {
        let Some(transport) = self.get_transport() else {
            return SendRoute::NoTransport;
        };
        let peers_guard = transport.peers.read().await;
        let Some(peer) = peers_guard.get(target_user_id) else {
            return SendRoute::UnknownPeer;
        };
        if peer.connected {
            let Some(ep) = peer.endpoint else { return SendRoute::NotConnected };
            match transport.udp_socket.send_to(pkt, ep).await {
                Ok(_) => SendRoute::Direct,
                Err(_) => SendRoute::SendFailed,
            }
        } else if peer.relayed {
            match transport.ws_outbound_tx.send(build_relay_message(
                &transport.user_id,
                target_user_id,
                &transport.network_id,
                pkt,
            )) {
                Ok(_) => SendRoute::Relay,
                Err(_) => SendRoute::SendFailed,
            }
        } else {
            SendRoute::NotConnected
        }
    }

    /// Helper Method: Viewer input to the host, counted per route for the session log, see `input_diag`
    ///
    /// # Arguments
    /// * `target_user_id` - &str
    /// * `pkt` - &[u8]
    /// * `kind` - InputKind
    async fn send_input_to_peer(&self, target_user_id: &str, pkt: &[u8], kind: InputKind) {
        let route = self.send_to_peer(target_user_id, pkt).await;
        input_diag::count(match (kind, route) {
            (InputKind::Pad, SendRoute::Direct) => "viewer.tx_pad_direct",
            (InputKind::Pad, SendRoute::Relay) => "viewer.tx_pad_relay",
            (InputKind::Kbm, SendRoute::Direct) => "viewer.tx_kbm_direct",
            (InputKind::Kbm, SendRoute::Relay) => "viewer.tx_kbm_relay",
            (InputKind::Abs, SendRoute::Direct) => "viewer.tx_abs_direct",
            (InputKind::Abs, SendRoute::Relay) => "viewer.tx_abs_relay",
            (_, SendRoute::NoTransport) => "viewer.tx_drop_no_connection",
            (_, SendRoute::UnknownPeer) => "viewer.tx_drop_unknown_host",
            (_, SendRoute::NotConnected) => "viewer.tx_drop_host_not_reachable",
            (_, SendRoute::SendFailed) => "viewer.tx_send_failed",
        });
        if !matches!(route, SendRoute::Direct | SendRoute::Relay) {
            let known: Vec<String> = match self.get_transport() {
                Some(t) => t.peers.read().await.keys().cloned().collect(),
                None => Vec::new(),
            };
            input_diag::once(&format!("tx-drop-{:?}", route), || {
                format!("[RP-INPUT] input to {} not sent: {:?} (known peers: {:?})", target_user_id, route, known)
            });
        }
    }

    /// Uses the transport of a call for streaming
    ///
    /// # Arguments
    /// * `transport` - call transport
    pub fn attach_session(&self, transport: CallTransport) {
        apply_low_latency_udp_qos(transport.udp_socket.as_raw_fd());
        let port = self.ensure_local_ws_server();
        {
            let mut scfg = self.inner.stream_config.lock().unwrap();
            scfg.active = false;
            scfg.watching_peer_id = None;
            scfg.ws_port = port;
        }
        self.inner.video_assemblies.lock().unwrap().clear();
        self.inner.virtual_devices.lock().unwrap().clear();
        self.inner.virtual_kbm_devices.lock().unwrap().clear();
        *self.inner.host_controller_grabber.lock().unwrap() = None;
        // New session: additive, call pad behaviour until Remote Play explicitly switches it on
        self.inner.remote_play_pads.store(false, Ordering::Relaxed);
        if let Ok(mut sticky) = self.inner.sticky_controls.lock() {
            sticky.clear();
        }
        if let Ok(mut seen) = self.inner.logged_pad_inputs.lock() {
            seen.clear();
        }
        if let Ok(mut source) = self.inner.rp_audio_source.lock() {
            *source = None;
        }
        *self.inner.rp_kbm.lock().unwrap() = RemotePlayKbm::Uinput;
        *self.inner.self_view.lock().unwrap() = None;
        self.inner.auto_pad_players.lock().unwrap().clear();
        *self.inner.transport.lock().unwrap() = Some(transport);
    }

    /// Forgets the transport when the call ends
    pub fn detach_session(&self) {
        *self.inner.transport.lock().unwrap() = None;
        *self.inner.rp_kbm.lock().unwrap() = RemotePlayKbm::Uinput;
        *self.inner.self_view.lock().unwrap() = None;
        self.inner.auto_pad_players.lock().unwrap().clear();
        self.stop_stream_engine();
        if let Ok(mut rguard) = self.inner.receiver_render_stop_tx.lock() {
            if let Some(rstop) = rguard.take() {
                rstop.store(true, Ordering::Relaxed);
            }
        }
        *self.inner.portal_node_id.lock().unwrap() = None;
        if let Ok(mut pguard) = self.inner.portal_session_child.lock() {
            if let Some(mut child) = pguard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        *self.inner.host_controller_grabber.lock().unwrap() = None;
        self.inner.virtual_devices.lock().unwrap().clear();
        self.inner.virtual_kbm_devices.lock().unwrap().clear();
        self.inner.video_assemblies.lock().unwrap().clear();
        if let Ok(mut scfg) = self.inner.stream_config.lock() {
            scfg.active = false;
            scfg.watching_peer_id = None;
        }
    }

    /// Helper Method: Starts the render worker once
    ///
    /// # Arguments
    /// * `app` - app handle for frame events
    fn ensure_receiver_render_worker(&self, app: &AppHandle) {
        let mut guard = self.inner.receiver_render_stop_tx.lock().unwrap();
        if guard.is_some() {
            return;
        }
        let stop_flag = Arc::new(AtomicBool::new(false));
        *guard = Some(stop_flag.clone());

        let mut rx = self.inner.remote_frame_tx.subscribe();
        let ws_clients = self.inner.ws_client_count.clone();
        let app_clone = app.clone();

        tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                if ws_clients.load(Ordering::Relaxed) > 0 {
                    let _ = rx.borrow_and_update();
                    continue;
                }
                let frame_opt = rx.borrow_and_update().clone();
                if let Some(frame) = frame_opt {
                    let data_url = format!(
                        "data:image/jpeg;base64,{}",
                        base64_encode(&frame.jpeg_bytes)
                    );
                    let _ = app_clone.emit(
                        "fream://stream-remote-frame",
                        StreamFrameEvent {
                            sender_id: frame.sender_id,
                            data_url,
                        },
                    );
                }
            }
        });
    }

    /// Transport of the call
    ///
    /// # Returns
    /// Transport, None outside a call
    pub fn get_transport(&self) -> Option<CallTransport> {
        self.inner.transport.lock().unwrap().clone()
    }

    /// Sends a packet to all peers
    ///
    /// # Arguments
    /// * `pkt` - packet
    pub async fn broadcast_packet(&self, pkt: &[u8]) {
        let Some(transport) = self.get_transport() else {
            return;
        };
        let peers_guard = transport.peers.read().await;
        for peer in peers_guard.values() {
            if peer.connected {
                if let Some(ep) = peer.endpoint {
                    let _ = transport.udp_socket.send_to(pkt, ep).await;
                }
            } else if peer.relayed {
                let _ = transport.ws_outbound_tx.send(build_relay_message(
                    &transport.user_id,
                    &peer.user_id,
                    &transport.network_id,
                    pkt,
                ));
            }
        }
    }

    /// Helper Method: Asks a sender for missing packets
    ///
    /// # Arguments
    /// * `sender_id` - sender
    /// * `is_h264` - H264 or JPEG stream
    /// * `nacks` - frame and missing packet indexes
    async fn send_nacks(&self, sender_id: &str, is_h264: bool, nacks: &[(u32, Vec<u16>)]) {
        let Some(transport) = self.get_transport() else { return };
        for (frame_id, missing) in nacks {
            let mut pkt = Vec::with_capacity(MAGIC_NACK.len() + transport.user_id.len() + 8 + missing.len() * 2);
            pkt.extend_from_slice(MAGIC_NACK);
            pkt.extend_from_slice(transport.user_id.as_bytes());
            pkt.push(b':');
            pkt.push(if is_h264 { 1 } else { 0 });
            pkt.extend_from_slice(&frame_id.to_be_bytes());
            pkt.extend_from_slice(&(missing.len() as u16).to_be_bytes());
            for idx in missing {
                pkt.extend_from_slice(&idx.to_be_bytes());
            }
            self.send_to_peer(sender_id, &pkt).await;
        }
    }

    /// Helper Method: Host: re-sends the chunks a viewer reported missing, only frames still in `sent_video`
    ///
    /// # Arguments
    /// * `transport` - &CallTransport
    /// * `payload` - &[u8]
    async fn handle_nack(&self, transport: &CallTransport, payload: &[u8]) {
        let Some(colon) = payload.iter().position(|&b| b == b':') else { return };
        let Ok(viewer) = std::str::from_utf8(&payload[..colon]) else { return };
        let rest = &payload[colon + 1..];
        if rest.len() < 7 || !transport.peers.read().await.contains_key(viewer) {
            return;
        }
        let h264 = rest[0] == 1;
        let frame_id = u32::from_be_bytes([rest[1], rest[2], rest[3], rest[4]]);
        let count = u16::from_be_bytes([rest[5], rest[6]]) as usize;
        let idx_bytes = &rest[7..];
        if idx_bytes.len() < count * 2 {
            return;
        }
        let frame = {
            let q = self.inner.sent_video.lock().unwrap();
            q.iter()
                .find(|f| f.frame_id == frame_id && f.h264 == h264)
                .map(|f| (f.flags, f.data.clone()))
        };
        let Some((flags, data)) = frame else { return };
        let total = data.len().div_ceil(VIDEO_CHUNK_SIZE) as u16;
        for i in 0..count {
            let idx = u16::from_be_bytes([idx_bytes[i * 2], idx_bytes[i * 2 + 1]]);
            if idx >= total {
                continue;
            }
            let start = idx as usize * VIDEO_CHUNK_SIZE;
            let chunk = &data[start..(start + VIDEO_CHUNK_SIZE).min(data.len())];
            let pkt = build_video_chunk_packet(h264, &transport.user_id, frame_id, idx, total, flags, chunk);
            self.send_to_peer(viewer, &pkt).await;
        }
    }

    /// Helper Method: Viewer: one step of the automatic quality control, about once per second, per measured window
    ///
    /// # Arguments
    /// * `app` - &AppHandle
    /// * `sender_id` - &str
    /// * `is_h264` - bool
    /// * `w` - &RecvWindow
    /// * `secs` - f64
    /// * `relayed` - bool
    fn run_auto_quality(&self, app: &AppHandle, sender_id: &str, is_h264: bool, w: &RecvWindow, secs: f64, relayed: bool) {
        let one_way = self.inner.net_one_way_us.load(Ordering::Relaxed);
        let mut guard = self.inner.auto_quality.lock().unwrap();
        let Some(aq) = guard.as_mut() else { return };
        if aq.peer != sender_id {
            return;
        }
        aq.min_one_way_us = if aq.min_one_way_us == 0 { one_way } else { aq.min_one_way_us.min(one_way) };
        let fps = w.frames as f64 / secs.max(0.1);
        let frame_interval_us = if fps >= 1.0 { 1e6 / fps } else { 1e6 };
        let burst_avg_us = if w.frames > 0 { w.burst_us_sum as f64 / w.frames as f64 } else { 0.0 };
        let loss = if w.chunks > 0 { w.nack_chunks as f64 / w.chunks as f64 } else { 0.0 };
        let queue_us = one_way.saturating_sub(aq.min_one_way_us);
        let queue_limit_us = if relayed { 150_000 } else { 25_000 };

        if aq.decoder_cap.is_some_and(|(_, since)| since.elapsed() >= AUTO_DECODER_CAP_FOR) {
            aq.decoder_cap = None;
        }
        let decoder_lag = std::mem::take(&mut aq.decoder_lag) && is_h264;

        let mut reason: Option<String> = None;
        if w.expired >= 2 {
            reason = Some(format!("{} incomplete frames", w.expired));
        } else if decoder_lag {
            // This device cannot decode the current bitrate in time: remember a ceiling slightly below it
            let cap = ((aq.kbps as f64 * 0.85) as u32).max(AUTO_KBPS_MIN);
            aq.decoder_cap = Some((cap, std::time::Instant::now()));
            reason = Some(format!("decoder lagging, capping at {} kbps for {} s", cap, AUTO_DECODER_CAP_FOR.as_secs()));
        } else if loss > 0.03 {
            reason = Some(format!("{:.1}% packet loss", loss * 100.0));
        } else if w.frames >= 5 && burst_avg_us > frame_interval_us * 0.85 {
            reason = Some(format!("link saturated (transfer {:.0} ms per frame)", burst_avg_us / 1000.0));
        } else if queue_us > queue_limit_us {
            reason = Some(format!("delay rising (+{} ms)", queue_us / 1000));
        }

        let link_max = if relayed { AUTO_KBPS_MAX_RELAY } else { AUTO_KBPS_MAX_DIRECT };
        let max_kbps = aq.decoder_cap.map_or(link_max, |(cap, _)| cap.min(link_max));
        let (old_kbps, old_q) = (aq.kbps, aq.jpeg_quality);
        let ladder_pos = AUTO_JPEG_LADDER.iter().position(|&q| q <= aq.jpeg_quality).unwrap_or(AUTO_JPEG_LADDER.len() - 1);
        // Only the parameter of the codec being measured is adapted: an MJPEG phase must not drag the H.264
        // bitrate down, and vice versa, otherwise switching codecs starts at the floor
        // A step up that held long enough resets the hysteresis
        if aq.last_up.is_some_and(|t| t.elapsed() >= AUTO_UP_PROVEN_AFTER)
            && aq.last_down.is_none_or(|d| aq.last_up.is_some_and(|u| d < u))
        {
            aq.up_hold = Duration::ZERO;
        }
        let up_allowed = aq.last_down.is_none_or(|d| d.elapsed() >= aq.up_hold);
        // Some(true) = up
        let mut direction: Option<bool> = None;
        let decision = if let Some(r) = reason {
            aq.clean_secs = 0;
            if aq.last_change.elapsed() < Duration::from_millis(900) {
                None
            } else {
                direction = Some(false);
                if is_h264 {
                    aq.kbps = ((aq.kbps as f64 * 0.7) as u32).max(AUTO_KBPS_MIN);
                } else {
                    let steps = if w.expired > 5 { 2 } else { 1 };
                    aq.jpeg_quality = AUTO_JPEG_LADDER[(ladder_pos + steps).min(AUTO_JPEG_LADDER.len() - 1)];
                }
                Some(format!("down: {}", r))
            }
        } else {
            aq.clean_secs += 1;
            let needed = if is_h264 { 3 } else { 4 };
            if aq.clean_secs >= needed && aq.last_change.elapsed() >= Duration::from_secs(2) && up_allowed {
                aq.clean_secs = 0;
                direction = Some(true);
                if is_h264 {
                    aq.kbps = ((aq.kbps as f64 * 1.08) as u32 + 300).min(max_kbps);
                } else {
                    aq.jpeg_quality = AUTO_JPEG_LADDER[ladder_pos.saturating_sub(1)];
                }
                Some("up: link is clean".to_string())
            } else {
                None
            }
        };
        if aq.kbps > max_kbps {
            aq.kbps = max_kbps;
        }
        let changed = if is_h264 {
            (aq.kbps as i64 - old_kbps as i64).unsigned_abs() * 20 >= old_kbps as u64
        } else {
            aq.jpeg_quality != old_q
        };
        if !changed {
            aq.kbps = old_kbps.min(max_kbps);
            aq.jpeg_quality = old_q;
            return;
        }
        let now = std::time::Instant::now();
        let mut decision = decision;
        match direction {
            Some(true) => aq.last_up = Some(now),
            Some(false) => {
                if aq.last_up.is_some_and(|u| u.elapsed() < AUTO_FAILED_PROBE_WINDOW) {
                    aq.up_hold = (aq.up_hold * 2).clamp(AUTO_UP_HOLD_MIN, AUTO_UP_HOLD_MAX);
                    if let Some(d) = decision.as_mut() {
                        d.push_str(&format!(", level above is at the limit: next step up in {} s", aq.up_hold.as_secs()));
                    }
                }
                aq.last_down = Some(now);
            }
            None => {}
        }
        aq.last_change = now;
        let (kbps, q) = (aq.kbps, aq.jpeg_quality);
        drop(guard);
        rp_log!(
            "[RP-AUTO] {} -> {} ({}) | link={} fps={:.0} loss={:.1}% expired={} transfer={:.1} ms queue={} ms",
            if is_h264 { "bitrate" } else { "JPEG quality" },
            if is_h264 { format!("{} kbps", kbps) } else { format!("q{}", q) },
            decision.unwrap_or_default(),
            if relayed { "relay" } else { "direct" },
            fps,
            loss * 100.0,
            w.expired,
            burst_avg_us / 1000.0,
            queue_us / 1000
        );
        let _ = app.emit(
            "fream://stream-auto-quality",
            serde_json::json!({ "peerId": sender_id, "codec": if is_h264 { "h264" } else { "jpeg" }, "kbps": kbps, "jpegQuality": q }),
        );
    }

    /// Viewer: switches the automatic quality on (`Some(peer)`) or off, `None`
    ///
    /// # Arguments
    /// * `peer` - Option<String>
    /// * `start_kbps` - u32
    /// * `start_jpeg_quality` - u32
    pub fn set_auto_quality(&self, peer: Option<String>, start_kbps: u32, start_jpeg_quality: u32) {
        let mut guard = self.inner.auto_quality.lock().unwrap();
        *guard = peer.map(|peer| AutoQuality {
            peer,
            kbps: start_kbps.clamp(AUTO_KBPS_MIN, AUTO_KBPS_MAX_DIRECT),
            jpeg_quality: start_jpeg_quality.clamp(50, 90),
            clean_secs: 0,
            last_change: std::time::Instant::now(),
            min_one_way_us: 0,
            decoder_lag: false,
            decoder_cap: None,
            last_up: None,
            last_down: None,
            up_hold: Duration::ZERO,
        });
    }

    /// Viewer: the H.264 decoder of this device fell behind, reported by the UI, the next automatic
    /// quality step lowers the bitrate and remembers a ceiling for a while
    ///
    /// # Arguments
    /// * `peer` - &str
    pub fn report_decoder_lag(&self, peer: &str) {
        if let Some(aq) = self.inner.auto_quality.lock().unwrap().as_mut() {
            if aq.peer == peer {
                aq.decoder_lag = true;
            }
        }
    }

    /// Handles a streaming packet of a peer
    ///
    /// # Arguments
    /// * `data` - packet
    /// * `audio_jitter_buffers` - audio buffers per sender
    /// * `app` - app handle for events
    pub async fn handle_incoming_packet(
        &self,
        data: &[u8],
        audio_jitter_buffers: &Arc<Mutex<HashMap<String, VecDeque<f32>>>>,
        app: &AppHandle,
    ) {
        let Some(transport) = self.get_transport() else {
            return;
        };
        let now_ms = now_millis();
        let now_us = now_micros();

        if data.starts_with(MAGIC_RINPUT) {
            let body = &data[MAGIC_RINPUT.len()..];
            if let Some(colon_pos) = body.iter().position(|&b| b == b':') {
                let sender_id = match std::str::from_utf8(&body[..colon_pos]) {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let raw_payload = &body[colon_pos + 1..];

                // The same rules the viewer was told in our `FREAM_SS:` packets, `InputPermissions::of`
                let (stream_active, perms) = {
                    let cfg = self.inner.stream_config.lock().unwrap();
                    (cfg.active, InputPermissions::of(&cfg, sender_id, sender_id == transport.user_id))
                };
                let mouse_allowed = perms.mouse;

                if !stream_active || perms == InputPermissions::default() {
                    input_diag::count(if !stream_active { "host.drop_stream_inactive" } else { "host.drop_input_off" });
                    input_diag::once("drop-off", || {
                        format!(
                            "[RP-INPUT] dropping input from {}: stream active={} permissions={:?} (allowed peers: {:?})",
                            sender_id,
                            stream_active,
                            perms,
                            self.inner.stream_config.lock().unwrap().peer_input_modes
                        )
                    });
                    self.release_peer_controllers(Some(sender_id));
                    if let Ok(mut kbms) = self.inner.virtual_kbm_devices.lock() {
                        kbms.remove(sender_id);
                    }
                    return;
                }

                let allow_controller = perms.controller;
                let allow_kbm = perms.keyboard;

                match raw_payload.first().copied() {
                    Some(1u8) if raw_payload.len() >= 30 => {
                        // Binary v2 Multi-Controller packet: \x01<pad_id><28_bytes>
                        if allow_controller {
                            let pad_id = raw_payload[1];
                            if let Some(payload) =
                                RemoteInputPayload::from_compact_binary(pad_id, &raw_payload[2..30])
                            {
                                input_diag::count("host.rx_pad");
                                if !payload.is_neutral() {
                                    input_diag::count("host.rx_pad_pressed");
                                    input_diag::once(&format!("rx-pad-{}", pad_id), || {
                                        format!(
                                            "[RP-INPUT] first controller press from {} pad {} (buttons={:#x} lx={} ly={} lt={} rt={})",
                                            sender_id, pad_id, payload.buttons, payload.lx, payload.ly, payload.lt, payload.rt
                                        )
                                    });
                                }
                                self.route_controller(&transport.user_id, sender_id, pad_id, &payload);
                            }
                        } else {
                            input_diag::count("host.drop_pad_not_allowed");
                        }
                    }
                    Some(0u8) if raw_payload.len() >= 29 => {
                        // Legacy Binary v1 Controller packet: \x00<28_bytes>
                        if allow_controller {
                            if let Some(payload) =
                                RemoteInputPayload::from_compact_binary(0, &raw_payload[1..29])
                            {
                                self.route_controller(&transport.user_id, sender_id, 0, &payload);
                            }
                        }
                    }
                    Some(3u8) if raw_payload.len() >= 5 => {
                        // Absolute mouse position: \x03<x:u16><y:u16>, 0..65535 = whole picture
                        if allow_kbm && mouse_allowed {
                            input_diag::count("host.rx_mouse_abs");
                            let nx = u16::from_be_bytes([raw_payload[1], raw_payload[2]]) as f32 / 65535.0;
                            let ny = u16::from_be_bytes([raw_payload[3], raw_payload[4]]) as f32 / 65535.0;
                            if let RemotePlayKbm::Ei(ei) = &*self.inner.rp_kbm.lock().unwrap() {
                                ei.move_absolute(nx, ny);
                            }
                            // Self view: the picture has no cursor, so the window draws the viewer's, max. 60/s
                            let watching_self = self.inner.self_view.lock().map(|v| v.is_some()).unwrap_or(false);
                            let last = self.inner.self_view_cursor_ms.load(Ordering::Relaxed);
                            if watching_self && now_ms.saturating_sub(last) >= 16 {
                                self.inner.self_view_cursor_ms.store(now_ms, Ordering::Relaxed);
                                let _ = app.emit("fream://viewer-cursor", serde_json::json!({ "x": nx, "y": ny }));
                            }
                        }
                    }
                    Some(2u8) if raw_payload.len() >= 9 && !allow_kbm => {
                        input_diag::count("host.drop_kbm_not_allowed");
                    }
                    Some(2u8) if raw_payload.len() >= 9 => {
                        // Binary v2 Keyboard & Mouse packet:
                        // \x02<dx:i16><dy:i16><wheel:i16><mbtns:u8><k_count:u8><keycodes:u16>
                        if allow_kbm {
                            let dx = i16::from_be_bytes([raw_payload[1], raw_payload[2]]) as i32;
                            let dy = i16::from_be_bytes([raw_payload[3], raw_payload[4]]) as i32;
                            let wheel = i16::from_be_bytes([raw_payload[5], raw_payload[6]]) as i32;
                            let mbtns = raw_payload[7];
                            let k_count = raw_payload[8] as usize;
                            let mut keycodes = Vec::with_capacity(k_count.min(32));
                            let kc_bytes = &raw_payload[9..];
                            for chunk in kc_bytes.chunks_exact(2).take(k_count.min(32)) {
                                keycodes.push(u16::from_be_bytes([chunk[0], chunk[1]]));
                            }
                            input_diag::count("host.rx_kbm");
                            if !keycodes.is_empty() {
                                input_diag::count("host.rx_kbm_keys_held");
                                input_diag::once("rx-key", || {
                                    format!("[RP-INPUT] first key press from {} (linux keycodes {:?})", sender_id, keycodes)
                                });
                            }
                            if mbtns != 0 {
                                input_diag::count("host.rx_mouse_buttons_held");
                            }
                            self.apply_kbm_payload(
                                sender_id,
                                &keycodes,
                                dx,
                                dy,
                                wheel,
                                mbtns,
                                mouse_allowed,
                            );
                        }
                    }
                    _ => {
                        input_diag::count("host.rx_json");
                        // JSON fallback
                        if let Ok(payload) =
                            serde_json::from_slice::<RemoteInputPayload>(raw_payload)
                        {
                            if allow_controller {
                                self.route_controller(&transport.user_id, sender_id, payload.pad_id, &payload);
                            }
                            if allow_kbm
                                && (!payload.keys.is_empty()
                                || payload.mouse_dx != 0
                                || payload.mouse_dy != 0
                                || payload.mouse_wheel != 0
                                || payload.mouse_buttons != 0)
                            {
                                let keycodes: Vec<u16> = payload
                                    .keys
                                    .iter()
                                    .filter_map(|k| dom_code_to_linux_key(k))
                                    .collect();
                                self.apply_kbm_payload(
                                    sender_id,
                                    &keycodes,
                                    payload.mouse_dx,
                                    payload.mouse_dy,
                                    payload.mouse_wheel,
                                    payload.mouse_buttons,
                                    mouse_allowed,
                                );
                            }
                        }
                    }
                }
            }
        } else if data.starts_with(MAGIC_SPING) {
            let body = &data[MAGIC_SPING.len()..];
            if let Some(colon_pos) = body.iter().position(|&b| b == b':') {
                let sender_id = match std::str::from_utf8(&body[..colon_pos]) {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let ts_bytes = &body[colon_pos + 1..];
                if ts_bytes.len() >= 8 {
                    let mut pong = Vec::with_capacity(MAGIC_SPONG.len() + 8);
                    pong.extend_from_slice(MAGIC_SPONG);
                    pong.extend_from_slice(&ts_bytes[..8]);
                    self.send_to_peer(sender_id, &pong).await;
                }
            }
        } else if data.starts_with(MAGIC_SPONG) {
            let ts_bytes = &data[MAGIC_SPONG.len()..];
            if ts_bytes.len() >= 8 {
                let sent_us = u64::from_be_bytes([
                    ts_bytes[0],
                    ts_bytes[1],
                    ts_bytes[2],
                    ts_bytes[3],
                    ts_bytes[4],
                    ts_bytes[5],
                    ts_bytes[6],
                    ts_bytes[7],
                ]);
                let rtt_us = now_us.saturating_sub(sent_us);
                if rtt_us < 2_000_000 {
                    let one_way = rtt_us / 2;
                    let prev = self.inner.net_one_way_us.load(Ordering::Relaxed);
                    let smoothed = if prev == 0 {
                        one_way
                    } else {
                        (prev * 3 + one_way) / 4
                    };
                    self.inner.net_one_way_us.store(smoothed, Ordering::Relaxed);
                }
            }
        } else if data.starts_with(MAGIC_VIDEO) || data.starts_with(MAGIC_VIDEO_H264) {
            let is_h264 = data.starts_with(MAGIC_VIDEO_H264);
            let body = &data[if is_h264 { MAGIC_VIDEO_H264.len() } else { MAGIC_VIDEO.len() }..];
            let Some(colon_pos) = body.iter().position(|&b| b == b':') else {
                return;
            };
            let Ok(sender_id_str) = std::str::from_utf8(&body[..colon_pos]) else {
                return;
            };
            let rest = &body[colon_pos + 1..];
            let header_len = if is_h264 { 9 } else { 8 };
            if rest.len() <= header_len {
                return;
            }
            let frame_id = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]);
            let chunk_idx = u16::from_be_bytes([rest[4], rest[5]]);
            let total_chunks = u16::from_be_bytes([rest[6], rest[7]]);
            let flags = if is_h264 { rest[8] } else { 0 };
            let chunk_data = &rest[header_len..];

            if !is_h264 {
                let needs_mark = {
                    let guard = transport.peers.read().await;
                    guard.get(sender_id_str).map(|p| !p.is_streaming).unwrap_or(false)
                };
                if needs_mark {
                    let mut guard = transport.peers.write().await;
                    if let Some(peer) = guard.get_mut(sender_id_str) {
                        peer.is_streaming = true;
                    }
                }
            }

            let last_probe = self.inner.last_probe_sent_ms.load(Ordering::Relaxed);
            if now_ms.saturating_sub(last_probe) >= 300 {
                self.inner.last_probe_sent_ms.store(now_ms, Ordering::Relaxed);
                let mut ping = Vec::with_capacity(MAGIC_SPING.len() + transport.user_id.len() + 9);
                ping.extend_from_slice(MAGIC_SPING);
                ping.extend_from_slice(transport.user_id.as_bytes());
                ping.push(b':');
                ping.extend_from_slice(&now_us.to_be_bytes());
                self.send_to_peer(sender_id_str, &ping).await;
            }

            let assemblies = if is_h264 { &self.inner.h264_assemblies } else { &self.inner.video_assemblies };
            // Link mode of the sender, direct / relay, refreshed twice per second
            let link_stale = assemblies
                .lock()
                .unwrap()
                .get(sender_id_str)
                .map(|a| now_ms.saturating_sub(a.link_checked_ms) >= 500)
                .unwrap_or(true);
            let relayed_now = if link_stale {
                let guard = transport.peers.read().await;
                Some(guard.get(sender_id_str).map(|p| !p.connected && p.relayed).unwrap_or(false))
            } else {
                None
            };

            let rtt_us = self.inner.net_one_way_us.load(Ordering::Relaxed) * 2;
            let codec_name = if is_h264 { "H.264" } else { "MJPEG" };
            let (frames, nacks, report, control, log_lines, relayed, first_chunk, first_frame) = {
                let mut guard = assemblies.lock().unwrap();
                let first_chunk = !guard.contains_key(sender_id_str);
                let asm = guard
                    .entry(sender_id_str.to_string())
                    .or_insert_with(|| PeerVideoAssembler { ordered: is_h264, ..Default::default() });
                if let Some(relayed) = relayed_now {
                    if asm.link_checked_ms != 0 && asm.relayed != relayed {
                        asm.log_lines.push(format!(
                            "[RP-LINK] connection to {} changed: {}",
                            sender_id_str,
                            if relayed { "direct -> relay" } else { "relay -> direct" }
                        ));
                    }
                    asm.relayed = relayed;
                    asm.link_checked_ms = now_ms;
                }
                let had_no_frame = asm.last_emitted_frame_id == 0;
                let frames = asm.insert_chunk(frame_id, chunk_idx, total_chunks, flags, chunk_data, now_ms, now_us);
                let nacks = asm.collect_nacks(now_us, rtt_us);
                let report = asm.take_report(now_us, codec_name, rtt_us);
                let control = asm.take_control_window(now_us);
                let lines = std::mem::take(&mut asm.log_lines);
                (frames, nacks, report, control, lines, asm.relayed, first_chunk, had_no_frame && asm.last_emitted_frame_id != 0)
            };

            if first_chunk {
                rp_log!(
                    "[RP-DIAG] CLIENT: first {} chunk received from sender={} (frame_id={}, total_chunks={})",
                    codec_name, sender_id_str, frame_id, total_chunks
                );
            }
            if first_frame {
                rp_log!("[RP-DIAG] CLIENT: first complete {} frame assembled from sender={}", codec_name, sender_id_str);
            }
            for line in log_lines {
                rp_log!("{} sender={}", line, sender_id_str);
            }
            if let Some(line) = report {
                rp_log!("{}", line);
            }
            if !nacks.is_empty() {
                self.send_nacks(sender_id_str, is_h264, &nacks).await;
            }

            for f in frames {
                if is_h264 {
                    let _ = self.inner.remote_h264_tx.send(CompletedH264Frame {
                        sender_id: sender_id_str.to_string(),
                        frame_id: f.frame_id,
                        burst_us: f.burst_us,
                        total_chunks: f.total_chunks,
                        flags: f.flags,
                        data: Arc::new(f.data),
                    });
                } else {
                    self.ensure_receiver_render_worker(app);
                    let _ = self.inner.remote_frame_tx.send(Some(CompletedRemoteFrame {
                        sender_id: sender_id_str.to_string(),
                        frame_id: f.frame_id,
                        burst_us: f.burst_us,
                        total_chunks: f.total_chunks,
                        jpeg_bytes: Arc::new(f.data),
                    }));
                }
            }

            if let Some((window, secs)) = control {
                self.run_auto_quality(app, sender_id_str, is_h264, &window, secs, relayed);
            }
        } else if data.starts_with(MAGIC_NACK) {
            self.handle_nack(&transport, &data[MAGIC_NACK.len()..]).await;
        } else if data.starts_with(MAGIC_KEYFRAME_REQ) {
            let sender_id = String::from_utf8_lossy(&data[MAGIC_KEYFRAME_REQ.len()..]).to_string();
            if transport.peers.read().await.contains_key(sender_id.as_str()) {
                // Rate-limited inside the helper, max, one forced keyframe per 150 ms
                self.send_portal_control("KEYFRAME");
            }
        } else if data.starts_with(MAGIC_SAUDIO) {
            let body = &data[MAGIC_SAUDIO.len()..];
            if let Some(colon_pos) = body.iter().position(|&b| b == b':') {
                let sender_id = String::from_utf8_lossy(&body[..colon_pos]).to_string();
                let pcm_bytes = &body[colon_pos + 1..];

                let is_watching_this_peer = self
                    .inner
                    .stream_config
                    .lock()
                    .unwrap()
                    .watching_peer_id
                    .as_deref()
                    == Some(sender_id.as_str());
                if !is_watching_this_peer {
                    return;
                }

                let mut buffers = audio_jitter_buffers.lock().unwrap();
                let queue = buffers.entry(format!("stream:{}", sender_id)).or_default();
                if queue.len() > 2400 {
                    queue.drain(..1200);
                }
                for chunk in pcm_bytes.chunks_exact(2) {
                    let s = i16::from_le_bytes([chunk[0], chunk[1]]);
                    queue.push_back((s as f32) / 32768.0);
                }
            }
        } else if data.starts_with(MAGIC_SSTATE) {
            let text = String::from_utf8_lossy(&data[MAGIC_SSTATE.len()..]);
            if let Some((sender_id, rest)) = text.split_once(':') {
                let mut parts = rest.splitn(3, ':');
                let state_str = parts.next().unwrap_or("");
                let assignments = parts.next().unwrap_or("");
                let permissions = parts.next().unwrap_or("");
                let is_streaming = state_str.trim() == "1";
                self.note_streamer_pad_players(&app, sender_id, &transport.user_id, assignments, is_streaming);
                self.note_streamer_input_permissions(&app, sender_id, &transport.user_id, permissions, is_streaming);
                let mut changed = false;
                {
                    let mut guard = transport.peers.write().await;
                    if let Some(peer) = guard.get_mut(sender_id) {
                        if peer.is_streaming != is_streaming {
                            peer.is_streaming = is_streaming;
                            changed = true;
                        }
                    }
                }
                if !is_streaming {
                    let mut scfg = self.inner.stream_config.lock().unwrap();
                    if scfg.watching_peer_id.as_deref() == Some(sender_id) {
                        scfg.watching_peer_id = None;
                    }
                    audio_jitter_buffers
                        .lock()
                        .unwrap()
                        .remove(&format!("stream:{}", sender_id));
                    self.inner
                        .video_assemblies
                        .lock()
                        .unwrap()
                        .remove(sender_id);
                    let _ = app.emit("fream://stream-stopped", sender_id);
                }
                if changed {
                    let _ = app.emit("fream://multiplayer-peer-updated", sender_id);
                }
            }
        } else if data.starts_with(MAGIC_BRQ) {
            // Only in Remote Play does the viewer decide the picture, in a call the streamer does
            if !self.inner.remote_play_pads.load(Ordering::Relaxed) {
                return;
            }
            // Live quality change requested by the WATCHING peer, Remote Play: the receiver decides
            let text = String::from_utf8_lossy(&data[MAGIC_BRQ.len()..]);
            if let Some((sender_id, kbps_str)) = text.split_once(':') {
                let is_known_peer = transport.peers.read().await.contains_key(sender_id);
                if !is_known_peer {
                    return;
                }
                if let Ok(requested_kbps) = kbps_str.trim().parse::<u32>() {
                    let new_br = requested_kbps.clamp(500, 50000);
                    let changed = {
                        let mut cfg = self.inner.stream_config.lock().unwrap();
                        let was = cfg.bitrate_kbps;
                        cfg.bitrate_kbps = new_br;
                        was != new_br
                    };
                    rp_log!(
                        "[RP-DIAG] {}: peer {} requested live bitrate change -> {} kbps (changed={})",
                        transport.user_id, sender_id, new_br, changed
                    );
                    if changed {
                        if let Ok(mut stdin_guard) = self.inner.portal_stdin.lock() {
                            if let Some(stdin) = stdin_guard.as_mut() {
                                let _ = writeln!(stdin, "CONFIG:{}", new_br);
                                let _ = stdin.flush();
                            }
                        }
                    }
                }
            }
                } else if data.starts_with(MAGIC_CODEC_REQ) {
            let text = String::from_utf8_lossy(&data[MAGIC_CODEC_REQ.len()..]).to_string();
            // `<viewer_id>:<codec>[:<qp>]`, qp 0/absent = bitrate mode. Viewer ids contain no ':'.
            let mut parts = text.splitn(3, ':');
            let (Some(sender_id), Some(codec)) = (parts.next(), parts.next()) else {
                return;
            };
            let qp = parts.next().and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0).min(51);
            if !transport.peers.read().await.contains_key(sender_id) {
                return;
            }
            let codec: &'static str = if codec.trim() == "h264" { "h264" } else { "jpeg" };
            // In a call the streamer decides the picture, the one exception: a viewer that cannot show H.264 at
            // all, decoder fails or stays black asks for MJPEG, which every viewer can show
            if !self.inner.remote_play_pads.load(Ordering::Relaxed) {
                let cfg = self.get_config();
                if codec != "jpeg" || !cfg.active || cfg.codec != "h264" {
                    return;
                }
                rp_log!("[RP-DIAG] screen share: viewer {} cannot show H.264, switching the share to MJPEG", sender_id);
                let mgr = self.clone();
                let app_c = app.clone();
                let viewer = sender_id.to_string();
                tokio::spawn(async move {
                    if switch_share_codec(mgr, "jpeg", 0).await.is_ok() {
                        let _ = app_c.emit("fream://share-codec-fallback", serde_json::json!({ "peerId": viewer }));
                    }
                });
                return;
            }
            rp_log!(
                "[RP-DIAG] {}: peer {} requested codec {} (h264 qp={})",
                transport.user_id, sender_id, codec, qp
            );
            let app_c = app.clone();
            tokio::spawn(async move {
                crate::streaming::remote_play::switch_host_codec(app_c, codec, qp).await;
            });
        } else if data.starts_with(MAGIC_QUALITY_REQ) {
            // Only in Remote Play does the viewer decide the picture, in a call the streamer does
            if !self.inner.remote_play_pads.load(Ordering::Relaxed) {
                return;
            }
            let text = String::from_utf8_lossy(&data[MAGIC_QUALITY_REQ.len()..]).to_string();
            let mut parts = text.splitn(5, ':');
            let (Some(sender_id), Some(quality), Some(chroma)) = (parts.next(), parts.next(), parts.next()) else {
                return;
            };
            let max_fps = parts.next().and_then(|v| v.trim().parse::<u32>().ok());
            // Resolution cap: `full` or `<w>x<h>`, anything else is ignored, older viewers send nothing
            let max_res = parts.next().map(|v| v.trim().to_ascii_lowercase()).and_then(|v| {
                if v == "full" {
                    return Some(v);
                }
                let (w, h) = v.split_once('x')?;
                let (w, h) = (w.parse::<u32>().ok()?, h.parse::<u32>().ok()?);
                (w >= 320 && h >= 180 && w <= 7680 && h <= 4320).then(|| format!("{}x{}", w, h))
            });
            if !transport.peers.read().await.contains_key(sender_id) {
                return;
            }
            let quality = match quality.trim().parse::<u32>() {
                Ok(q) => q.clamp(10, 100).to_string(),
                Err(_) => "auto".to_string(),
            };
            let chroma = if chroma.trim() == "444" { "444" } else { "420" };
            self.send_portal_control(&format!("QUALITY:{}", quality));
            self.send_portal_control(&format!("CHROMA:{}", chroma));
            if let Some(fps) = max_fps {
                self.send_portal_control(&format!("FPS:{}", fps.min(1000)));
            }
            if let Some(res) = &max_res {
                self.send_portal_control(&format!("RES:{}", res));
            }
            rp_log!(
                "[RP-DIAG] {}: peer {} requested picture quality: jpeg_quality={} chroma={} max_fps={:?} max_res={:?}",
                transport.user_id, sender_id, quality, chroma, max_fps, max_res
            );
        }
    }

    /// Helper Method: Routes a viewer controller to the host's player device: Remote Play = viewer pad N is Player N+1 (the
    /// viewer replaces the host's controllers), screen sharing = the player the streamer assigned, else the
    /// next free one, Player 1 is the streamer's own controller
    ///
    /// # Arguments
    /// * `host_id` - &str
    /// * `sender_id` - &str
    /// * `pad_id` - u8
    /// * `payload` - &RemoteInputPayload
    fn route_controller(&self, host_id: &str, sender_id: &str, pad_id: u8, payload: &RemoteInputPayload) {
        let player = if self.inner.remote_play_pads.load(Ordering::Relaxed) {
            pad_id
        } else {
            self.pad_player(sender_id, pad_id)
        };
        self.apply_controller_payload(host_id, player, payload);
    }

    /// Helper Method: Screen sharing: player, 0-based of viewer controller `sender_id`/`pad_id`, see `StreamConfig::pad_players`
    ///
    /// # Arguments
    /// * `sender_id` - &str
    /// * `pad_id` - u8
    ///
    /// # Returns
    /// u8
    fn pad_player(&self, sender_id: &str, pad_id: u8) -> u8 {
        let key = format!("{}:{}", sender_id, pad_id);
        let manual = self.inner.stream_config.lock().unwrap().pad_players.clone();
        // Player 1 is the streamer's own controller: a viewer never gets it
        if let Some(p) = manual.get(&key).filter(|p| **p >= 1) {
            return *p;
        }
        let mut auto = self.inner.auto_pad_players.lock().unwrap();
        if let Some(p) = auto.get(&key) {
            return *p;
        }
        let used: std::collections::HashSet<u8> = manual.values().chain(auto.values()).copied().collect();
        let player = (1u8..16).find(|p| !used.contains(p)).unwrap_or(15);
        auto.insert(key, player);
        player
    }

    /// Helper Method: Viewer: remembers the players a streamer gave our controllers, `assignments` = `<peer>/<pad>=<player>,`
    /// of all viewers and tells the UI when they change, `fream://stream-pad-players`
    ///
    /// # Arguments
    /// * `app` - &AppHandle
    /// * `streamer_id` - &str
    /// * `our_id` - &str
    /// * `assignments` - &str
    /// * `is_streaming` - bool
    fn note_streamer_pad_players(
        &self,
        app: &AppHandle,
        streamer_id: &str,
        our_id: &str,
        assignments: &str,
        is_streaming: bool,
    ) {
        let ours = parse_pad_assignments(assignments, our_id);
        let changed = {
            let mut all = self.inner.streamer_pad_players.lock().unwrap();
            if !is_streaming || ours.is_empty() {
                all.remove(streamer_id).is_some()
            } else {
                all.insert(streamer_id.to_string(), ours.clone()).as_ref() != Some(&ours)
            }
        };
        if changed {
            let _ = app.emit(
                "fream://stream-pad-players",
                serde_json::json!({ "peerId": streamer_id, "players": ours }),
            );
        }
    }

    /// Helper Method: Viewer: remembers which of our inputs a streamer accepts, the viewer window is told about changes
    /// (`fream://stream-input-permissions`)
    ///
    /// # Arguments
    /// * `app` - &AppHandle
    /// * `streamer_id` - &str
    /// * `our_id` - &str
    /// * `list` - &str
    /// * `is_streaming` - bool
    fn note_streamer_input_permissions(
        &self,
        app: &AppHandle,
        streamer_id: &str,
        our_id: &str,
        list: &str,
        is_streaming: bool,
    ) {
        let perms = parse_input_permissions(list, streamer_id, our_id);
        let changed = {
            let mut all = self.inner.streamer_input_permissions.lock().unwrap();
            if !is_streaming {
                all.remove(streamer_id).is_some()
            } else {
                all.insert(streamer_id.to_string(), perms) != Some(perms)
            }
        };
        if changed && is_streaming {
            rp_log!(
                "[RP-INPUT] streamer {} accepts from us: controller={} keyboard={} mouse={}",
                streamer_id, perms.controller, perms.keyboard, perms.mouse
            );
            let _ = app.emit(
                "fream://stream-input-permissions",
                serde_json::json!({ "peerId": streamer_id, "permissions": perms }),
            );
        }
    }

    /// Viewer: which of our inputs a streamer accepts, nothing until its first state packet arrived
    ///
    /// # Arguments
    /// * `streamer_id` - &str
    ///
    /// # Returns
    /// InputPermissions
    pub fn streamer_input_permissions(&self, streamer_id: &str) -> InputPermissions {
        self.inner.streamer_input_permissions.lock().unwrap().get(streamer_id).copied().unwrap_or_default()
    }

    /// Viewer: players, 0-based a streamer gave our controllers, by local pad slot
    ///
    /// # Arguments
    /// * `streamer_id` - &str
    ///
    /// # Returns
    /// HashMap<u8, u8>
    pub fn streamer_pad_players(&self, streamer_id: &str) -> HashMap<u8, u8> {
        self.inner.streamer_pad_players.lock().unwrap().get(streamer_id).cloned().unwrap_or_default()
    }

    /// Screen sharing: the viewer controllers seen this session and their players
    ///
    /// # Returns
    /// Vec<StreamControllerInfo>
    pub fn stream_controllers(&self) -> Vec<StreamControllerInfo> {
        let manual = self.inner.stream_config.lock().unwrap().pad_players.clone();
        let auto = self.inner.auto_pad_players.lock().unwrap().clone();
        let mut keys: Vec<&String> = manual.keys().chain(auto.keys()).collect();
        keys.sort();
        keys.dedup();
        keys.into_iter()
            .filter_map(|key| {
                let (peer, pad) = key.rsplit_once(':')?;
                let pad_id = pad.parse().ok()?;
                let (player, manual_set) = match manual.get(key).filter(|p| **p >= 1) {
                    Some(p) => (*p, true),
                    None => (*auto.get(key)?, false),
                };
                Some(StreamControllerInfo { peer_id: peer.to_string(), pad_id, player, manual: manual_set })
            })
            .collect()
    }

    /// Helper Method: Releases everything held on the player devices of `peer`, `None` = all viewers, e.g. when its input
    /// permission or player assignment changes, so no button stays pressed
    ///
    /// # Arguments
    /// * `peer` - Option<&str>
    fn release_peer_controllers(&self, peer: Option<&str>) {
        let Some(host_id) = self.get_transport().map(|t| t.user_id) else { return };
        let manual = self.inner.stream_config.lock().unwrap().pad_players.clone();
        let auto = self.inner.auto_pad_players.lock().unwrap().clone();
        let mut players: Vec<u8> = auto
            .iter()
            .chain(manual.iter())
            .filter(|(k, _)| peer.is_none_or(|p| k.rsplit_once(':').map(|(id, _)| id) == Some(p)))
            .map(|(_, v)| *v)
            .collect();
        players.sort_unstable();
        players.dedup();
        if let Ok(mut devs) = self.inner.virtual_devices.lock() {
            for player in players {
                if let Some(dev) = devs.get_mut(&format!("{}:pad{}", host_id, player)) {
                    dev.apply_input(&RemoteInputPayload::default());
                }
            }
        }
    }

    /// Helper Method: Applies a pad state of a viewer
    ///
    /// # Arguments
    /// * `owner_id` - viewer
    /// * `pad_id` - pad slot
    /// * `payload` - pad state
    fn apply_controller_payload(
        &self,
        owner_id: &str,
        pad_id: u8,
        payload: &RemoteInputPayload,
    ) {
        let dev_key = format!("{}:pad{}", owner_id, pad_id);
        let label = format!("player{}", pad_id + 1);
        if let Ok(mut devs) = self.inner.virtual_devices.lock() {
            // Never create a controller just to tell it "nothing pressed", viewer releasing its slots, e.g when its
            // menu opens: that made unused Player 2-4 controllers appear in the game
            if payload.is_neutral() && !devs.contains_key(&dev_key) {
                return;
            }
            if !devs.contains_key(&dev_key) {
                match VirtualInputDevice::create(&label) {
                    Ok(new_dev) => {
                        rp_log!("[RP-INPUT] created virtual controller '{}' for {}", label, dev_key);
                        crate::input::virtual_devices::watch_pad_readers(&label, &new_dev);
                        devs.insert(dev_key.clone(), new_dev);
                    }
                    Err(e) => rp_log!("[RP-INPUT] FAILED to create virtual controller '{}': {}", label, e),
                }
            }
            // Diagnostics: log the first controller input per device of this session
            if let Ok(mut seen) = self.inner.logged_pad_inputs.lock() {
                if seen.insert(dev_key.clone()) {
                    rp_log!(
                        "[RP-INPUT] first controller input for {} (buttons={:#x}) -> device present={}",
                        dev_key,
                        payload.buttons,
                        devs.contains_key(&dev_key)
                    );
                }
            }
            match devs.get_mut(&dev_key) {
                Some(dev) => dev.apply_input(payload),
                None => input_diag::count("host.pad_missing_device"),
            }
        }
    }

    /// Helper Method: Applies keyboard and mouse of a viewer
    ///
    /// # Arguments
    /// * `sender_id` - viewer
    /// * `keycodes` - pressed keys
    /// * `dx` - mouse x move
    /// * `dy` - mouse y move
    /// * `wheel` - wheel steps
    /// * `mouse_buttons` - button bits
    /// * `allow_mouse` - viewer may use the mouse
    fn apply_kbm_payload(
        &self,
        sender_id: &str,
        keycodes: &[u16],
        dx: i32,
        dy: i32,
        wheel: i32,
        mouse_buttons: u8,
        allow_mouse: bool,
    ) {
        match &*self.inner.rp_kbm.lock().unwrap() {
            RemotePlayKbm::Ei(ei) => {
                ei.apply_kbm_state(keycodes, dx, dy, wheel, mouse_buttons, allow_mouse);
                return;
            }
            RemotePlayKbm::Disabled => {
                input_diag::count("host.drop_kbm_no_libei");
                return;
            }
            RemotePlayKbm::Uinput => {}
        }
        if let Ok(mut kbms) = self.inner.virtual_kbm_devices.lock() {
            if !kbms.contains_key(sender_id) {
                if let Ok(new_kbm) = VirtualKbmDevice::create(sender_id) {
                    kbms.insert(sender_id.to_string(), new_kbm);
                }
            }
            if let Some(kbm) = kbms.get_mut(sender_id) {
                kbm.apply_kbm_state(keycodes, dx, dy, wheel, mouse_buttons, allow_mouse);
            }
        }
    }

    /// Starts the send threads on the capture output
    ///
    /// # Arguments
    /// * `portal_stdout` - stdout of fream-capture
    pub fn start_stream_engine_with_stdout(&self, portal_stdout: std::process::ChildStdout) {
        let Some(transport) = self.get_transport() else {
            return;
        };

        apply_low_latency_udp_qos(transport.udp_socket.as_raw_fd());

        // Activate Player-1 Guarantee so the primary virtual pad is slot 0 and physical pads are forwarded
        self.activate_player1_guarantee(&transport.user_id);

        if let Ok(mut guard) = self.inner.stream_stop_tx.lock() {
            if let Some(old_stop) = guard.take() {
                old_stop.store(true, Ordering::Relaxed);
            }
            kill_tracked_stream_pids(&self.inner.stream_child_pids);

            let new_stop = Arc::new(AtomicBool::new(false));
            *guard = Some(new_stop.clone());

            let (latest_video_tx, mut latest_video_rx) =
                watch::channel::<(u32, Arc<Vec<u8>>)>((0, Arc::new(Vec::new())));
            let udp_vid = transport.udp_socket.clone();
            let ws_tx_vid = transport.ws_outbound_tx.clone();
            let our_uid_vid = transport.user_id.clone();
            let net_id_vid = transport.network_id.clone();
            let peers_vid = transport.peers.clone();
            let stop_vid_async = new_stop.clone();
            let sent_vid = self.inner.sent_video.clone();
            let self_view_vid = self.inner.self_view.clone();
            let local_frames_vid = self.inner.remote_frame_tx.clone();

            tokio::spawn(async move {
                let header_prefix_len = MAGIC_VIDEO.len() + our_uid_vid.len() + 1;
                let mut pkt = Vec::with_capacity(header_prefix_len + 8 + VIDEO_CHUNK_SIZE);
                let mut logged_first_send = false;

                while latest_video_rx.changed().await.is_ok() {
                    if stop_vid_async.load(Ordering::Relaxed) {
                        break;
                    }
                    let (frame_id, jpeg_arc) = latest_video_rx.borrow_and_update().clone();
                    if frame_id == 0 || jpeg_arc.is_empty() {
                        continue;
                    }
                    if self_view_vid.lock().map(|v| v.is_some()).unwrap_or(false) {
                        let _ = local_frames_vid.send(Some(CompletedRemoteFrame {
                            sender_id: LOCAL_PREVIEW_ID.to_string(),
                            frame_id,
                            burst_us: 0,
                            total_chunks: 1,
                            jpeg_bytes: jpeg_arc.clone(),
                        }));
                    }

                    let targets: Vec<(String, Option<SocketAddr>, bool)> = {
                        let peers_guard = peers_vid.read().await;
                        peers_guard
                            .values()
                            .filter(|p| p.connected || p.relayed)
                            .map(|p| {
                                (
                                    p.user_id.clone(),
                                    if p.connected { p.endpoint } else { None },
                                    p.relayed,
                                )
                            })
                            .collect()
                    };

                    if targets.is_empty() {
                        continue;
                    }

                    if !logged_first_send {
                        logged_first_send = true;
                        rp_log!(
                            "[RP-DIAG] {}: sending first video frame to {} target(s): {:?}",
                            our_uid_vid,
                            targets.len(),
                            targets
                                .iter()
                                .map(|(id, ep, relayed)| format!(
                                    "{}:{}",
                                    id,
                                    if ep.is_some() { "direct" } else if *relayed { "relay" } else { "unreachable" }
                                ))
                                .collect::<Vec<_>>()
                        );
                    }

                    let chunks: Vec<&[u8]> = jpeg_arc.chunks(VIDEO_CHUNK_SIZE).collect();
                    let total_chunks = chunks.len() as u16;
                    if total_chunks == 0 || total_chunks > MAX_VIDEO_CHUNKS_PER_FRAME {
                        continue;
                    }
                    if targets.iter().any(|(_, ep, _)| ep.is_some()) {
                        remember_sent_frame(&sent_vid, SentVideoFrame { h264: false, frame_id, flags: 0, data: jpeg_arc.clone() });
                    }

                    for (idx, chunk) in chunks.into_iter().enumerate() {
                        if stop_vid_async.load(Ordering::Relaxed)
                            || latest_video_rx.has_changed().unwrap_or(false)
                        {
                            break;
                        }

                        pkt.clear();
                        pkt.extend_from_slice(MAGIC_VIDEO);
                        pkt.extend_from_slice(our_uid_vid.as_bytes());
                        pkt.push(b':');
                        pkt.extend_from_slice(&frame_id.to_be_bytes());
                        pkt.extend_from_slice(&(idx as u16).to_be_bytes());
                        pkt.extend_from_slice(&total_chunks.to_be_bytes());
                        pkt.extend_from_slice(chunk);

                        for (peer_id, endpoint_opt, is_relayed) in &targets {
                            if let Some(ep) = endpoint_opt {
                                let _ = udp_vid.send_to(&pkt, *ep).await;
                            } else if *is_relayed {
                                let _ = ws_tx_vid.send(build_relay_message(
                                    &our_uid_vid,
                                    peer_id,
                                    &net_id_vid,
                                    &pkt,
                                ));
                            }
                        }
                    }
                }
            });

            // Optional H.264 sender: ordered queue, no frame may be skipped silently, on backlog or a frame
            // dropped by the reader it skips forward to the next keyframe and asks the encoder for one
            let (h264_tx, mut h264_rx) = mpsc::channel::<EncodedH264Frame>(16);
            let h264_need_key = Arc::new(AtomicBool::new(false));
            let h264_need_key_send = h264_need_key.clone();
            let mgr_h264 = self.clone();
            let udp_h264 = transport.udp_socket.clone();
            let ws_tx_h264 = transport.ws_outbound_tx.clone();
            let our_uid_h264 = transport.user_id.clone();
            let net_id_h264 = transport.network_id.clone();
            let peers_h264 = transport.peers.clone();
            let stop_h264 = new_stop.clone();
            let cfg_h264 = self.inner.stream_config.clone();
            let sent_h264 = self.inner.sent_video.clone();
            let self_view_h264 = self.inner.self_view.clone();
            let local_h264 = self.inner.remote_h264_tx.clone();

            tokio::spawn(async move {
                let mut pkt = Vec::with_capacity(MAGIC_VIDEO_H264.len() + our_uid_h264.len() + 10 + VIDEO_CHUNK_SIZE);
                let mut waiting_for_key = false;
                let mut last_key_request = std::time::Instant::now() - Duration::from_secs(1);
                let mut logged_first_send = false;

                while let Some(frame) = h264_rx.recv().await {
                    if stop_h264.load(Ordering::Relaxed) {
                        break;
                    }
                    // Self view: every encoded frame in order, the local decoder must not miss one
                    if self_view_h264.lock().map(|v| v.is_some()).unwrap_or(false) {
                        let _ = local_h264.send(CompletedH264Frame {
                            sender_id: LOCAL_PREVIEW_ID.to_string(),
                            frame_id: frame.id,
                            burst_us: 0,
                            total_chunks: 1,
                            flags: frame.flags,
                            data: Arc::new(frame.data.clone()),
                        });
                    }
                    let is_key = frame.flags & H264_FLAG_KEY != 0;
                    if (h264_need_key_send.swap(false, Ordering::Relaxed) || h264_rx.len() > 6) && !is_key {
                        waiting_for_key = true;
                    }
                    if waiting_for_key {
                        if is_key {
                            waiting_for_key = false;
                        } else {
                            if last_key_request.elapsed() >= Duration::from_millis(250) {
                                last_key_request = std::time::Instant::now();
                                mgr_h264.send_portal_control("KEYFRAME");
                            }
                            continue;
                        }
                    }

                    let targets: Vec<(String, Option<SocketAddr>, bool)> = {
                        let peers_guard = peers_h264.read().await;
                        peers_guard
                            .values()
                            .filter(|p| p.connected || p.relayed)
                            .map(|p| (p.user_id.clone(), if p.connected { p.endpoint } else { None }, p.relayed))
                            .collect()
                    };
                    if targets.is_empty() {
                        continue;
                    }
                    if !logged_first_send {
                        logged_first_send = true;
                        rp_log!("[RP-DIAG] {}: sending first H.264 frame to {} target(s)", our_uid_h264, targets.len());
                    }

                    let frame_data = Arc::new(frame.data);
                    let chunks: Vec<&[u8]> = frame_data.chunks(VIDEO_CHUNK_SIZE).collect();
                    let total_chunks = chunks.len() as u16;
                    if total_chunks == 0 || total_chunks > MAX_VIDEO_CHUNKS_PER_FRAME {
                        continue;
                    }
                    if targets.iter().any(|(_, ep, _)| ep.is_some()) {
                        remember_sent_frame(&sent_h264, SentVideoFrame { h264: true, frame_id: frame.id, flags: frame.flags, data: frame_data.clone() });
                    }
                    // Light pacing, 2.5x the target bitrate so large keyframes don't burst into the Wi-Fi queue
                    let kbps = cfg_h264.lock().map(|c| c.bitrate_kbps).unwrap_or(6500).max(500);
                    let pace_bytes_per_sec = (kbps as f64 * 1000.0 / 8.0 * 2.5).max(1_500_000.0);
                    let started = std::time::Instant::now();
                    let mut sent_bytes: usize = 0;

                    for (idx, chunk) in chunks.into_iter().enumerate() {
                        if stop_h264.load(Ordering::Relaxed) {
                            break;
                        }
                        pkt.clear();
                        pkt.extend_from_slice(MAGIC_VIDEO_H264);
                        pkt.extend_from_slice(our_uid_h264.as_bytes());
                        pkt.push(b':');
                        pkt.extend_from_slice(&frame.id.to_be_bytes());
                        pkt.extend_from_slice(&(idx as u16).to_be_bytes());
                        pkt.extend_from_slice(&total_chunks.to_be_bytes());
                        pkt.push(frame.flags);
                        pkt.extend_from_slice(chunk);
                        for (peer_id, endpoint_opt, is_relayed) in &targets {
                            if let Some(ep) = endpoint_opt {
                                let _ = udp_h264.send_to(&pkt, *ep).await;
                            } else if *is_relayed {
                                let _ = ws_tx_h264.send(build_relay_message(&our_uid_h264, peer_id, &net_id_h264, &pkt));
                            }
                        }
                        sent_bytes += pkt.len() * targets.len();
                        if (idx + 1) % 8 == 0 {
                            let due = Duration::from_secs_f64(sent_bytes as f64 / pace_bytes_per_sec);
                            let elapsed = started.elapsed();
                            if due > elapsed {
                                tokio::time::sleep(due - elapsed).await;
                            }
                        }
                    }
                }
            });

            let (audio_tx, mut audio_rx) = mpsc::unbounded_channel::<Vec<u8>>();
            let udp_aud = transport.udp_socket.clone();
            let ws_tx_aud = transport.ws_outbound_tx.clone();
            let our_uid_aud = transport.user_id.clone();
            let net_id_aud = transport.network_id.clone();
            let peers_aud = transport.peers.clone();
            let stop_aud_async = new_stop.clone();
            let self_view_aud = self.inner.self_view.clone();

            tokio::spawn(async move {
                let pcm_offset = MAGIC_SAUDIO.len() + our_uid_aud.len() + 1;
                while let Some(pkt) = audio_rx.recv().await {
                    if stop_aud_async.load(Ordering::Relaxed) {
                        break;
                    }
                    // Self view: the game sound into the local playback, same buffer a viewer would use
                    let local = self_view_aud.lock().ok().and_then(|v| v.as_ref().and_then(|v| v.audio.clone()));
                    if let (Some(buffers), Some(pcm)) = (local, pkt.get(pcm_offset..)) {
                        let mut buffers = buffers.lock().unwrap();
                        let queue = buffers.entry(format!("stream:{}", LOCAL_PREVIEW_ID)).or_default();
                        if queue.len() > 2400 {
                            queue.drain(..1200);
                        }
                        for chunk in pcm.chunks_exact(2) {
                            queue.push_back(i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0);
                        }
                    }
                    let peers_guard = peers_aud.read().await;
                    for peer in peers_guard.values() {
                        if peer.connected {
                            if let Some(endpoint) = peer.endpoint {
                                let _ = udp_aud.send_to(&pkt, endpoint).await;
                            }
                        } else if peer.relayed {
                            let _ = ws_tx_aud.send(build_relay_message(
                                &our_uid_aud,
                                &peer.user_id,
                                &net_id_aud,
                                &pkt,
                            ));
                        }
                    }
                }
            });

            start_stream_threads(
                transport.user_id,
                portal_stdout,
                self.inner.stream_config.clone(),
                self.inner.stream_child_pids.clone(),
                latest_video_tx,
                h264_tx,
                h264_need_key,
                audio_tx,
                new_stop,
                self.inner.rp_audio_source.clone(),
            );
        }
    }

    /// Stops the send threads and the capture
    pub fn stop_stream_engine(&self) {
        if let Ok(mut guard) = self.inner.stream_stop_tx.lock() {
            if let Some(old_stop) = guard.take() {
                old_stop.store(true, Ordering::Relaxed);
            }
        }
        if let Ok(mut stdin_guard) = self.inner.portal_stdin.lock() {
            if let Some(mut stdin) = stdin_guard.take() {
                let _ = writeln!(stdin, "STOP");
                let _ = stdin.flush();
            }
        }
        kill_tracked_stream_pids(&self.inner.stream_child_pids);
        *self.inner.host_controller_grabber.lock().unwrap() = None;
        if let Ok(mut devs) = self.inner.virtual_devices.lock() {
            devs.clear();
        }
        if let Ok(mut kbms) = self.inner.virtual_kbm_devices.lock() {
            kbms.clear();
        }
    }

    /// Stores the active XDG Desktop Portal child process and stdin pipe so the screencast stays alive
    ///
    /// # Arguments
    /// * `portal_child` - std::process::Child
    /// * `portal_stdin` - std::process::ChildStdin
    /// * `node_id` - u32
    pub fn store_portal_session(
        &self,
        portal_child: std::process::Child,
        portal_stdin: std::process::ChildStdin,
        node_id: u32,
    ) {
        if let Ok(mut pguard) = self.inner.portal_session_child.lock() {
            if let Some(mut old_child) = pguard.take() {
                let _ = old_child.kill();
                let _ = old_child.wait();
            }
            *pguard = Some(portal_child);
        }
        *self.inner.portal_stdin.lock().unwrap() = Some(portal_stdin);
        *self.inner.portal_node_id.lock().unwrap() = Some(node_id);
    }
}



/// Video frame ids continue across pipeline restarts, e.g. a live codec switch: the receiver drops frames
/// whose id is not newer than the last one, so restarting at 1 would freeze the picture
static VIDEO_FRAME_SEQ: AtomicU32 = AtomicU32::new(0);


/// Helper Method: Next frame id, never 0
///
/// # Returns
/// Frame id
fn next_video_frame_id() -> u32 {
    loop {
        let id = VIDEO_FRAME_SEQ.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        if id != 0 {
            return id;
        }
    }
}

/// Helper Method: Reads capture output and starts video, audio and send threads
///
/// # Arguments
/// * `user_id` - own user
/// * `portal_stdout` - stdout of fream-capture
/// * `stream_config` - stream config
/// * `stream_child_pids` - pids to stop later
/// * `latest_video_tx` - latest JPEG frame
/// * `h264_tx` - encoded H264 frames
/// * `h264_need_key` - keyframe wanted
/// * `audio_outbound_tx` - audio packets
/// * `stop_flag` - set to stop
/// * `rp_audio_source` - audio source of remote play
fn start_stream_threads(
    user_id: String,
    mut portal_stdout: std::process::ChildStdout,
    stream_config: Arc<Mutex<StreamConfig>>,
    stream_child_pids: Arc<Mutex<Vec<u32>>>,
    latest_video_tx: watch::Sender<(u32, Arc<Vec<u8>>)>,
    h264_tx: mpsc::Sender<EncodedH264Frame>,
    h264_need_key: Arc<AtomicBool>,
    audio_outbound_tx: mpsc::UnboundedSender<Vec<u8>>,
    stop_flag: Arc<AtomicBool>,
    rp_audio_source: Arc<Mutex<Option<String>>>,
) {
    // 1. Ultra-Fast C-Pipe JPEG Reader Thread, `FF D8` .. `FF D9`
    let stop_vid = stop_flag.clone();

    std::thread::spawn(move || {
        let mut first_frame_logged = false;
        let mut read_buf = vec![0u8; 262_144];
        let mut accum: Vec<u8> = Vec::with_capacity(524_288);
        let mut search_offset: usize = 0;

        // Optional H.264 mode: the helper then writes framed packets, `FRM1` + u32 len + u8 flags + data
        // instead of a raw JPEG stream, detected from the first bytes, the JPEG path below is unchanged
        let mut first = [0u8; 4];
        if portal_stdout.read_exact(&mut first).is_err() {
            if !stop_vid.load(Ordering::Relaxed) {
                rp_log!(
                    "[RP-DIAG] Portal helper ended without delivering a single frame (details: {})",
                    portal_helper_log_path().map(|p| p.display().to_string()).unwrap_or_else(|| "stdout".into())
                );
            }
            return;
        }
        if &first == b"FRM1" {
            rp_log!("[RP-DIAG] Portal helper: H.264 stream detected");
            let mut header = [0u8; 5];
            let mut dropped: u64 = 0;
            loop {
                if stop_vid.load(Ordering::Relaxed) || portal_stdout.read_exact(&mut header).is_err() {
                    break;
                }
                let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
                if len == 0 || len > 16 * 1024 * 1024 {
                    rp_log!("[RP-DIAG] invalid H.264 frame length {} from portal helper", len);
                    break;
                }
                let mut data = vec![0u8; len];
                if portal_stdout.read_exact(&mut data).is_err() {
                    break;
                }
                let frame_id = next_video_frame_id();
                if !first_frame_logged {
                    first_frame_logged = true;
                    rp_log!("[RP-DIAG] GStreamer: first H.264 frame read from Portal pipe ({} bytes)", len);
                }
                let frame = EncodedH264Frame { id: frame_id, flags: header[4], data };
                if h264_tx.try_send(frame).is_err() {
                    // Sender can't keep up: this frame is lost -> the stream needs a fresh keyframe
                    h264_need_key.store(true, Ordering::Relaxed);
                    dropped += 1;
                    if dropped == 1 || dropped % 300 == 0 {
                        rp_log!("[RP-DIAG] H.264 send queue full, dropped {} frame(s) so far", dropped);
                    }
                }
                if portal_stdout.read_exact(&mut first).is_err() || &first != b"FRM1" {
                    rp_log!("[RP-DIAG] lost frame sync with portal helper (H.264)");
                    break;
                }
            }
            return;
        }
        accum.extend_from_slice(&first);

        while !stop_vid.load(Ordering::Relaxed) {
            let Ok(n) = portal_stdout.read(&mut read_buf) else {
                break;
            };
            if n == 0 {
                break;
            }
            accum.extend_from_slice(&read_buf[..n]);

            let mut newest_jpeg: Option<Vec<u8>> = None;

            loop {
                let scan_start = search_offset.saturating_sub(1);
                if accum.len() < scan_start + 2 {
                    break;
                }
                if let Some(rel_eoi) =
                    accum[scan_start..].windows(2).position(|w| w == [0xFF, 0xD9])
                {
                    let eoi_pos = scan_start + rel_eoi;
                    let frame_end = eoi_pos + 2;

                    if let Some(soi_pos) =
                        accum[..frame_end].windows(2).rposition(|w| w == [0xFF, 0xD8])
                    {
                        newest_jpeg = Some(accum[soi_pos..frame_end].to_vec());
                    }

                    accum.drain(..frame_end);
                    search_offset = 0;
                } else {
                    search_offset = accum.len().saturating_sub(1);
                    break;
                }
            }

            if let Some(jpeg) = newest_jpeg {
                let frame_id = next_video_frame_id();
                if !first_frame_logged {
                    first_frame_logged = true;
                    rp_log!(
                        "[RP-DIAG] GStreamer: first JPEG frame read from Portal pipe ({} bytes)",
                        jpeg.len()
                    );
                }
                let arc_jpeg = Arc::new(jpeg);
                let _ = latest_video_tx.send((frame_id, arc_jpeg));
            }

            if accum.len() > 1_000_000 {
                accum.clear();
                search_offset = 0;
            }
        }
    });

    // 2. Audio capture thread: Remote Play = the game's virtual output, `pacat --record --device=<monitor>`,
    //    screen sharing = one application's stream, `pacat --record --monitor-stream=<serial>`
    let stop_aud = stop_flag;
    let cfg_aud = stream_config;
    let tx_aud = audio_outbound_tx;
    let uid_aud = user_id;
    let pids_aud = stream_child_pids;

    std::thread::spawn(move || {
        let mut last_logged: Option<String> = None;
        while !stop_aud.load(Ordering::Relaxed) {
            let preferred_audio = cfg_aud.lock().unwrap().audio_source_id.clone();
            let rp_source = rp_audio_source.lock().ok().and_then(|r| r.clone());
            let record_arg = match rp_source {
                Some(source) => {
                    if last_logged.as_deref() != Some(source.as_str()) {
                        rp_log!("[RP-AUDIO] streaming game audio from '{}'", source);
                        last_logged = Some(source.clone());
                    }
                    format!("--device={}", source)
                }
                None => match find_target_app_audio_serial(preferred_audio.as_deref()) {
                    Some(serial) => format!("--monitor-stream={}", serial),
                    None => {
                        std::thread::sleep(Duration::from_millis(1000));
                        continue;
                    }
                },
            };

            let mut cmd = crate::system::host_env::command("pacat");
            cmd.args([
                "--record",
                "--raw",
                "--rate=24000",
                "--channels=1",
                "--format=s16le",
                "--latency-msec=15",
                &record_arg,
            ]);
            cmd.stdout(Stdio::piped()).stderr(Stdio::null());

            let Ok(mut child) = cmd.spawn() else {
                std::thread::sleep(Duration::from_millis(800));
                continue;
            };

            if let Ok(mut g) = pids_aud.lock() {
                g.push(child.id());
            }

            let Some(mut stdout) = child.stdout.take() else {
                let _ = child.kill();
                let _ = child.wait();
                std::thread::sleep(Duration::from_millis(800));
                continue;
            };

            let mut raw_bytes = [0u8; VOICE_FRAME_SAMPLES * 2];

            while !stop_aud.load(Ordering::Relaxed) {
                if stdout.read_exact(&mut raw_bytes).is_err() {
                    break;
                }
                let (vol, current_pref) = {
                    let c = cfg_aud.lock().unwrap();
                    (c.audio_volume.clamp(0.0, 2.0), c.audio_source_id.clone())
                };
                if current_pref.is_some() && current_pref != preferred_audio {
                    break;
                }
                if vol <= 0.001 {
                    continue;
                }

                let mut pkt =
                    Vec::with_capacity(MAGIC_SAUDIO.len() + uid_aud.len() + 1 + raw_bytes.len());
                pkt.extend_from_slice(MAGIC_SAUDIO);
                pkt.extend_from_slice(uid_aud.as_bytes());
                pkt.push(b':');

                let mut any_non_zero = false;
                for b in raw_bytes.chunks_exact(2) {
                    let s = i16::from_le_bytes([b[0], b[1]]);
                    let scaled = ((s as f32) * vol).clamp(-32768.0, 32767.0) as i16;
                    if scaled.abs() > 12 {
                        any_non_zero = true;
                    }
                    pkt.extend_from_slice(&scaled.to_le_bytes());
                }

                if any_non_zero {
                    let _ = tx_aud.send(pkt);
                }
            }

            let _ = child.kill();
            let _ = child.wait();
        }
    });
}

/// Helper Method: Audio sources of running apps
///
/// # Returns
/// List of sources
fn query_shareable_sources() -> Vec<ShareableSource> {
    query_pipewire_app_audio_streams()
        .into_iter()
        .map(|a| ShareableSource {
            id: a.id,
            title: a.label,
            kind: "audio".to_string(),
            pid: None,
        })
        .collect()
}

// TAURI COMMANDS, Screen Stream & Remote Input

/// Audio sources of running apps
///
/// # Returns
/// List of sources
///
/// # Errors
/// never
#[tauri::command]
pub fn get_shareable_sources() -> Result<Vec<ShareableSource>, String> {
    Ok(query_shareable_sources())
}

/// Starts sharing the screen in a call
///
/// # Arguments
/// * `bitrate_kbps` - bitrate
/// * `audio_volume` - volume of the shared audio
/// * `target_width` - width, None for 1280
/// * `target_height` - height, None for 720
/// * `codec` - jpeg or h264
/// * `h264_qp` - quality of H264
/// * `state` - call manager of the app
///
/// # Returns
/// Stream config
///
/// # Errors
/// Err without call or when capture fails
#[tauri::command]
pub async fn start_screen_stream(
    _source_id: String,
    _source_title: String,
    bitrate_kbps: u32,
    audio_volume: f32,
    target_width: Option<u32>,
    target_height: Option<u32>,
    codec: Option<String>,
    h264_qp: Option<u32>,
    state: State<'_, CallManager>,
) -> Result<StreamConfig, String> {
    let stream_mgr = state.stream_manager();
    if stream_mgr.get_transport().is_none() {
        return Err("ERR_NOT_IN_VIRTUAL_LAN".to_string());
    }
    let codec: &'static str = if codec.as_deref() == Some("h264") { "h264" } else { "jpeg" };
    let qp = if codec == "h264" { h264_qp.unwrap_or(0).min(51) } else { 0 };

    let ws_port = stream_mgr.ensure_local_ws_server();
    let clamped_br = bitrate_kbps.clamp(500, 50000);
    // The picture is only ever scaled DOWN to the streamer's resolution cap, `max_res`, without an explicit
    // target the share may use the source's full size
    let tw = target_width.unwrap_or(SHARE_BASE_SIZE.0).clamp(640, SHARE_BASE_SIZE.0);
    let th = target_height.unwrap_or(SHARE_BASE_SIZE.1).clamp(360, SHARE_BASE_SIZE.1);
    let res_cap = parse_share_res(&stream_mgr.inner.stream_config.lock().unwrap().max_res);

    let CaptureHelper { child: portal_child, stdin: portal_stdin, stdout: portal_stdout, node_id, codec: used_codec } =
        // A new share: the user picks the monitor/window every time
        tokio::task::spawn_blocking(move || {
            start_capture_helper(CaptureSource::Portal { reuse_selection: false }, clamped_br, tw, th, codec, qp, res_cap)
        })
            .await
            .map_err(|e| e.to_string())??;

    let Some(transport) = stream_mgr.get_transport() else {
        return Err("ERR_SESSION_ENDED".to_string());
    };

    stream_mgr.stop_stream_engine();

    if let Ok(mut pguard) = stream_mgr.inner.portal_session_child.lock() {
        if let Some(mut old_child) = pguard.take() {
            let _ = old_child.kill();
            let _ = old_child.wait();
        }
        *pguard = Some(portal_child);
    }
    *stream_mgr.inner.portal_stdin.lock().unwrap() = Some(portal_stdin);
    *stream_mgr.inner.portal_node_id.lock().unwrap() = Some(node_id);

    let updated = {
        let mut cfg = stream_mgr.inner.stream_config.lock().unwrap();
        cfg.active = true;
        cfg.source_id = Some(format!("pipewire:{}", node_id));
        cfg.source_title = Some("Screen Share".to_string());
        cfg.bitrate_kbps = clamped_br;
        cfg.audio_volume = audio_volume.clamp(0.0, 2.0);
        cfg.ws_port = ws_port;
        cfg.target_width = tw;
        cfg.target_height = th;
        cfg.codec = used_codec.to_string();
        cfg.h264_qp = if used_codec == "h264" { qp } else { 0 };
        cfg.clone()
    };

    stream_mgr.start_stream_engine_with_stdout(portal_stdout);
    stream_mgr.apply_streamer_picture(&updated);

    let pkt = stream_mgr.stream_state_packet(&transport.user_id);
    stream_mgr.broadcast_packet(&pkt).await;
    crate::streaming::log::begin_share_session(
        "share-host",
        &transport.user_id,
        &format!("codec={} qp={} max_fps={} max_res={}", updated.codec, updated.h264_qp, updated.max_fps, updated.max_res),
    );

    Ok(updated)
}

/// Stops sharing the screen
///
/// # Arguments
/// * `state` - call manager of the app
///
/// # Returns
/// Stream config
///
/// # Errors
/// Err without call
#[tauri::command]
pub async fn stop_screen_stream(
    _app: AppHandle,
    state: State<'_, CallManager>,
) -> Result<StreamConfig, String> {
    let stream_mgr = state.stream_manager();
    let ws_port = stream_mgr.ensure_local_ws_server();
    let updated = {
        let mut cfg = stream_mgr.inner.stream_config.lock().unwrap();
        cfg.active = false;
        cfg.ws_port = ws_port;
        cfg.clone()
    };

    stream_mgr.stop_stream_engine();
    *stream_mgr.inner.portal_node_id.lock().unwrap() = None;
    if let Ok(mut pguard) = stream_mgr.inner.portal_session_child.lock() {
        if let Some(mut child) = pguard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    if let Some(transport) = stream_mgr.get_transport() {
        let pkt = build_stream_state_packet(&transport.user_id, &updated);
        stream_mgr.broadcast_packet(&pkt).await;
    }
    crate::streaming::log::end_share_session("share-host", "screen share stopped");

    Ok(updated)
}

/// Chooses the watched peer
///
/// # Arguments
/// * `peer_user_id` - peer, None to stop
/// * `volume` - volume of the peer
/// * `state` - call manager of the app
///
/// # Returns
/// Stream config
///
/// # Errors
/// Err without call
#[tauri::command]
pub async fn set_watching_stream(
    peer_user_id: Option<String>,
    volume: Option<f32>,
    state: State<'_, CallManager>,
) -> Result<StreamConfig, String> {
    let stream_mgr = state.stream_manager();
    let ws_port = stream_mgr.ensure_local_ws_server();
    let (previous, updated) = {
        let mut cfg = stream_mgr.inner.stream_config.lock().unwrap();
        let previous = cfg.watching_peer_id.clone();
        cfg.watching_peer_id = peer_user_id.filter(|s| !s.trim().is_empty());
        if let Some(v) = volume {
            cfg.watching_volume = v.clamp(0.0, 2.0);
        }
        cfg.ws_port = ws_port;
        (previous, cfg.clone())
    };

    state.retain_stream_jitter_buffers(updated.watching_peer_id.as_deref());
    if previous != updated.watching_peer_id {
        crate::streaming::log::end_share_session("share-viewer", "stopped watching");
        if let Some(peer) = &updated.watching_peer_id {
            crate::streaming::log::begin_share_session("share-viewer", peer, &format!("watching {}", peer));
        }
    }

    Ok(updated)
}

/// Changes bitrate, audio and input rights of the running stream
///
/// # Arguments
/// * `bitrate_kbps` - bitrate
/// * `audio_volume` - volume of the shared audio
/// * `audio_source_id` - audio source
/// * `peer_input_modes` - input mode per viewer
/// * `peer_mouse_enabled` - mouse per viewer
/// * `pad_players` - pad slot per viewer
/// * `state` - call manager of the app
///
/// # Returns
/// Stream config
///
/// # Errors
/// Err without call
#[tauri::command]
pub async fn update_stream_settings(
    _app: AppHandle,
    bitrate_kbps: u32,
    audio_volume: f32,
    audio_source_id: Option<String>,
    peer_input_modes: HashMap<String, PeerInputMode>,
    peer_mouse_enabled: Option<HashMap<String, bool>>,
    pad_players: Option<HashMap<String, u8>>,
    state: State<'_, CallManager>,
) -> Result<StreamConfig, String> {
    let stream_mgr = state.stream_manager();
    let ws_port = stream_mgr.ensure_local_ws_server();
    let before = stream_mgr.get_config();
    let (bitrate_changed, updated) = {
        let mut cfg = stream_mgr.inner.stream_config.lock().unwrap();
        let new_br = bitrate_kbps.clamp(500, 50000);
        let br_changed = cfg.bitrate_kbps != new_br;
        cfg.bitrate_kbps = new_br;
        cfg.audio_volume = audio_volume.clamp(0.0, 2.0);
        if audio_source_id.is_some() {
            cfg.audio_source_id = audio_source_id.filter(|s| !s.trim().is_empty());
        }
        cfg.peer_input_modes = peer_input_modes;
        if let Some(mouse_map) = peer_mouse_enabled {
            cfg.peer_mouse_enabled = mouse_map;
        }
        if let Some(players) = pad_players {
            // Player 1, 0 is the streamer's own controller, viewers get 2 and up
            cfg.pad_players = players.into_iter().map(|(k, v)| (k, v.clamp(1, 15))).collect();
        }
        cfg.ws_port = ws_port;
        (br_changed, cfg.clone())
    };

    // Screen sharing: viewers that lost their controller permission, or whose controllers moved to another
    // player, must not leave buttons pressed on the player devices
    let remote_play_pads = stream_mgr.inner.remote_play_pads.load(Ordering::Relaxed);
    if !remote_play_pads {
        let may_use_pads = |cfg: &StreamConfig, peer: &str| {
            matches!(cfg.peer_input_modes.get(peer), Some(PeerInputMode::Controller) | Some(PeerInputMode::All))
        };
        if before.pad_players != updated.pad_players {
            stream_mgr.release_peer_controllers(None);
        } else {
            for peer in before.peer_input_modes.keys() {
                if may_use_pads(&before, peer) && !may_use_pads(&updated, peer) {
                    stream_mgr.release_peer_controllers(Some(peer));
                }
            }
        }
    }

    if let Ok(mut kbms) = stream_mgr.inner.virtual_kbm_devices.lock() {
        kbms.retain(|peer_id, _| {
            let mode = updated
                .peer_input_modes
                .get(peer_id)
                .copied()
                .unwrap_or(PeerInputMode::Off);
            mode == PeerInputMode::Keyboard || mode == PeerInputMode::All
        });
    }

    if bitrate_changed && updated.active {
        if let Ok(mut stdin_guard) = stream_mgr.inner.portal_stdin.lock() {
            if let Some(stdin) = stdin_guard.as_mut() {
                let _ = writeln!(stdin, "CONFIG:{}", updated.bitrate_kbps);
                let _ = stdin.flush();
            }
        }
    }

    // Viewers learn about changed input permissions right away, not only with the next periodic packet, so a
    // viewer whose mouse is no longer accepted releases it immediately
    if updated.active && (before.peer_input_modes != updated.peer_input_modes || before.peer_mouse_enabled != updated.peer_mouse_enabled) {
        if let Some(transport) = stream_mgr.get_transport() {
            let pkt = stream_mgr.stream_state_packet(&transport.user_id);
            stream_mgr.broadcast_packet(&pkt).await;
        }
    }

    Ok(updated)
}

/// Lets a WATCHING device, e.g. a handheld in Remote Play request a live quality change on
/// whichever device is streaming to it, the opposite direction of `update_stream_settings`, which
/// is for the streamer changing their OWN quality
///
/// # Arguments
/// * `target_user_id` - String
/// * `bitrate_kbps` - u32
/// * `state` - State<, CallManager>
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn send_remote_bitrate_request(
    target_user_id: String,
    bitrate_kbps: u32,
    state: State<'_, CallManager>,
) -> Result<(), String> {
    state
        .stream_manager()
        .send_bitrate_request(&target_user_id, bitrate_kbps)
        .await;
    Ok(())
}

/// Viewer: automatic quality on, `target_user_id` = the streaming peer or off, `None`. Start values are
/// the currently requested H.264 bitrate and JPEG quality
///
/// # Arguments
/// * `target_user_id` - Option<String>
/// * `start_kbps` - u32
/// * `start_jpeg_quality` - u32
/// * `state` - State<, CallManager>
#[tauri::command]
pub fn set_stream_auto_quality(
    target_user_id: Option<String>,
    start_kbps: u32,
    start_jpeg_quality: u32,
    state: State<'_, CallManager>,
) {
    rp_log!(
        "[RP-AUTO] automatic quality {} (start {} kbps / q{})",
        if target_user_id.is_some() { "on" } else { "off" },
        start_kbps,
        start_jpeg_quality
    );
    state.stream_manager().set_auto_quality(target_user_id, start_kbps, start_jpeg_quality);
}

/// Viewer: the local H.264 decoder fell behind, queue full, only used by the automatic quality
///
/// # Arguments
/// * `peer_id` - String
/// * `state` - State<, CallManager>
#[tauri::command]
pub fn report_stream_decoder_lag(peer_id: String, state: State<'_, CallManager>) {
    state.stream_manager().report_decoder_lag(&peer_id);
}

/// Lets a WATCHING device, Remote Play set the picture quality on the streaming device: a fixed JPEG
/// quality, `None` = derived from the bitrate and optional full chroma resolution, 4:4:4
///
/// # Arguments
/// * `target_user_id` - String
/// * `jpeg_quality` - Option<u32>
/// * `chroma444` - bool
/// * `max_fps` - Option<u32>
/// * `max_width` - Option<u32>
/// * `max_height` - Option<u32>
/// * `state` - State<, CallManager>
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn send_remote_quality_request(
    target_user_id: String,
    jpeg_quality: Option<u32>,
    chroma444: bool,
    max_fps: Option<u32>,
    max_width: Option<u32>,
    max_height: Option<u32>,
    state: State<'_, CallManager>,
) -> Result<(), String> {
    let max_res = max_width.zip(max_height).filter(|(w, h)| *w > 0 && *h > 0);
    state
        .stream_manager()
        .send_quality_request(&target_user_id, jpeg_quality, chroma444, max_fps.unwrap_or(60), max_res)
        .await;
    Ok(())
}

/// Viewer -> Remote Play host: switch the running stream to another codec, `jpeg` | `h264`
///
/// # Arguments
/// * `target_user_id` - String
/// * `codec` - String
/// * `h264_qp` - Option<u32>
/// * `state` - State<, CallManager>
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn send_remote_codec_request(
    target_user_id: String,
    codec: String,
    h264_qp: Option<u32>,
    state: State<'_, CallManager>,
) -> Result<(), String> {
    state
        .stream_manager()
        .send_codec_request(&target_user_id, &codec, h264_qp.unwrap_or(0))
        .await;
    Ok(())
}

/// Viewer -> streamer: request a fresh H.264 keyframe, frame lost / decoder, restart
///
/// # Arguments
/// * `target_user_id` - String
/// * `state` - State<, CallManager>
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn send_remote_keyframe_request(
    target_user_id: String,
    state: State<'_, CallManager>,
) -> Result<(), String> {
    state.stream_manager().send_keyframe_request(&target_user_id).await;
    Ok(())
}

/// Screen sharing: switches the running stream to `codec`, `jpeg` | `h264` chosen by the streamer. Restarts only
/// the capture, the portal reuses the saved selection, no dialog, viewers detect the codec from the frames
///
/// # Arguments
/// * `codec` - String
/// * `h264_qp` - Option<u32>
/// * `state` - State<, CallManager>
///
/// # Returns
/// Result<StreamConfig, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub async fn set_screen_stream_codec(
    codec: String,
    h264_qp: Option<u32>,
    state: State<'_, CallManager>,
) -> Result<StreamConfig, String> {
    switch_share_codec(state.stream_manager(), &codec, h264_qp.unwrap_or(0)).await
}

/// Helper Method: Screen sharing: switches the running share to `codec`, restarts the capture helper on the same source or
/// remembers it for the next share
///
/// # Arguments
/// * `stream_mgr` - StreamManager
/// * `codec` - &str
/// * `h264_qp` - u32
///
/// # Returns
/// Result<StreamConfig, String>
///
/// # Errors
/// Err with the reason when it fails
async fn switch_share_codec(stream_mgr: StreamManager, codec: &str, h264_qp: u32) -> Result<StreamConfig, String> {
    let codec: &'static str = if codec == "h264" { "h264" } else { "jpeg" };
    let qp = if codec == "h264" { h264_qp.min(51) } else { 0 };
    let cfg = stream_mgr.get_config();
    if stream_mgr.inner.remote_play_pads.load(Ordering::Relaxed) {
        return Ok(cfg);
    }
    if !cfg.active {
        // Not sharing: only remembered for the next share's start
        let mut c = stream_mgr.inner.stream_config.lock().unwrap();
        c.h264_qp = qp;
        return Ok(c.clone());
    }
    // Same codec and same H.264 mode, bitrate vs. constant quality: the QP changes live
    if cfg.codec == codec && (qp > 0) == (cfg.h264_qp > 0) {
        if qp > 0 && qp != cfg.h264_qp {
            stream_mgr.send_portal_control(&format!("H264QP:{}", qp));
        }
        let mut c = stream_mgr.inner.stream_config.lock().unwrap();
        c.h264_qp = qp;
        return Ok(c.clone());
    }
    let (br, tw, th) = (cfg.bitrate_kbps, cfg.target_width, cfg.target_height);
    let res_cap = parse_share_res(&cfg.max_res);
    let mgr_stop = stream_mgr.clone();
    let _ = tokio::task::spawn_blocking(move || mgr_stop.stop_video_pipeline()).await;
    // Same monitor/window as the running share, restore token, no dialog
    let source = CaptureSource::Portal { reuse_selection: true };
    let helper = tokio::task::spawn_blocking(move || start_capture_helper(source, br, tw, th, codec, qp, res_cap))
        .await
        .map_err(|e| e.to_string())??;
    let CaptureHelper { child, stdin, stdout, node_id, codec: used_codec } = helper;
    stream_mgr.store_portal_session(child, stdin, node_id);
    let updated = {
        let mut c = stream_mgr.inner.stream_config.lock().unwrap();
        c.codec = used_codec.to_string();
        c.h264_qp = if used_codec == "h264" { qp } else { 0 };
        c.source_id = Some(format!("pipewire:{}", node_id));
        c.clone()
    };
    stream_mgr.start_stream_engine_with_stdout(stdout);
    stream_mgr.apply_streamer_picture(&updated);
    rp_log!("[RP-DIAG] screen share: codec now {} qp={} (requested {} qp={})", used_codec, updated.h264_qp, codec, qp);
    Ok(updated)
}

/// Screen sharing: the streamer's picture settings, MJPEG quality, 4:4:4, frame rate and resolution cap, also
/// callable before a share starts, applied live to a running share
///
/// # Arguments
/// * `jpeg_quality` - Option<u32>
/// * `chroma444` - bool
/// * `max_fps` - u32
/// * `max_res` - String
/// * `state` - State<, CallManager>
///
/// # Returns
/// StreamConfig
#[tauri::command]
pub fn set_screen_share_picture(
    jpeg_quality: Option<u32>,
    chroma444: bool,
    max_fps: u32,
    max_res: String,
    state: State<'_, CallManager>,
) -> StreamConfig {
    let stream_mgr = state.stream_manager();
    let updated = {
        let mut c = stream_mgr.inner.stream_config.lock().unwrap();
        c.jpeg_quality = jpeg_quality.map(|q| q.clamp(10, 100));
        c.chroma_444 = chroma444;
        c.max_fps = max_fps.min(1000);
        c.max_res = match parse_share_res(&max_res) {
            Some((w, h)) => format!("{}x{}", w, h),
            None => "full".to_string(),
        };
        c.clone()
    };
    if updated.active && !stream_mgr.inner.remote_play_pads.load(Ordering::Relaxed) {
        stream_mgr.apply_streamer_picture(&updated);
    }
    stream_mgr.get_config()
}

/// Viewer in a call: players, 0-based the streamer `peer_id` gave our controllers, by local pad slot
///
/// # Arguments
/// * `peer_id` - String
/// * `state` - State<, CallManager>
///
/// # Returns
/// HashMap<u8, u8>
#[tauri::command]
pub fn get_stream_pad_players(peer_id: String, state: State<'_, CallManager>) -> HashMap<u8, u8> {
    state.stream_manager().streamer_pad_players(&peer_id)
}

/// Viewer in a call: which of our inputs the streamer `peer_id` accepts
///
/// # Arguments
/// * `peer_id` - String
/// * `state` - State<, CallManager>
///
/// # Returns
/// InputPermissions
#[tauri::command]
pub fn get_stream_input_permissions(peer_id: String, state: State<'_, CallManager>) -> InputPermissions {
    state.stream_manager().streamer_input_permissions(&peer_id)
}

/// Screen sharing: the viewer controllers seen this session and the players they control
///
/// # Arguments
/// * `state` - State<, CallManager>
///
/// # Returns
/// Vec<StreamControllerInfo>
#[tauri::command]
pub fn get_stream_controllers(state: State<'_, CallManager>) -> Vec<StreamControllerInfo> {
    state.stream_manager().stream_controllers()
}

/// Shows, or stops showing the own outgoing stream locally: the streamer's preview in a call, `audio` false
/// or the Remote Play host's "watch the stream here" window, `audio` true
///
/// # Arguments
/// * `enabled` - bool
/// * `audio` - bool
/// * `state` - State<, CallManager>
#[tauri::command]
pub fn set_stream_self_view(enabled: bool, audio: bool, state: State<'_, CallManager>) {
    let stream_mgr = state.stream_manager();
    stream_mgr.set_self_view(enabled.then(|| SelfView { audio: audio.then(|| state.audio_jitter_buffers()) }));
    rp_log!("[RP-DIAG] self view {}{}", if enabled { "on" } else { "off" }, if enabled && audio { " (with sound)" } else { "" });
}

/// Sends input to the host of the watched stream
///
/// # Arguments
/// * `target_user_id` - host
/// * `input` - pad state
/// * `state` - call manager of the app
///
/// # Returns
/// Ok when sent
///
/// # Errors
/// Err without call
#[tauri::command]
pub async fn send_remote_input(
    target_user_id: String,
    input: RemoteInputPayload,
    state: State<'_, CallManager>,
) -> Result<(), String> {
    let stream_mgr = state.stream_manager();
    let compact = input.to_compact_binary();
    stream_mgr
        .send_compact_input_bytes(&target_user_id, input.pad_id, &compact)
        .await;

    if !input.keys.is_empty()
        || input.mouse_dx != 0
        || input.mouse_dy != 0
        || input.mouse_wheel != 0
        || input.mouse_buttons != 0
    {
        let keycodes: Vec<u16> = input
            .keys
            .iter()
            .filter_map(|k| dom_code_to_linux_key(k))
            .collect();
        stream_mgr
            .send_compact_kbm_bytes(
                &target_user_id,
                input.mouse_dx.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
                input.mouse_dy.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
                input.mouse_wheel.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
                input.mouse_buttons,
                &keycodes,
            )
            .await;
    }

    Ok(())
}

#[cfg(test)]
#[path = "../../tests/streaming/mod_test.rs"]
mod share_tests;
