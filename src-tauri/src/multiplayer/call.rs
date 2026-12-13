//! Call manager handling P2P Voice Chat, PipeWire `pacat` + pure-Rust DSP with 100ms pre/post roll
//! and delegating Screen/Window Sharing & Remote Input to `StreamManager`.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, State};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, RwLock};

use crate::multiplayer::virtual_lan::{build_relay_message, PeerInfo, SignalingMessage};
#[allow(unused_imports)]
pub use crate::streaming::{
    build_stream_state_packet, get_shareable_sources, send_remote_input, set_watching_stream,
    start_screen_stream, stop_screen_stream, update_stream_settings, PeerInputMode,
    RemoteInputPayload, ShareableSource, StreamConfig, StreamFrameEvent, StreamManager,
    MAGIC_RINPUT, MAGIC_SAUDIO, MAGIC_SSTATE, MAGIC_VIDEO,
};

// Magic headers for Voice packets
pub const MAGIC_VOICE: &[u8] = b"FREAM_VC:";
pub const MAGIC_VSTATE: &[u8] = b"FREAM_VS:";

// 480 samples @ 24,000 Hz = 20ms frame
pub const VOICE_FRAME_SAMPLES: usize = 480;
// 100ms Pre-Roll & 100ms Post-Roll, 5 frames * 20ms = 100ms
const VOICE_PRE_ROLL_FRAMES: usize = 5;
const VOICE_POST_ROLL_FRAMES: usize = 5;

const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Voice settings of the user
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceConfig {
    pub in_voice: bool,
    pub muted: bool,
    pub deafened: bool,
    pub noise_suppression: bool,
    pub volume_gate: f32,
    #[serde(default = "default_one")]
    pub input_volume: f32,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
}

/// Helper Method: Serde default 1.0
///
/// # Returns
/// 1.0
fn default_one() -> f32 {
    1.0
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            in_voice: false,
            muted: false,
            deafened: false,
            noise_suppression: true,
            volume_gate: 0.04,
            input_volume: 1.0,
            input_device: None,
            output_device: None,
        }
    }
}

/// Local volume and mute of a peer
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerLocalVoiceSetting {
    pub volume: f32,
    pub muted: bool,
}

impl Default for PeerLocalVoiceSetting {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
        }
    }
}

/// Audio device or app stream to choose
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceOption {
    pub id: String,
    pub label: String,
}

/// Inputs and outputs of the system
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevices {
    pub inputs: Vec<AudioDeviceOption>,
    pub outputs: Vec<AudioDeviceOption>,
}

/// Pure-Rust voice band-pass and adaptive noise-floor suppressor, 24 kHz
struct VoiceDspFilter {
    hp_prev_in: f32,
    hp_prev_out: f32,
    lp_prev_out: f32,
    noise_floor: f32,
    envelope: f32,
}

impl VoiceDspFilter {
    fn new() -> Self {
        Self {
            hp_prev_in: 0.0,
            hp_prev_out: 0.0,
            lp_prev_out: 0.0,
            noise_floor: 0.004,
            envelope: 0.0,
        }
    }

    /// Helper Method: High pass, low pass and noise gate on a mic frame
    ///
    /// # Arguments
    /// * `samples` - samples, changed in place
    fn process_frame(&mut self, samples: &mut [f32]) {
        let hp_alpha = 0.976f32;
        let lp_alpha = 0.65f32;

        let mut energy_sum = 0.0f32;
        for s in samples.iter_mut() {
            let x = *s;
            let hp = hp_alpha * (self.hp_prev_out + x - self.hp_prev_in);
            self.hp_prev_in = x;
            self.hp_prev_out = hp;

            let lp = self.lp_prev_out + lp_alpha * (hp - self.lp_prev_out);
            self.lp_prev_out = lp;

            *s = lp;
            energy_sum += lp * lp;
        }

        let rms = (energy_sum / (samples.len() as f32)).sqrt();

        if rms < self.noise_floor {
            self.noise_floor = 0.90 * self.noise_floor + 0.10 * rms;
        } else {
            self.noise_floor = (0.998 * self.noise_floor + 0.002 * rms).min(0.025);
        }

        if rms > self.envelope {
            self.envelope = 0.65 * self.envelope + 0.35 * rms;
        } else {
            self.envelope = 0.92 * self.envelope + 0.08 * rms;
        }

        let threshold = (self.noise_floor * 2.2).max(0.003);
        let gain = if self.envelope < threshold {
            (self.envelope / threshold).powi(2)
        } else {
            1.0
        };

        for s in samples.iter_mut() {
            *s = (*s * gain).clamp(-1.0, 1.0);
        }
    }
}

/// Helper Method: Unix time
///
/// # Returns
/// Milliseconds since 1970
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Standard Base64
///
/// # Arguments
/// * `input` - bytes
///
/// # Returns
/// Base64 text
pub fn base64_encode(input: &[u8]) -> String {
    let mut out = Vec::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(B64_CHARS[((triple >> 18) & 0x3F) as usize]);
        out.push(B64_CHARS[((triple >> 12) & 0x3F) as usize]);
        if chunk.len() > 1 {
            out.push(B64_CHARS[((triple >> 6) & 0x3F) as usize]);
        } else {
            out.push(b'=');
        }
        if chunk.len() > 2 {
            out.push(B64_CHARS[(triple & 0x3F) as usize]);
        } else {
            out.push(b'=');
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Packet with voice state for peers
///
/// # Arguments
/// * `user_id` - own user
/// * `cfg` - voice config
///
/// # Returns
/// Packet bytes
pub fn build_voice_state_packet(user_id: &str, cfg: &VoiceConfig) -> Vec<u8> {
    let payload = format!(
        "{}:{}:{}:{}",
        user_id,
        if cfg.in_voice { 1 } else { 0 },
        if cfg.muted { 1 } else { 0 },
        if cfg.deafened { 1 } else { 0 }
    );
    let mut pkt = Vec::with_capacity(MAGIC_VSTATE.len() + payload.len());
    pkt.extend_from_slice(MAGIC_VSTATE);
    pkt.extend_from_slice(payload.as_bytes());
    pkt
}

/// Shared transport handle provided by `MultiplayerManager` while a Virtual LAN session is active
#[derive(Clone)]
pub struct CallTransport {
    pub user_id: String,
    pub network_id: String,
    pub udp_socket: Arc<UdpSocket>,
    pub ws_outbound_tx: mpsc::UnboundedSender<SignalingMessage>,
    pub peers: Arc<RwLock<HashMap<String, PeerInfo>>>,
    /// [RP-DIAG] Live status of the signaling WebSocket `/api/ws/signaling` to the backend
    /// not the local binary WebSocket that delivers decoded frames to the viewer window
    pub signaling_connected: Arc<AtomicBool>,
    /// Own addresses offered for P2P, `ip:port`, shown for debugging
    pub own_candidates: Vec<String>,
}

/// Shared state of a call, transport, configs and threads
struct CallRuntime {
    transport: Mutex<Option<CallTransport>>,
    voice_stop_tx: Mutex<Option<Arc<AtomicBool>>>,
    preview_stop_tx: Mutex<Option<Arc<AtomicBool>>>,
    pub voice_config: Arc<Mutex<VoiceConfig>>,
    pub peer_voice_settings: Arc<Mutex<HashMap<String, PeerLocalVoiceSetting>>>,
    audio_jitter_buffers: Arc<Mutex<HashMap<String, VecDeque<f32>>>>,
    stream_manager: StreamManager,
}

/// Voice and stream of a call
#[derive(Clone)]
pub struct CallManager {
    inner: Arc<CallRuntime>,
}

impl Default for CallManager {
    fn default() -> Self {
        Self {
            inner: Arc::new(CallRuntime {
                transport: Mutex::new(None),
                voice_stop_tx: Mutex::new(None),
                preview_stop_tx: Mutex::new(None),
                voice_config: Arc::new(Mutex::new(VoiceConfig::default())),
                peer_voice_settings: Arc::new(Mutex::new(HashMap::new())),
                audio_jitter_buffers: Arc::new(Mutex::new(HashMap::new())),
                stream_manager: StreamManager::new(),
            }),
        }
    }
}

impl CallManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stream part of the call
    ///
    /// # Returns
    /// StreamManager
    pub fn stream_manager(&self) -> StreamManager {
        self.inner.stream_manager.clone()
    }

    /// Audio buffers mixed by the speaker playback, `stream:<peer>` = a stream's sound
    ///
    /// # Returns
    /// Arc<Mutex<HashMap<String, VecDeque<f32>>>>
    pub fn audio_jitter_buffers(&self) -> Arc<Mutex<HashMap<String, VecDeque<f32>>>> {
        self.inner.audio_jitter_buffers.clone()
    }

    /// Keeps only the stream audio buffer of the watched peer
    ///
    /// # Arguments
    /// * `watching_peer` - watched peer, None for none
    pub fn retain_stream_jitter_buffers(&self, watching_peer: Option<&str>) {
        let mut buffers = self.inner.audio_jitter_buffers.lock().unwrap();
        buffers.retain(|k, _| {
            if let Some(stream_peer) = k.strip_prefix("stream:") {
                watching_peer == Some(stream_peer)
            } else {
                true
            }
        });
    }

    /// Packet belongs to voice
    ///
    /// # Arguments
    /// * `data` - packet
    ///
    /// # Returns
    /// true for voice packets
    pub fn is_call_packet(data: &[u8]) -> bool {
        data.starts_with(MAGIC_VOICE)
            || data.starts_with(MAGIC_VSTATE)
            || StreamManager::is_stream_packet(data)
    }

    /// Uses the transport of a call, starts voice and streaming
    ///
    /// # Arguments
    /// * `app` - app handle
    /// * `transport` - call transport
    pub fn attach_session(&self, app: &AppHandle, transport: CallTransport) {
        {
            let mut vcfg = self.inner.voice_config.lock().unwrap();
            vcfg.in_voice = false;
        }
        self.inner.audio_jitter_buffers.lock().unwrap().clear();
        self.inner.stream_manager.attach_session(transport.clone());

        *self.inner.transport.lock().unwrap() = Some(transport);
        self.restart_voice_engine(app);
    }

    /// Ends voice and streaming of the call
    pub fn detach_session(&self) {
        *self.inner.transport.lock().unwrap() = None;

        if let Ok(mut vguard) = self.inner.voice_stop_tx.lock() {
            if let Some(vstop) = vguard.take() {
                vstop.store(true, Ordering::Relaxed);
            }
        }
        self.inner.stream_manager.detach_session();
        self.inner.audio_jitter_buffers.lock().unwrap().clear();

        if let Ok(mut vcfg) = self.inner.voice_config.lock() {
            vcfg.in_voice = false;
        }
    }

    /// Voice and stream config
    ///
    /// # Returns
    /// Both configs
    pub fn get_configs(&self) -> (VoiceConfig, StreamConfig) {
        let voice = self.inner.voice_config.lock().unwrap().clone();
        let stream = self.inner.stream_manager.get_config();
        (voice, stream)
    }

    /// Voice and stream state packets
    ///
    /// # Arguments
    /// * `user_id` - own user
    ///
    /// # Returns
    /// Voice and stream packet
    pub fn build_state_packets(&self, user_id: &str) -> (Vec<u8>, Vec<u8>) {
        let vcfg = self.inner.voice_config.lock().unwrap().clone();
        (
            build_voice_state_packet(user_id, &vcfg),
            self.inner.stream_manager.stream_state_packet(user_id),
        )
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

    /// Handles a voice or stream packet of a peer
    ///
    /// # Arguments
    /// * `data` - packet
    /// * `is_udp` - came over UDP
    /// * `app` - app handle
    pub async fn handle_incoming_packet(&self, data: &[u8], is_udp: bool, app: &AppHandle) {
        if StreamManager::is_stream_packet(data) {
            self.inner
                .stream_manager
                .handle_incoming_packet(data, &self.inner.audio_jitter_buffers, app)
                .await;
            return;
        }

        let Some(transport) = self.get_transport() else {
            return;
        };
        let now_ms = now_millis();

        if data.starts_with(MAGIC_VSTATE) {
            let text = String::from_utf8_lossy(&data[MAGIC_VSTATE.len()..]);
            let parts: Vec<&str> = text.split(':').collect();
            if parts.len() == 4 {
                let sender_id = parts[0].to_string();
                let in_voice = parts[1] == "1";
                let muted = parts[2] == "1";
                let deafened = parts[3] == "1";
                let mut changed = false;
                {
                    let mut guard = transport.peers.write().await;
                    if let Some(peer) = guard.get_mut(&sender_id) {
                        if is_udp {
                            peer.last_udp_packet_ms = now_ms;
                        } else {
                            peer.last_relay_packet_ms = now_ms;
                        }
                        if peer.in_voice != in_voice
                            || peer.is_muted != muted
                            || peer.is_deafened != deafened
                        {
                            peer.in_voice = in_voice;
                            peer.is_muted = muted;
                            peer.is_deafened = deafened;
                            changed = true;
                        }
                    }
                }
                if changed {
                    let _ = app.emit("fream://multiplayer-peer-updated", &sender_id);
                }
            }
        } else if data.starts_with(MAGIC_VOICE) {
            let body = &data[MAGIC_VOICE.len()..];
            if let Some(colon_pos) = body.iter().position(|&b| b == b':') {
                let sender_id = String::from_utf8_lossy(&body[..colon_pos]).to_string();
                let pcm_bytes = &body[colon_pos + 1..];

                {
                    let mut guard = transport.peers.write().await;
                    if let Some(peer) = guard.get_mut(&sender_id) {
                        peer.last_voice_packet_ms = now_ms;
                        peer.in_voice = true;
                    }
                }

                let mut buffers = self.inner.audio_jitter_buffers.lock().unwrap();
                let queue = buffers.entry(sender_id).or_default();
                if queue.len() > 3600 {
                    queue.drain(..1200);
                }
                for chunk in pcm_bytes.chunks_exact(2) {
                    let s = i16::from_le_bytes([chunk[0], chunk[1]]);
                    queue.push_back((s as f32) / 32768.0);
                }
            }
        }
    }

    /// Restarts mic and playback with the current config
    ///
    /// # Arguments
    /// * `app` - app handle
    pub fn restart_voice_engine(&self, app: &AppHandle) {
        let Some(transport) = self.get_transport() else {
            return;
        };

        if let Ok(mut guard) = self.inner.voice_stop_tx.lock() {
            if let Some(old_stop) = guard.take() {
                old_stop.store(true, Ordering::Relaxed);
            }

            let new_stop = Arc::new(AtomicBool::new(false));
            *guard = Some(new_stop.clone());

            let (voice_tx, mut voice_rx) = mpsc::unbounded_channel::<Vec<u8>>();
            let udp = transport.udp_socket.clone();
            let ws_tx = transport.ws_outbound_tx.clone();
            let our_user_id = transport.user_id.clone();
            let net_id = transport.network_id.clone();
            let peers = transport.peers.clone();
            let stop_async_flag = new_stop.clone();

            tokio::spawn(async move {
                while let Some(pkt) = voice_rx.recv().await {
                    if stop_async_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let peers_guard = peers.read().await;
                    for peer in peers_guard.values() {
                        if peer.in_voice {
                            if peer.connected {
                                if let Some(endpoint) = peer.endpoint {
                                    let _ = udp.send_to(&pkt, endpoint).await;
                                }
                            } else if peer.relayed {
                                let _ = ws_tx.send(build_relay_message(
                                    &our_user_id,
                                    &peer.user_id,
                                    &net_id,
                                    &pkt,
                                ));
                            }
                        }
                    }
                }
            });

            start_voice_threads(
                app.clone(),
                transport.user_id,
                self.inner.voice_config.clone(),
                self.inner.stream_manager.stream_config_arc(),
                self.inner.peer_voice_settings.clone(),
                self.inner.audio_jitter_buffers.clone(),
                voice_tx,
                new_stop,
            );
        }
    }

    /// Starts or stops the mic test outside a call
    ///
    /// # Arguments
    /// * `app` - app handle
    /// * `want_active` - test wanted
    pub fn restart_preview_mic_if_needed(&self, app: &AppHandle, want_active: bool) {
        let mut guard = self.inner.preview_stop_tx.lock().unwrap();
        if let Some(old_stop) = guard.take() {
            old_stop.store(true, Ordering::Relaxed);
        }

        let in_voice = self.inner.voice_config.lock().unwrap().in_voice;
        if !want_active || in_voice {
            return;
        }

        let new_stop = Arc::new(AtomicBool::new(false));
        *guard = Some(new_stop.clone());

        let cfg_in = self.inner.voice_config.clone();
        let app_in = app.clone();

        std::thread::spawn(move || {
            let wanted_in = cfg_in.lock().unwrap().input_device.clone();
            let mut cmd = crate::system::host_env::command("pacat");
            cmd.args([
                "--record",
                "--raw",
                "--rate=24000",
                "--channels=1",
                "--format=s16le",
                "--latency-msec=20",
            ]);
            if let Some(ref target) = wanted_in {
                if !target.trim().is_empty() {
                    cmd.arg(format!("--device={}", target.trim()));
                }
            }
            cmd.stdout(Stdio::piped()).stderr(Stdio::null());

            let Ok(mut child) = cmd.spawn() else { return };
            let Some(mut stdout) = child.stdout.take() else {
                let _ = child.kill();
                return;
            };

            let mut dsp = VoiceDspFilter::new();
            let mut raw_bytes = [0u8; VOICE_FRAME_SAMPLES * 2];
            let mut samples_f32 = [0.0f32; VOICE_FRAME_SAMPLES];
            let mut last_meter_emit = Instant::now();

            while !new_stop.load(Ordering::Relaxed) {
                if stdout.read_exact(&mut raw_bytes).is_err() {
                    break;
                }
                let (use_dsp, input_vol) = {
                    let c = cfg_in.lock().unwrap();
                    (c.noise_suppression, c.input_volume.clamp(0.0, 2.0))
                };
                for (i, b) in raw_bytes.chunks_exact(2).enumerate() {
                    let s = i16::from_le_bytes([b[0], b[1]]);
                    samples_f32[i] = (s as f32) / 32768.0;
                }
                if use_dsp {
                    dsp.process_frame(&mut samples_f32);
                }
                for s in samples_f32.iter_mut() {
                    *s = (*s * input_vol).clamp(-1.0, 1.0);
                }
                let sum_sq: f32 = samples_f32.iter().map(|s| s * s).sum();
                let rms = (sum_sq / (VOICE_FRAME_SAMPLES as f32)).sqrt();
                let ui_level = (rms * 4.5).clamp(0.0, 1.0);

                if last_meter_emit.elapsed() >= Duration::from_millis(60) {
                    let _ = app_in.emit("fream://voice-mic-level", ui_level);
                    last_meter_emit = Instant::now();
                }
            }

            let _ = child.kill();
            let _ = child.wait();
        });
    }
}

/// Inputs and outputs from PipeWire
///
/// # Returns
/// AudioDevices
pub fn query_pipewire_audio_devices() -> AudioDevices {
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();

    if let Ok(output) = crate::system::host_env::command("pw-dump").output() {
        if output.status.success() {
            if let Ok(nodes) = serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout) {
                for node in nodes {
                    let Some(props) = node.get("info").and_then(|i| i.get("props")) else {
                        continue;
                    };
                    let Some(media_class) = props.get("media.class").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let Some(node_name) = props.get("node.name").and_then(|v| v.as_str()) else {
                        continue;
                    };

                    let description = props
                        .get("node.description")
                        .and_then(|v| v.as_str())
                        .or_else(|| props.get("node.nick").and_then(|v| v.as_str()))
                        .unwrap_or(node_name);

                    let option = AudioDeviceOption {
                        id: node_name.to_string(),
                        label: description.to_string(),
                    };

                    if media_class == "Audio/Source" || media_class == "Audio/Source/Virtual" {
                        if !inputs.iter().any(|d: &AudioDeviceOption| d.id == option.id) {
                            inputs.push(option);
                        }
                    } else if media_class == "Audio/Sink" || media_class == "Audio/Duplex" {
                        if !outputs.iter().any(|d: &AudioDeviceOption| d.id == option.id) {
                            outputs.push(option);
                        }
                    }
                }
            }
        }
    }

    AudioDevices { inputs, outputs }
}

/// Audio streams of running apps
///
/// # Returns
/// List of streams
pub fn query_pipewire_app_audio_streams() -> Vec<AudioDeviceOption> {
    let mut apps = Vec::new();
    let our_pid = std::process::id();

    if let Ok(output) = crate::system::host_env::command("pw-dump").output() {
        if output.status.success() {
            if let Ok(nodes) = serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout) {
                for node in nodes {
                    let Some(props) = node.get("info").and_then(|i| i.get("props")) else {
                        continue;
                    };
                    let media_class = props
                        .get("media.class")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if media_class != "Stream/Output/Audio" {
                        continue;
                    }

                    let app_name = props
                        .get("application.name")
                        .and_then(|v| v.as_str())
                        .or_else(|| props.get("node.name").and_then(|v| v.as_str()))
                        .unwrap_or("");
                    let binary_name = props
                        .get("application.process.binary")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let node_pid = props
                        .get("application.process.id")
                        .and_then(|v| {
                            v.as_u64()
                                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                        })
                        .unwrap_or(0) as u32;

                    let lower_app = app_name.to_lowercase();
                    let lower_bin = binary_name.to_lowercase();
                    if node_pid == our_pid
                        || lower_app.contains("pacat")
                        || lower_bin.contains("pacat")
                        || lower_app.contains(" pipewire")
                        || lower_app.contains("libcanberra")
                        || lower_app.contains("speech-dispatcher")
                    {
                        continue;
                    }

                    let serial_opt = props.get("object.serial").and_then(|v| {
                        v.as_u64()
                            .map(|n| n.to_string())
                            .or_else(|| v.as_str().map(String::from))
                    });

                    let Some(serial) = serial_opt else { continue };

                    let media_name = props
                        .get("media.name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let label =
                        if !app_name.is_empty() && !media_name.is_empty() && app_name != media_name
                        {
                            format!("{} ({})", app_name, media_name)
                        } else if !app_name.is_empty() {
                            app_name.to_string()
                        } else {
                            format!("App Stream #{}", serial)
                        };

                    if !apps.iter().any(|a: &AudioDeviceOption| a.id == serial) {
                        apps.push(AudioDeviceOption { id: serial, label });
                    }
                }
            }
        }
    }

    apps
}

/// Serial of the app stream to capture
///
/// # Arguments
/// * `preferred_id` - wanted stream, None for the first
///
/// # Returns
/// Serial, None if no stream
pub fn find_target_app_audio_serial(preferred_id: Option<&str>) -> Option<String> {
    let streams = query_pipewire_app_audio_streams();
    if streams.is_empty() {
        return None;
    }

    if let Some(pref) = preferred_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(matched) = streams
            .iter()
            .find(|s| s.id == pref || s.label.eq_ignore_ascii_case(pref))
        {
            return Some(matched.id.clone());
        }
    }

    streams.first().map(|s| s.id.clone())
}

/// Helper Method: Starts mic capture, encoding and playback
///
/// # Arguments
/// * `app` - app handle
/// * `user_id` - own user
/// * `voice_config` - voice config
/// * `stream_config` - stream config
/// * `peer_voice_settings` - volume and mute per peer
/// * `audio_jitter_buffers` - audio buffers per sender
/// * `voice_outbound_tx` - voice packets to send
/// * `stop_flag` - set to stop
fn start_voice_threads(
    app: AppHandle,
    user_id: String,
    voice_config: Arc<Mutex<VoiceConfig>>,
    stream_config: Arc<Mutex<StreamConfig>>,
    peer_voice_settings: Arc<Mutex<HashMap<String, PeerLocalVoiceSetting>>>,
    audio_jitter_buffers: Arc<Mutex<HashMap<String, VecDeque<f32>>>>,
    voice_outbound_tx: mpsc::UnboundedSender<Vec<u8>>,
    stop_flag: Arc<AtomicBool>,
) {
    let stop_in = stop_flag.clone();
    let cfg_in = voice_config.clone();
    let app_in = app;

    // 1. Microphone Capture Thread, `pacat --record --raw` @ 24kHz s16le mono
    std::thread::spawn(move || {
        let wanted_in = cfg_in.lock().unwrap().input_device.clone();

        let mut cmd = crate::system::host_env::command("pacat");
        cmd.args([
            "--record",
            "--raw",
            "--rate=24000",
            "--channels=1",
            "--format=s16le",
            "--latency-msec=20",
        ]);

        if let Some(ref target) = wanted_in {
            if !target.trim().is_empty() {
                cmd.arg(format!("--device={}", target.trim()));
            }
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());

        let Ok(mut child) = cmd.spawn() else {
            eprintln!("[CallManager] Failed to spawn pacat for microphone capture.");
            return;
        };

        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            return;
        };

        let mut dsp = VoiceDspFilter::new();
        let mut raw_bytes = [0u8; VOICE_FRAME_SAMPLES * 2];
        let mut samples_f32 = [0.0f32; VOICE_FRAME_SAMPLES];
        let mut last_meter_emit = Instant::now();

        let mut pre_roll_buffer: VecDeque<Vec<u8>> =
            VecDeque::with_capacity(VOICE_PRE_ROLL_FRAMES + 1);
        let mut hangover_frames: usize = 0;

        while !stop_in.load(Ordering::Relaxed) {
            if stdout.read_exact(&mut raw_bytes).is_err() {
                break;
            }

            let (in_voice, muted, deafened, use_dsp, gate, input_vol) = {
                let c = cfg_in.lock().unwrap();
                (
                    c.in_voice,
                    c.muted,
                    c.deafened,
                    c.noise_suppression,
                    c.volume_gate,
                    c.input_volume.clamp(0.0, 2.0),
                )
            };

            for (i, b) in raw_bytes.chunks_exact(2).enumerate() {
                let s = i16::from_le_bytes([b[0], b[1]]);
                samples_f32[i] = (s as f32) / 32768.0;
            }

            if use_dsp {
                dsp.process_frame(&mut samples_f32);
            }

            for s in samples_f32.iter_mut() {
                *s = (*s * input_vol).clamp(-1.0, 1.0);
            }

            let sum_sq: f32 = samples_f32.iter().map(|s| s * s).sum();
            let rms = (sum_sq / (VOICE_FRAME_SAMPLES as f32)).sqrt();
            let ui_level = (rms * 4.5).clamp(0.0, 1.0);

            if last_meter_emit.elapsed() >= Duration::from_millis(60) {
                let _ = app_in.emit("fream://voice-mic-level", ui_level);
                last_meter_emit = Instant::now();
            }

            if !in_voice || muted || deafened {
                pre_roll_buffer.clear();
                hangover_frames = 0;
                continue;
            }

            let mut pkt = Vec::with_capacity(
                MAGIC_VOICE.len() + user_id.len() + 1 + VOICE_FRAME_SAMPLES * 2,
            );
            pkt.extend_from_slice(MAGIC_VOICE);
            pkt.extend_from_slice(user_id.as_bytes());
            pkt.push(b':');
            for &s in &samples_f32 {
                let pcm_i16 = (s * 32767.0).clamp(-32768.0, 32767.0) as i16;
                pkt.extend_from_slice(&pcm_i16.to_le_bytes());
            }

            if ui_level >= gate {
                if hangover_frames == 0 {
                    while let Some(cached_pkt) = pre_roll_buffer.pop_front() {
                        let _ = voice_outbound_tx.send(cached_pkt);
                    }
                }
                hangover_frames = VOICE_POST_ROLL_FRAMES;
                let _ = voice_outbound_tx.send(pkt);
            } else if hangover_frames > 0 {
                hangover_frames -= 1;
                let _ = voice_outbound_tx.send(pkt);
            } else {
                if pre_roll_buffer.len() >= VOICE_PRE_ROLL_FRAMES {
                    pre_roll_buffer.pop_front();
                }
                pre_roll_buffer.push_back(pkt);
            }
        }

        let _ = child.kill();
        let _ = child.wait();
    });

    // 2. Speaker Output Mixing Thread, `pacat --playback --raw` @ 24kHz s16le mono
    let stop_out = stop_flag;
    let cfg_out = voice_config;
    let scfg_out = stream_config;
    let peer_settings_out = peer_voice_settings;
    let buffers_out = audio_jitter_buffers;

    std::thread::spawn(move || {
        let wanted_out = cfg_out.lock().unwrap().output_device.clone();

        let mut cmd = crate::system::host_env::command("pacat");
        cmd.args([
            "--playback",
            "--raw",
            "--rate=24000",
            "--channels=1",
            "--format=s16le",
            "--latency-msec=30",
        ]);

        if let Some(ref target) = wanted_out {
            if !target.trim().is_empty() {
                cmd.arg(format!("--device={}", target.trim()));
            }
        }
        cmd.stdin(Stdio::piped()).stderr(Stdio::inherit());

        let Ok(mut child) = cmd.spawn() else {
            eprintln!("[CallManager] Failed to spawn pacat for speaker playback.");
            return;
        };

        let Some(mut stdin) = child.stdin.take() else {
            let _ = child.kill();
            return;
        };

        let tick_duration = Duration::from_millis(20);
        let mut next_tick = Instant::now() + tick_duration;
        let mut out_bytes = [0u8; VOICE_FRAME_SAMPLES * 2];

        while !stop_out.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now < next_tick {
                std::thread::sleep(next_tick - now);
            } else if now - next_tick > Duration::from_millis(100) {
                next_tick = now;
            }
            next_tick += tick_duration;

            let (in_voice, deafened) = {
                let c = cfg_out.lock().unwrap();
                (c.in_voice, c.deafened)
            };
            let (watching_peer, watching_vol) = {
                let sc = scfg_out.lock().unwrap();
                (
                    sc.watching_peer_id.clone(),
                    sc.watching_volume.clamp(0.0, 2.0),
                )
            };

            if deafened {
                buffers_out
                    .lock()
                    .unwrap()
                    .values_mut()
                    .for_each(|q| q.clear());
                continue;
            }

            let settings = peer_settings_out.lock().unwrap();
            let mut buffers = buffers_out.lock().unwrap();

            let any_active = buffers.values().any(|q| !q.is_empty());
            if !any_active {
                continue;
            }

            for i in 0..VOICE_FRAME_SAMPLES {
                let mut mixed = 0.0f32;
                for (key, queue) in buffers.iter_mut() {
                    if let Some(stream_peer_id) = key.strip_prefix("stream:") {
                        if watching_peer.as_deref() != Some(stream_peer_id)
                            || watching_vol <= 0.001
                        {
                            queue.clear();
                            continue;
                        }
                        if let Some(sample) = queue.pop_front() {
                            mixed += sample * watching_vol;
                        }
                    } else {
                        if !in_voice {
                            queue.clear();
                            continue;
                        }
                        let peer_cfg = settings.get(key);
                        if peer_cfg.map(|p| p.muted).unwrap_or(false) {
                            queue.clear();
                            continue;
                        }
                        let vol = peer_cfg.map(|p| p.volume).unwrap_or(1.0);
                        if let Some(sample) = queue.pop_front() {
                            mixed += sample * vol;
                        }
                    }
                }
                let pcm_i16 = (mixed.clamp(-1.0, 1.0) * 32767.0) as i16;
                let b = pcm_i16.to_le_bytes();
                out_bytes[i * 2] = b[0];
                out_bytes[i * 2 + 1] = b[1];
            }

            if stdin.write_all(&out_bytes).is_err() {
                break;
            }
            let _ = stdin.flush();
        }

        let _ = child.kill();
        let _ = child.wait();
    });
}

// TAURI COMMANDS, Voice Chat

/// Inputs and outputs of the system
///
/// # Returns
/// AudioDevices
///
/// # Errors
/// never
#[tauri::command]
pub fn get_audio_devices() -> Result<AudioDevices, String> {
    Ok(query_pipewire_audio_devices())
}

/// Starts or stops the mic test
///
/// # Arguments
/// * `app` - app handle
/// * `active` - test wanted
/// * `state` - call manager of the app
///
/// # Returns
/// Ok
///
/// # Errors
/// never
#[tauri::command]
pub fn set_voice_test_active(
    app: AppHandle,
    active: bool,
    state: State<'_, CallManager>,
) -> Result<(), String> {
    state.restart_preview_mic_if_needed(&app, active);
    Ok(())
}

/// Changes the voice settings, restarts the engine if needed
///
/// # Arguments
/// * `app` - app handle
/// * `in_voice` - voice on
/// * `muted` - mic muted
/// * `deafened` - sound off
/// * `noise_suppression` - noise filter on
/// * `volume_gate` - gate level
/// * `input_volume` - mic volume
/// * `input_device` - mic device
/// * `output_device` - output device
/// * `state` - call manager of the app
///
/// # Returns
/// Ok when applied
///
/// # Errors
/// never
#[tauri::command]
pub async fn update_voice_settings(
    app: AppHandle,
    in_voice: bool,
    muted: bool,
    deafened: bool,
    noise_suppression: bool,
    volume_gate: f32,
    input_volume: Option<f32>,
    input_device: Option<String>,
    output_device: Option<String>,
    state: State<'_, CallManager>,
) -> Result<VoiceConfig, String> {
    let transport_opt = state.get_transport();
    let is_connected = transport_opt.is_some();

    let (device_changed, voice_toggled, updated_cfg) = {
        let mut cfg = state.inner.voice_config.lock().unwrap();
        let effective_in_voice = if is_connected { in_voice } else { false };
        let dev_changed = cfg.input_device != input_device || cfg.output_device != output_device;
        let v_toggled = cfg.in_voice != effective_in_voice;

        cfg.in_voice = effective_in_voice;
        cfg.deafened = deafened;
        cfg.muted = if deafened { true } else { muted };
        cfg.noise_suppression = noise_suppression;
        cfg.volume_gate = volume_gate.clamp(0.0, 1.0);
        if let Some(vol) = input_volume {
            cfg.input_volume = vol.clamp(0.0, 2.0);
        }
        cfg.input_device = input_device;
        cfg.output_device = output_device;

        (dev_changed, v_toggled, cfg.clone())
    };

    let preview_active = state.inner.preview_stop_tx.lock().unwrap().is_some();
    if preview_active && (device_changed || voice_toggled) {
        state.restart_preview_mic_if_needed(&app, !updated_cfg.in_voice);
    }

    if let Some(transport) = transport_opt {
        if device_changed || voice_toggled {
            state.restart_voice_engine(&app);
        }

        let pkt = build_voice_state_packet(&transport.user_id, &updated_cfg);
        state.broadcast_packet(&pkt).await;
    }

    Ok(updated_cfg)
}

/// Sets the local volume and mute of a peer
///
/// # Arguments
/// * `peer_user_id` - peer
/// * `volume` - volume
/// * `muted` - muted
/// * `state` - call manager of the app
///
/// # Returns
/// Ok
///
/// # Errors
/// never
#[tauri::command]
pub async fn set_peer_voice_settings(
    peer_user_id: String,
    volume: f32,
    muted: bool,
    state: State<'_, CallManager>,
) -> Result<(), String> {
    let mut settings = state.inner.peer_voice_settings.lock().unwrap();
    settings.insert(
        peer_user_id,
        PeerLocalVoiceSetting {
            volume: volume.clamp(0.0, 2.0),
            muted,
        },
    );
    Ok(())
}