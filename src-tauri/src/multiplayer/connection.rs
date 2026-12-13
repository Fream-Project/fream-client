//! Shared P2P connection layer, `multiplayer/connection.rs`
//! Provides STUN public endpoint discovery, low-latency UDP socket creation,
//! WebSocket signaling, `REGISTER`, `OFFER`, `ANSWER`, `RELAY_PACKET`,
//! UDP hole-punching keepalives, and protocol packet demultiplexing for both
//! `MultiplayerManager`, with TAP `fream0` and `RemotePlayManager`, ephemeral P2P without TAP

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch, RwLock};
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message};

use crate::multiplayer::call::CallManager;
use crate::multiplayer::net_config::P2pNetConfig;

pub const MAGIC_PING: &[u8] = b"FREAM_PING:";
pub const MAGIC_PONG: &[u8] = b"FREAM_PONG:";
pub const MAGIC_L2_FRAME: &[u8] = b"FREAM_L2:";
pub const MAGIC_DIAG_PING: &[u8] = b"FREAM_DPING:";
pub const MAGIC_DIAG_PONG: &[u8] = b"FREAM_DPONG:";

pub const RELAY_FALLBACK_GRACE_MS: u64 = 1_500;
pub const UDP_TIMEOUT_MS: u64 = 8_500;
/// A relayed peer whose relay packets, PING/PONG every 750 ms stop for this long is no longer reachable
pub const RELAY_TIMEOUT_MS: u64 = 8_500;
/// A peer whose signaling dropped while UDP still flows keeps its direct link, it reconnects to the server
const UDP_FRESH_MS: u64 = 3_000;
/// WebSocket keepalive: ping interval and the silence after which the connection counts as dead
const WS_KEEPALIVE: Duration = Duration::from_secs(15);
const WS_DEAD_AFTER: Duration = Duration::from_secs(45);
const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const WS_BACKOFF_MAX: Duration = Duration::from_secs(10);

const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Message of the signaling WebSocket
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignalingMessage {
    #[serde(rename = "type")]
    pub msg_type: String,
    /// Empty for server messages without a sender, MEMBERS_CHANGED, NETWORK_RECONFIGURED
    #[serde(default, deserialize_with = "null_as_empty")]
    pub sender_id: String,
    pub target_id: Option<String>,
    pub network_id: Option<String>,
    pub payload: Option<String>,
}

/// Helper Method: Serde, null as empty text
///
/// # Arguments
/// * `d` - deserializer
///
/// # Returns
/// Text, empty for null
///
/// # Errors
/// Error of the deserializer
fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// Peer of a session with its addresses and state
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerInfo {
    pub user_id: String,
    pub virtual_ip: String,
    pub virtual_mac: String,
    pub mac_bytes: [u8; 6],
    pub candidates: Vec<SocketAddr>,
    pub endpoint: Option<SocketAddr>,
    pub connected: bool,
    pub relayed: bool,
    /// The peer has a signaling session for this lobby, server presence or sent us something
    pub online: bool,
    pub in_voice: bool,
    pub is_muted: bool,
    pub is_deafened: bool,
    pub is_speaking: bool,
    pub is_streaming: bool,
    #[serde(skip)]
    pub last_voice_packet_ms: u64,
    #[serde(skip)]
    pub last_udp_packet_ms: u64,
    #[serde(skip)]
    pub last_relay_packet_ms: u64,
    /// Random id of the peer's current session, from its OFFER / PEER_ONLINE, a new id means the peer
    /// reconnected: its old endpoint and candidates are stale
    #[serde(skip)]
    pub session_tag: Option<String>,
}

impl PeerInfo {
    pub fn new(user_id: String, virtual_ip: String, virtual_mac: String, mac_bytes: [u8; 6], online: bool) -> Self {
        Self {
            user_id,
            virtual_ip,
            virtual_mac,
            mac_bytes,
            candidates: Vec::new(),
            endpoint: None,
            connected: false,
            relayed: false,
            online,
            in_voice: false,
            is_muted: false,
            is_deafened: false,
            is_speaking: false,
            is_streaming: false,
            last_voice_packet_ms: 0,
            last_udp_packet_ms: 0,
            last_relay_packet_ms: 0,
            session_tag: None,
        }
    }

    /// Forgets everything about the link to the peer, left, or reconnected with a new session
    pub fn reset_link(&mut self) {
        self.candidates.clear();
        self.endpoint = None;
        self.connected = false;
        self.relayed = false;
        self.last_udp_packet_ms = 0;
        self.last_relay_packet_ms = 0;
        self.in_voice = false;
        self.is_speaking = false;
        self.is_streaming = false;
    }
}

/// Helper Method: OFFER / ANSWER payload: `<session tag>|<ip:port>,<ip:port>,`.
///
/// # Arguments
/// * `session_tag` - &str
/// * `candidates` - &str
///
/// # Returns
/// String
fn offer_payload(session_tag: &str, candidates: &str) -> String {
    format!("{}|{}", session_tag, candidates)
}

/// Helper Method: Splits an OFFER / ANSWER payload into session tag, if any and candidate list
///
/// # Arguments
/// * `payload` - &str
///
/// # Returns
/// (Option<&str>, &str)
fn split_offer_payload(payload: &str) -> (Option<&str>, &str) {
    match payload.split_once('|') {
        Some((tag, cands)) if !tag.is_empty() => (Some(tag), cands),
        Some((_, cands)) => (None, cands),
        None => (None, payload),
    }
}

/// Ping result for the UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PingResultEvent {
    pub target_user_id: String,
    pub running: bool,
    pub samples_sent: usize,
    pub samples_received: usize,
    pub last_ms: Option<f32>,
    pub avg_ms: Option<f32>,
    pub min_ms: Option<f32>,
    pub max_ms: Option<f32>,
}

/// Unix time
///
/// # Returns
/// Milliseconds since 1970
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Unix time
///
/// # Returns
/// Microseconds since 1970
pub fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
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

/// Decodes standard Base64
///
/// # Arguments
/// * `input` - Base64 text
///
/// # Returns
/// Bytes, None if invalid
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.trim().as_bytes();
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let mut buf = 0u32;
    let mut bits = 0u8;

    for &b in bytes {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

/// Relay message carrying a packet through the server
///
/// # Arguments
/// * `sender_id` - own user
/// * `target_id` - peer
/// * `network_id` - session
/// * `raw_packet` - packet
///
/// # Returns
/// SignalingMessage
pub fn build_relay_message(
    sender_id: &str,
    target_id: &str,
    network_id: &str,
    raw_packet: &[u8],
) -> SignalingMessage {
    SignalingMessage {
        msg_type: "RELAY_PACKET".to_string(),
        sender_id: sender_id.to_string(),
        target_id: Some(target_id.to_string()),
        network_id: Some(network_id.to_string()),
        payload: Some(base64_encode(raw_packet)),
    }
}

/// Discovers all non-loopback, non-TAP local IPv4 addresses so LAN devices connect in < 3ms, addresses in the
/// lobby subnet or in a subnet the admin excluded from P2P, `p2p_config` are never offered
///
/// # Arguments
/// * `p2p_config` - &P2pNetConfig
///
/// # Returns
/// Vec<String>
pub fn detect_all_local_ipv4s(p2p_config: &P2pNetConfig) -> Vec<String> {
    let usable = |ip: &str| {
        ip.parse::<Ipv4Addr>().is_ok_and(|addr| !addr.is_loopback() && p2p_config.allows(addr))
    };
    let mut ips = Vec::new();
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                if usable(&ip) {
                    ips.push(ip);
                }
            }
        }
    }

    if let Ok(out) = crate::system::host_env::command("ip").args(["-4", "-o", "addr", "show"]).output() {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if line.contains(" lo ") || line.contains(" fream0 ") || line.contains(" docker") {
                continue;
            }
            for part in line.split_whitespace() {
                if let Some((ip_str, _prefix)) = part.split_once('/') {
                    if usable(ip_str) && !ips.contains(&ip_str.to_string())
                    {
                        ips.push(ip_str.to_string());
                    }
                }
            }
        }
    }

    if ips.is_empty() {
        ips.push("127.0.0.1".to_string());
    }
    ips
}

/// Asks the given STUN servers, `host:port`, in order for our public address as seen from outside
///
/// # Arguments
/// * `udp_socket` - &UdpSocket
/// * `stun_servers` - &[String]
///
/// # Returns
/// Option<SocketAddr>
pub async fn discover_stun_endpoint(udp_socket: &UdpSocket, stun_servers: &[String]) -> Option<SocketAddr> {
    let request: [u8; 20] = [
        0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xa4, 0x42, 0x66, 0x72, 0x65, 0x61, 0x6d, 0x5f, 0x73,
        0x74, 0x75, 0x6e, 0x30, 0x31,
    ];

    let mut buf = [0u8; 512];

    for server in stun_servers {
        let target_addr = match tokio::net::lookup_host(server.as_str()).await {
            Ok(mut addrs) => addrs.find(|a| a.is_ipv4()),
            Err(e) => {
                eprintln!("[P2P] STUN server {} not resolvable: {}", server, e);
                None
            }
        };

        let Some(target) = target_addr else { continue };

        if udp_socket.send_to(&request, target).await.is_err() {
            continue;
        }

        if let Ok(Ok((len, _))) =
            tokio::time::timeout(Duration::from_millis(800), udp_socket.recv_from(&mut buf)).await
        {
            if let Some(public_addr) = parse_stun_response(&buf[..len]) {
                return Some(public_addr);
            }
        }
    }
    None
}

/// Helper Method: Mapped address of a STUN answer
///
/// # Arguments
/// * `data` - answer
///
/// # Returns
/// Address, None if invalid
fn parse_stun_response(data: &[u8]) -> Option<SocketAddr> {
    if data.len() < 20 || data[0] != 0x01 || data[1] != 0x01 {
        return None;
    }

    let mut pos = 20;
    while pos + 4 <= data.len() {
        let attr_type = u16::from_be_bytes([data[pos], data[pos + 1]]);
        let attr_len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;

        if pos + attr_len > data.len() {
            break;
        }

        let val = &data[pos..pos + attr_len];

        if (attr_type == 0x0020 || attr_type == 0x8020) && attr_len >= 8 && val[1] == 0x01 {
            let port = u16::from_be_bytes([val[2], val[3]]) ^ 0x2112;
            let ip = Ipv4Addr::new(
                val[4] ^ 0x21,
                val[5] ^ 0x12,
                val[6] ^ 0xa4,
                val[7] ^ 0x42,
            );
            return Some(SocketAddr::V4(SocketAddrV4::new(ip, port)));
        }

        if attr_type == 0x0001 && attr_len >= 8 && val[1] == 0x01 {
            let port = u16::from_be_bytes([val[2], val[3]]);
            let ip = Ipv4Addr::new(val[4], val[5], val[6], val[7]);
            return Some(SocketAddr::V4(SocketAddrV4::new(ip, port)));
        }

        let padding = (4 - (attr_len % 4)) % 4;
        pos += attr_len + padding;
    }
    None
}

/// Addresses of a candidate payload
///
/// # Arguments
/// * `payload` - comma separated addresses
///
/// # Returns
/// List of addresses
pub fn parse_candidate_list(payload: &str) -> Vec<SocketAddr> {
    payload
        .split(',')
        .filter_map(|s| s.trim().parse::<SocketAddr>().ok())
        .collect()
}

/// UDP socket with its public address from STUN
///
/// # Arguments
/// * `p2p_config` - network config
///
/// # Returns
/// Socket, local port and candidate payload
///
/// # Errors
/// Err when binding fails
pub async fn create_p2p_udp_socket(p2p_config: &P2pNetConfig) -> Result<(Arc<UdpSocket>, u16, String), String> {
    let raw_udp = UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|e| format!("Failed to bind UDP socket: {}", e))?;

    unsafe {
        let fd = raw_udp.as_raw_fd();
        let buf_size: libc::c_int = 4 * 1024 * 1024;
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVBUF,
            (&buf_size as *const libc::c_int) as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            (&buf_size as *const libc::c_int) as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        let tos: libc::c_int = 0xb8;
        let _ = libc::setsockopt(
            fd,
            libc::IPPROTO_IP,
            libc::IP_TOS,
            (&tos as *const libc::c_int) as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        let prio: libc::c_int = 6;
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PRIORITY,
            (&prio as *const libc::c_int) as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }

    let udp_socket = Arc::new(raw_udp);
    let local_udp_port = udp_socket
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();

    let mut cands: Vec<String> = detect_all_local_ipv4s(p2p_config)
        .into_iter()
        .map(|ip| format!("{}:{}", ip, local_udp_port))
        .collect();

    if p2p_config.stun_servers.is_empty() {
        println!("[P2P] no STUN servers configured, offering LAN candidates only");
    } else if let Some(pub_addr) = discover_stun_endpoint(&udp_socket, &p2p_config.stun_servers).await {
        let pub_str = pub_addr.to_string();
        if !cands.contains(&pub_str) {
            cands.push(pub_str);
        }
    }

    let candidate_payload = cands.join(",");
    Ok((udp_socket, local_udp_port, candidate_payload))
}

/// Handles a packet of a peer, punch, ping, LAN frame or call
///
/// # Arguments
/// * `data` - packet
/// * `udp_src` - sender address, None over relay
/// * `our_user_id` - own user
/// * `network_id` - session
/// * `udp_socket` - own socket
/// * `ws_outbound_tx` - signaling sender
/// * `peers` - peers of the session
/// * `tap_writer` - virtual LAN writer, None outside a lobby
/// * `ping_samples` - ping times per peer
/// * `call_manager` - call manager
/// * `app` - app handle
pub async fn handle_incoming_protocol_packet(
    data: &[u8],
    udp_src: Option<SocketAddr>,
    our_user_id: &str,
    network_id: &str,
    udp_socket: &Arc<UdpSocket>,
    ws_outbound_tx: &mpsc::UnboundedSender<SignalingMessage>,
    peers: &Arc<RwLock<HashMap<String, PeerInfo>>>,
    tap_writer: Option<&Arc<Mutex<File>>>,
    ping_samples: &Arc<Mutex<HashMap<String, Vec<f32>>>>,
    call_manager: &CallManager,
    app: &AppHandle,
) {
    if CallManager::is_call_packet(data) {
        call_manager
            .handle_incoming_packet(data, udp_src.is_some(), app)
            .await;
        return;
    }

    let now_ms = now_millis();

    if data.starts_with(MAGIC_PING) {
        let sender_id = String::from_utf8_lossy(&data[MAGIC_PING.len()..]).to_string();
        let mut changed = false;
        {
            let mut guard = peers.write().await;
            // Only peers of this lobby / Remote Play session get an answer, anything else, another session of the
            // same account, stale packets must not make it look connected
            let Some(peer) = guard.get_mut(&sender_id) else {
                return;
            };
            {
                if !peer.online {
                    peer.online = true;
                    changed = true;
                }
                if let Some(src_addr) = udp_src {
                    peer.endpoint = Some(src_addr);
                    peer.last_udp_packet_ms = now_ms;
                    if !peer.connected || peer.relayed {
                        peer.connected = true;
                        peer.relayed = false;
                        changed = true;
                        rp_log!(
                            "[RP-DIAG] {}: received FREAM_PING from {} via DIRECT UDP ({}) -> P2P direct connection established!",
                            our_user_id, sender_id, src_addr
                        );
                    }
                } else {
                    peer.last_relay_packet_ms = now_ms;
                    if !peer.connected && !peer.relayed {
                        peer.relayed = true;
                        changed = true;
                        rp_log!(
                            "[RP-DIAG] {}: received FREAM_PING from {} via RELAY_PACKET -> falling back to Relay mode",
                            our_user_id, sender_id
                        );
                    }
                }
            }
        }

        let mut pong = Vec::from(MAGIC_PONG);
        pong.extend_from_slice(our_user_id.as_bytes());

        if let Some(src_addr) = udp_src {
            let _ = udp_socket.send_to(&pong, src_addr).await;
        } else {
            let _ = ws_outbound_tx.send(build_relay_message(
                our_user_id,
                &sender_id,
                network_id,
                &pong,
            ));
        }

        if changed {
            let _ = app.emit("fream://multiplayer-peer-updated", &sender_id);
        }
    } else if data.starts_with(MAGIC_PONG) {
        let sender_id = String::from_utf8_lossy(&data[MAGIC_PONG.len()..]).to_string();
        let mut changed = false;
        {
            let mut guard = peers.write().await;
            if let Some(peer) = guard.get_mut(&sender_id) {
                if !peer.online {
                    peer.online = true;
                    changed = true;
                }
                if let Some(src_addr) = udp_src {
                    peer.endpoint = Some(src_addr);
                    peer.last_udp_packet_ms = now_ms;
                    if !peer.connected || peer.relayed {
                        peer.connected = true;
                        peer.relayed = false;
                        changed = true;
                        rp_log!(
                            "[RP-DIAG] {}: received FREAM_PONG from {} via DIRECT UDP ({}) -> P2P direct connection established!",
                            our_user_id, sender_id, src_addr
                        );
                    }
                } else {
                    peer.last_relay_packet_ms = now_ms;
                    if !peer.connected && !peer.relayed {
                        peer.relayed = true;
                        changed = true;
                        rp_log!(
                            "[RP-DIAG] {}: received FREAM_PONG from {} via RELAY_PACKET -> falling back to Relay mode",
                            our_user_id, sender_id
                        );
                    }
                }
            }
        }
        if changed {
            let _ = app.emit("fream://multiplayer-peer-updated", &sender_id);
        }
    } else if data.starts_with(MAGIC_DIAG_PING) {
        let text = String::from_utf8_lossy(&data[MAGIC_DIAG_PING.len()..]);
        if let Some((sender_id, ts_str)) = text.split_once(':') {
            if !peers.read().await.contains_key(sender_id) {
                return;
            }
            let reply_payload = format!("{}:{}", our_user_id, ts_str);
            let mut dpong = Vec::with_capacity(MAGIC_DIAG_PONG.len() + reply_payload.len());
            dpong.extend_from_slice(MAGIC_DIAG_PONG);
            dpong.extend_from_slice(reply_payload.as_bytes());

            if let Some(src_addr) = udp_src {
                let _ = udp_socket.send_to(&dpong, src_addr).await;
            } else {
                let _ = ws_outbound_tx.send(build_relay_message(
                    our_user_id,
                    sender_id,
                    network_id,
                    &dpong,
                ));
            }
        }
    } else if data.starts_with(MAGIC_DIAG_PONG) {
        let text = String::from_utf8_lossy(&data[MAGIC_DIAG_PONG.len()..]);
        if let Some((responder_id, ts_str)) = text.split_once(':') {
            if let Ok(sent_micros) = ts_str.trim().parse::<u64>() {
                let rtt_ms = (now_micros().saturating_sub(sent_micros) as f32) / 1000.0;
                if let Ok(mut guard) = ping_samples.lock() {
                    guard.entry(responder_id.to_string()).or_default().push(rtt_ms);
                }
            }
        }
    } else if data.starts_with(MAGIC_L2_FRAME) {
        if let Some(writer_arc) = tap_writer {
            let frame = &data[MAGIC_L2_FRAME.len()..];
            if let Ok(mut writer) = writer_arc.lock() {
                let _ = writer.write_all(frame);
            }
        }
    }
}

/// Resolves when the session is stopped: `true` was sent, or the sender is gone (the session was dropped without
/// a stop). Before, loops only reacted to `true`: a dropped sender made `changed()` fail at once, forever, and the
/// session's tasks kept running, busy next to the new one - its PINGs moved the peer's endpoint for us to the old
/// socket, whose TAP was gone, measured 2026-11-14: lobby connected, voice/screen fine, no LAN traffic
///
/// # Arguments
/// * `rx` - &mut watch::Receiver<bool>
pub async fn wait_for_stop(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|stop| *stop).await;
}

/// Starts signaling, UDP receive, punching and keepalive
///
/// # Arguments
/// * `app` - app handle
/// * `server_url` - server
/// * `jwt` - JWT of the user
/// * `user_id` - own user
/// * `network_id` - session
/// * `candidate_payload` - own addresses
/// * `p2p_config` - network config
/// * `udp_socket` - own socket
/// * `peers_map` - peers of the session
/// * `tap_writer` - virtual LAN writer, None outside a lobby
/// * `ping_samples` - ping times per peer
/// * `call_manager` - call manager
/// * `ws_outbound_tx` - signaling sender
/// * `ws_outbound_rx` - signaling queue
/// * `stop_rx` - stop signal
/// * `signaling_connected` - set while signaling is connected
pub fn spawn_p2p_connection_tasks(
    app: AppHandle,
    server_url: String,
    jwt: String,
    user_id: String,
    network_id: String,
    candidate_payload: String,
    p2p_config: P2pNetConfig,
    udp_socket: Arc<UdpSocket>,
    peers_map: Arc<RwLock<HashMap<String, PeerInfo>>>,
    tap_writer: Option<Arc<Mutex<File>>>,
    ping_samples: Arc<Mutex<HashMap<String, Vec<f32>>>>,
    call_manager: CallManager,
    ws_outbound_tx: mpsc::UnboundedSender<SignalingMessage>,
    ws_outbound_rx: mpsc::UnboundedReceiver<SignalingMessage>,
    stop_rx: watch::Receiver<bool>,
    signaling_connected: Arc<AtomicBool>,
) {
    let session_start_ms = now_millis();

    // 1. Signaling WebSocket, reconnects on its own
    let ws_url = format!(
        "{}/api/ws/signaling",
        server_url
            .trim_end_matches('/')
            .replace("https://", "wss://")
            .replace("http://", "ws://")
    );
    let ctx = SignalingCtx {
        app: app.clone(),
        ws_url,
        jwt,
        user_id: user_id.clone(),
        network_id: network_id.clone(),
        session_tag: uuid::Uuid::new_v4().simple().to_string(),
        candidate_payload,
        p2p_config,
        udp: udp_socket.clone(),
        peers: peers_map.clone(),
        tap_writer: tap_writer.clone(),
        ping_samples: ping_samples.clone(),
        call_mgr: call_manager.clone(),
        ws_tx: ws_outbound_tx.clone(),
        connected: signaling_connected,
        last_member_reload_ms: std::sync::atomic::AtomicU64::new(0),
    };
    tokio::spawn(run_signaling(ctx, ws_outbound_rx, stop_rx.clone()));

    // 2. UDP hole-punching, Relay fallback keepalive & Call state sync task
    let ping_udp = udp_socket.clone();
    let ping_ws_tx = ws_outbound_tx.clone();
    let ping_peers = peers_map.clone();
    let ping_user_id = user_id.clone();
    let ping_net_id = network_id.clone();
    let ping_call_mgr = call_manager.clone();
    let ping_app = app.clone();
    let mut ping_stop_rx = stop_rx.clone();

    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(750));
        let mut packet = Vec::from(MAGIC_PING);
        packet.extend_from_slice(ping_user_id.as_bytes());

        loop {
            tokio::select! {
                _ = wait_for_stop(&mut ping_stop_rx) => break,
                _ = interval.tick() => {
                    let now_ms = now_millis();
                    let allow_relay_fallback =
                        now_ms.saturating_sub(session_start_ms) >= RELAY_FALLBACK_GRACE_MS;

                    let (_, stream_cfg) = ping_call_mgr.get_configs();
                    let (vstate_pkt, sstate_pkt) = ping_call_mgr.build_state_packets(&ping_user_id);

                    let mut changed_peers: Vec<String> = Vec::new();
                    {
                        let mut peers_guard = ping_peers.write().await;
                        for peer in peers_guard.values_mut() {
                            if peer.connected
                                && peer.last_udp_packet_ms > 0
                                && now_ms.saturating_sub(peer.last_udp_packet_ms) > UDP_TIMEOUT_MS
                            {
                                // Try the relay, it gets RELAY_TIMEOUT_MS to answer before the peer counts as gone
                                peer.connected = false;
                                peer.relayed = true;
                                peer.last_relay_packet_ms = now_ms;
                                changed_peers.push(peer.user_id.clone());
                                rp_log!(
                                    "[RP-DIAG] {}: peer {} timed out ({}ms since last UDP packet) -> downgrading to Relay",
                                    ping_user_id, peer.user_id, now_ms.saturating_sub(peer.last_udp_packet_ms)
                                );
                            } else if peer.relayed
                                && !peer.connected
                                && now_ms.saturating_sub(peer.last_relay_packet_ms) > RELAY_TIMEOUT_MS
                            {
                                peer.relayed = false;
                                changed_peers.push(peer.user_id.clone());
                                rp_log!(
                                    "[RP-DIAG] {}: peer {} silent on the relay for {}ms -> no longer connected",
                                    ping_user_id, peer.user_id, now_ms.saturating_sub(peer.last_relay_packet_ms)
                                );
                            }

                            if peer.connected {
                                if let Some(endpoint) = peer.endpoint {
                                    let _ = ping_udp.send_to(&packet, endpoint).await;
                                    let _ = ping_udp.send_to(&vstate_pkt, endpoint).await;
                                    if stream_cfg.active {
                                        let _ = ping_udp.send_to(&sstate_pkt, endpoint).await;
                                    }
                                }
                            } else {
                                for &cand in &peer.candidates {
                                    let _ = ping_udp.send_to(&packet, cand).await;
                                }

                                if allow_relay_fallback {
                                    let _ = ping_ws_tx.send(build_relay_message(
                                        &ping_user_id,
                                        &peer.user_id,
                                        &ping_net_id,
                                        &packet,
                                    ));
                                    let _ = ping_ws_tx.send(build_relay_message(
                                        &ping_user_id,
                                        &peer.user_id,
                                        &ping_net_id,
                                        &vstate_pkt,
                                    ));
                                    if stream_cfg.active {
                                        let _ = ping_ws_tx.send(build_relay_message(
                                            &ping_user_id,
                                            &peer.user_id,
                                            &ping_net_id,
                                            &sstate_pkt,
                                        ));
                                    }
                                }
                            }
                        }
                    }

                    for peer_id in changed_peers {
                        let _ = ping_app.emit("fream://multiplayer-peer-updated", &peer_id);
                    }
                }
            }
        }
    });

    // 3. UDP Receiver task
    let inbound_udp = udp_socket;
    let inbound_ws_tx = ws_outbound_tx;
    let inbound_peers = peers_map;
    let inbound_user_id = user_id;
    let inbound_net_id = network_id;
    let inbound_app = app;
    let inbound_tap_writer = tap_writer;
    let inbound_ping_samples = ping_samples;
    let inbound_call_mgr = call_manager;
    let mut inbound_stop_rx = stop_rx;

    tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        loop {
            tokio::select! {
                _ = wait_for_stop(&mut inbound_stop_rx) => break,
                Ok((len, src_addr)) = inbound_udp.recv_from(&mut buf) => {
                    let data = &buf[..len];
                    handle_incoming_protocol_packet(
                        data,
                        Some(src_addr),
                        &inbound_user_id,
                        &inbound_net_id,
                        &inbound_udp,
                        &inbound_ws_tx,
                        &inbound_peers,
                        inbound_tap_writer.as_ref(),
                        &inbound_ping_samples,
                        &inbound_call_mgr,
                        &inbound_app,
                    )
                    .await;
                }
            }
        }
    });
}

/// Everything the signaling task needs, lives as long as the lobby / Remote Play session
struct SignalingCtx {
    app: AppHandle,
    ws_url: String,
    jwt: String,
    user_id: String,
    network_id: String,
    /// Random id of this session, sent with REGISTER and every OFFER / ANSWER
    session_tag: String,
    candidate_payload: String,
    p2p_config: P2pNetConfig,
    udp: Arc<UdpSocket>,
    peers: Arc<RwLock<HashMap<String, PeerInfo>>>,
    /// `Some` for a lobby, virtual LAN, `None` for a Remote Play tunnel
    tap_writer: Option<Arc<Mutex<File>>>,
    ping_samples: Arc<Mutex<HashMap<String, Vec<f32>>>>,
    call_mgr: CallManager,
    ws_tx: mpsc::UnboundedSender<SignalingMessage>,
    connected: Arc<AtomicBool>,
    /// Throttles member list reloads triggered by messages from unknown senders
    last_member_reload_ms: std::sync::atomic::AtomicU64,
}

/// Minimum gap between two member list reloads of one session
const MEMBER_RELOAD_GAP_MS: u64 = 3_000;

impl SignalingCtx {
    /// Helper Method: Session is a lobby with virtual LAN
    ///
    /// # Returns
    /// true for lobbies
    fn is_lobby(&self) -> bool {
        self.tap_writer.is_some()
    }

    /// Helper Method: Signaling message of this session
    ///
    /// # Arguments
    /// * `msg_type` - type
    /// * `target` - peer, None for all
    /// * `payload` - content
    ///
    /// # Returns
    /// SignalingMessage
    fn message(&self, msg_type: &str, target: Option<String>, payload: Option<String>) -> SignalingMessage {
        SignalingMessage {
            msg_type: msg_type.to_string(),
            sender_id: self.user_id.clone(),
            target_id: target,
            network_id: Some(self.network_id.clone()),
            payload,
        }
    }

    /// Helper Method: Offer with the own addresses
    ///
    /// # Arguments
    /// * `msg_type` - OFFER or ANSWER
    /// * `peer_id` - peer
    ///
    /// # Returns
    /// SignalingMessage
    fn offer_to(&self, msg_type: &str, peer_id: &str) -> SignalingMessage {
        self.message(
            msg_type,
            Some(peer_id.to_string()),
            Some(offer_payload(&self.session_tag, &self.candidate_payload)),
        )
    }

    /// Helper Method: Tells the UI that a peer changed
    ///
    /// # Arguments
    /// * `peer_id` - peer
    fn emit_peer_updated(&self, peer_id: &str) {
        let _ = self.app.emit("fream://multiplayer-peer-updated", peer_id);
    }

    /// Helper Method: Lobby only: reload the member list after a message from an unknown sender, throttled: such a sender
    /// offers every second
    fn reload_members_for_unknown(&self) {
        let now = now_millis();
        let last = self.last_member_reload_ms.load(Ordering::Relaxed);
        if now.saturating_sub(last) < MEMBER_RELOAD_GAP_MS {
            return;
        }
        self.last_member_reload_ms.store(now, Ordering::Relaxed);
        self.reload_members();
    }

    /// Helper Method: Lobby only: reload the member list from the backend, new / removed members
    fn reload_members(&self) {
        if self.is_lobby() {
            let app = self.app.clone();
            tokio::spawn(async move { crate::multiplayer::virtual_lan::reload_lobby_members(app).await });
        }
    }
}

/// Why the signaling connection ended
enum SignalingEnd {
    /// The session was stopped, BYE sent
    Stopped,
    /// The connection failed or dropped, reconnect
    Lost(String),
}

/// Helper Method: Keeps the signaling WebSocket up for the whole session: reconnects with backoff, 1 s .. 10 s and registers
/// again after every drop, outbound messages queued while offline, mostly relay packets are dropped, not
/// replayed later
///
/// # Arguments
/// * `ctx` - SignalingCtx
/// * `out_rx` - mpsc::UnboundedReceiver<SignalingMessage>
/// * `stop_rx` - watch::Receiver<bool>
async fn run_signaling(
    ctx: SignalingCtx,
    mut out_rx: mpsc::UnboundedReceiver<SignalingMessage>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        if *stop_rx.borrow() {
            break;
        }
        let started = tokio::time::Instant::now();
        let end = signaling_connection(&ctx, &mut out_rx, &mut stop_rx).await;
        ctx.connected.store(false, Ordering::Relaxed);
        match end {
            SignalingEnd::Stopped => break,
            SignalingEnd::Lost(reason) => {
                rp_log!(
                    "[RP-DIAG] {}: signaling WebSocket lost ({}) -> reconnecting in {:?}",
                    ctx.user_id, reason, backoff
                );
            }
        }
        if started.elapsed() > Duration::from_secs(30) {
            backoff = Duration::from_secs(1);
        }

        let wait = tokio::time::sleep(backoff);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                _ = &mut wait => break,
                r = stop_rx.changed() => {
                    if r.is_err() || *stop_rx.borrow() { return; }
                }
                m = out_rx.recv() => {
                    if m.is_none() { return; }
                }
            }
        }
        backoff = (backoff * 2).min(WS_BACKOFF_MAX);
    }
}

/// Helper Method: One WebSocket connection: REGISTER, then serve until it drops or the session stops
///
/// # Arguments
/// * `ctx` - &SignalingCtx
/// * `out_rx` - &mut mpsc::UnboundedReceiver<SignalingMessage>
/// * `stop_rx` - &mut watch::Receiver<bool>
///
/// # Returns
/// SignalingEnd
async fn signaling_connection(
    ctx: &SignalingCtx,
    out_rx: &mut mpsc::UnboundedReceiver<SignalingMessage>,
    stop_rx: &mut watch::Receiver<bool>,
) -> SignalingEnd {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let Ok(mut request) = ctx.ws_url.as_str().into_client_request() else {
        return SignalingEnd::Lost(format!("invalid URL {}", ctx.ws_url));
    };
    if let Ok(header_val) = format!("Bearer {}", ctx.jwt.trim_matches('"')).parse() {
        request.headers_mut().insert("Authorization", header_val);
    }

    let ws_stream = match tokio::time::timeout(WS_CONNECT_TIMEOUT, connect_async(request)).await {
        Ok(Ok((stream, _))) => stream,
        Ok(Err(e)) => return SignalingEnd::Lost(format!("connect to {} failed: {}", ctx.ws_url, e)),
        Err(_) => return SignalingEnd::Lost(format!("connect to {} timed out", ctx.ws_url)),
    };
    let (mut write, mut read) = ws_stream.split();

    macro_rules! send_or_lose {
        ($msg:expr) => {
            match serde_json::to_string(&$msg) {
                Ok(json) => {
                    if let Err(e) = write.send(Message::Text(json.into())).await {
                        return SignalingEnd::Lost(format!("send failed: {}", e));
                    }
                }
                Err(_) => {}
            }
        };
    }

    send_or_lose!(ctx.message("REGISTER", None, Some(ctx.session_tag.clone())));
    ctx.connected.store(true, Ordering::Relaxed);
    rp_log!(
        "[RP-DIAG] {}: signaling WebSocket connected to {} & REGISTER sent (network={}, session={})",
        ctx.user_id, ctx.ws_url, ctx.network_id, ctx.session_tag
    );

    let mut offer_interval = tokio::time::interval(Duration::from_millis(1000));
    let mut keepalive = tokio::time::interval(WS_KEEPALIVE);
    keepalive.tick().await;
    let mut last_rx = tokio::time::Instant::now();

    loop {
        tokio::select! {
            r = stop_rx.changed() => {
                if r.is_err() || *stop_rx.borrow() {
                    // Tell the server we leave on purpose: peers drop us at once instead of timing out
                    if let Ok(json) = serde_json::to_string(&ctx.message("BYE", None, None)) {
                        let _ = write.send(Message::Text(json.into())).await;
                    }
                    let _ = write.send(Message::Close(None)).await;
                    return SignalingEnd::Stopped;
                }
            }
            _ = offer_interval.tick() => {
                // Keep offering to every peer without a direct link, P2P may still succeed later
                let targets: Vec<String> = ctx
                    .peers
                    .read()
                    .await
                    .iter()
                    .filter(|(_, p)| !p.connected)
                    .map(|(id, _)| id.clone())
                    .collect();
                for peer_id in targets {
                    send_or_lose!(ctx.offer_to("OFFER", &peer_id));
                }
            }
            _ = keepalive.tick() => {
                if last_rx.elapsed() > WS_DEAD_AFTER {
                    return SignalingEnd::Lost(format!("nothing received for {:?}", last_rx.elapsed()));
                }
                if let Err(e) = write.send(Message::Ping(Default::default())).await {
                    return SignalingEnd::Lost(format!("keepalive failed: {}", e));
                }
            }
            out = out_rx.recv() => match out {
                Some(msg) => send_or_lose!(msg),
                None => return SignalingEnd::Stopped,
            },
            incoming = read.next() => match incoming {
                None => return SignalingEnd::Lost("closed by server".to_string()),
                Some(Err(e)) => return SignalingEnd::Lost(format!("read failed: {}", e)),
                Some(Ok(msg)) => {
                    last_rx = tokio::time::Instant::now();
                    match msg {
                        Message::Text(text) => handle_signaling_text(ctx, &text).await,
                        Message::Close(frame) => {
                            return SignalingEnd::Lost(format!("closed by server ({:?})", frame));
                        }
                        _ => {}
                    }
                }
            },
        }
    }
}

/// Helper Method: Handles a signaling message
///
/// # Arguments
/// * `ctx` - session
/// * `text` - JSON text
async fn handle_signaling_text(ctx: &SignalingCtx, text: &str) {
    let Ok(sig) = serde_json::from_str::<SignalingMessage>(text) else {
        return;
    };
    // Only messages of our own lobby / Remote Play session, the server routes by it, double-check here
    if let Some(net) = sig.network_id.as_deref() {
        if !net.eq_ignore_ascii_case(&ctx.network_id) {
            rp_log!(
                "[RP-DIAG] {}: ignored {} for network {} (ours: {})",
                ctx.user_id, sig.msg_type, net, ctx.network_id
            );
            return;
        }
    }

    match sig.msg_type.as_str() {
        "OFFER" | "ANSWER" | "ICE_CANDIDATE" => handle_offer(ctx, &sig).await,
        "RELAY_PACKET" => {
            if !ctx.peers.read().await.contains_key(&sig.sender_id) {
                return;
            }
            if let Some(raw_bytes) = sig.payload.as_deref().and_then(base64_decode) {
                handle_incoming_protocol_packet(
                    &raw_bytes,
                    None,
                    &ctx.user_id,
                    &ctx.network_id,
                    &ctx.udp,
                    &ctx.ws_tx,
                    &ctx.peers,
                    ctx.tap_writer.as_ref(),
                    &ctx.ping_samples,
                    &ctx.call_mgr,
                    &ctx.app,
                )
                .await;
            }
        }
        "PEER_ONLINE" => handle_peer_online(ctx, &sig).await,
        "PEER_OFFLINE" => handle_peer_offline(ctx, &sig).await,
        "MEMBERS_CHANGED" => ctx.reload_members(),
        "NETWORK_RECONFIGURED" => {
            // The admin changed the lobby subnet: our virtual IP changed, the UI reconnects to rebuild the
            // virtual LAN
            let _ = ctx.app.emit(
                "fream://multiplayer-network-reconfigured",
                sig.network_id.clone().unwrap_or_default(),
            );
        }
        _ => {}
    }
}

/// Helper Method: Takes over the session tag of a peer, a different tag than before means the peer reconnected: the old link
/// state is dropped, returns whether the peer's state changed
///
/// # Arguments
/// * `peer` - &mut PeerInfo
/// * `tag` - Option<&str>
/// * `our_user_id` - &str
///
/// # Returns
/// bool
fn adopt_session_tag(peer: &mut PeerInfo, tag: Option<&str>, our_user_id: &str) -> bool {
    let Some(tag) = tag else {
        return false;
    };
    if peer.session_tag.as_deref() == Some(tag) {
        return false;
    }
    let reconnected = peer.session_tag.is_some();
    if reconnected {
        rp_log!(
            "[RP-DIAG] {}: peer {} reconnected (session {:?} -> {}) -> dropping old endpoint/candidates",
            our_user_id, peer.user_id, peer.session_tag, tag
        );
        peer.reset_link();
    }
    peer.session_tag = Some(tag.to_string());
    reconnected
}

/// Helper Method: Takes the addresses of a peer and answers
///
/// # Arguments
/// * `ctx` - session
/// * `sig` - offer
async fn handle_offer(ctx: &SignalingCtx, sig: &SignalingMessage) {
    let payload = sig.payload.as_deref().unwrap_or("");
    let (tag, cand_str) = split_offer_payload(payload);
    // The peer's addresses in the lobby subnet or an ignored subnet, e.g. its VPN to the server are never tried
    let parsed: Vec<SocketAddr> = parse_candidate_list(cand_str)
        .into_iter()
        .filter(|a| match a.ip() {
            std::net::IpAddr::V4(v4) => ctx.p2p_config.allows(v4),
            std::net::IpAddr::V6(_) => true,
        })
        .collect();

    let mut changed;
    {
        let mut guard = ctx.peers.write().await;
        let Some(peer) = guard.get_mut(&sig.sender_id) else {
            rp_log!(
                "[RP-DIAG] {}: ignored {} from {} - not a peer of this session",
                ctx.user_id, sig.msg_type, sig.sender_id
            );
            drop(guard);
            // Maybe a member we do not know yet
            ctx.reload_members_for_unknown();
            return;
        };
        rp_log!(
            "[RP-DIAG] {}: received {} from {} with {} candidate(s): [{}]",
            ctx.user_id, sig.msg_type, sig.sender_id, parsed.len(), cand_str
        );
        changed = adopt_session_tag(peer, tag, &ctx.user_id);
        if !peer.online {
            peer.online = true;
            changed = true;
        }
        // The current list replaces the old one: addresses the peer no longer has are not probed forever
        peer.candidates = parsed.clone();
        if !peer.connected {
            if peer.endpoint.is_some_and(|ep| !peer.candidates.contains(&ep)) {
                peer.endpoint = None;
            }
            if peer.endpoint.is_none() {
                peer.endpoint = peer.candidates.first().copied();
            }
        }
    }

    let mut probe = Vec::from(MAGIC_PING);
    probe.extend_from_slice(ctx.user_id.as_bytes());
    for addr in parsed {
        let _ = ctx.udp.send_to(&probe, addr).await;
    }

    if sig.msg_type == "OFFER" {
        let _ = ctx.ws_tx.send(ctx.offer_to("ANSWER", &sig.sender_id));
    }
    if changed {
        ctx.emit_peer_updated(&sig.sender_id);
    }
}

/// Helper Method: New or returning peer, sends an offer
///
/// # Arguments
/// * `ctx` - session
/// * `sig` - message
async fn handle_peer_online(ctx: &SignalingCtx, sig: &SignalingMessage) {
    let known = {
        let mut guard = ctx.peers.write().await;
        match guard.get_mut(&sig.sender_id) {
            Some(peer) => {
                adopt_session_tag(peer, sig.payload.as_deref(), &ctx.user_id);
                peer.online = true;
                true
            }
            None => false,
        }
    };
    rp_log!("[RP-DIAG] {}: peer {} is online (known: {})", ctx.user_id, sig.sender_id, known);
    if known {
        // Start at once instead of waiting for the next offer round
        let _ = ctx.ws_tx.send(ctx.offer_to("OFFER", &sig.sender_id));
        ctx.emit_peer_updated(&sig.sender_id);
    } else {
        ctx.reload_members_for_unknown();
    }
}

/// Helper Method: The peer's signaling session ended, after BYE, left on purpose the link is dropped at once, if the session
/// was only lost, network hiccup to the server a direct link that still carries UDP stays: the peer reconnects
///
/// # Arguments
/// * `ctx` - &SignalingCtx
/// * `sig` - &SignalingMessage
async fn handle_peer_offline(ctx: &SignalingCtx, sig: &SignalingMessage) {
    let left_on_purpose = sig.payload.as_deref() == Some("bye");
    let now_ms = now_millis();
    {
        let mut guard = ctx.peers.write().await;
        let Some(peer) = guard.get_mut(&sig.sender_id) else {
            return;
        };
        let udp_fresh = peer.connected && now_ms.saturating_sub(peer.last_udp_packet_ms) < UDP_FRESH_MS;
        if !left_on_purpose && udp_fresh {
            rp_log!(
                "[RP-DIAG] {}: peer {} lost its signaling, direct UDP still alive -> keeping link",
                ctx.user_id, sig.sender_id
            );
            return;
        }
        peer.reset_link();
        peer.online = false;
        peer.session_tag = None;
    }
    rp_log!(
        "[RP-DIAG] {}: peer {} went offline ({})",
        ctx.user_id, sig.sender_id, if left_on_purpose { "left" } else { "connection lost" }
    );
    ctx.emit_peer_updated(&sig.sender_id);
}

#[cfg(test)]
#[path = "../../tests/multiplayer/connection_test.rs"]
mod tests;
