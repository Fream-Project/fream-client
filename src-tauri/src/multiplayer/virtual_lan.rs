//! Multiplayer manager handling the Linux TAP interface, `fream0`
//! and Layer-2 Ethernet bridging on top of `multiplayer::connection`.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State, Manager};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch, RwLock};

use crate::multiplayer::call::{CallManager, CallTransport, StreamConfig, VoiceConfig};
use crate::multiplayer::connection::wait_for_stop;
use crate::multiplayer::net_config::{fetch_p2p_config, Ipv4Net};
pub use crate::multiplayer::connection::{
    build_relay_message, create_p2p_udp_socket, now_micros, now_millis, spawn_p2p_connection_tasks,
    PeerInfo, PingResultEvent, SignalingMessage, MAGIC_DIAG_PING, MAGIC_L2_FRAME,
};

pub const TAP_INTERFACE_NAME: &str = "fream0";

const TUNSETIFF: libc::c_ulong = 0x400454ca;
const IFF_TAP: libc::c_short = 0x0002;
const IFF_NO_PI: libc::c_short = 0x1000;

/// Kernel ifreq for TUNSETIFF
#[repr(C)]
struct IfReq {
    ifr_name: [libc::c_char; libc::IFNAMSIZ],
    ifr_flags: libc::c_short,
    _padding: [u8; 22],
}

/// Virtual LAN state for the UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiplayerStatus {
    pub tap_exists: bool,
    pub active_network_id: Option<String>,
    pub virtual_ip: Option<String>,
    pub virtual_mac: Option<String>,
    pub local_udp_port: Option<u16>,
    /// Own addresses offered for P2P, `ip:port`, LAN addresses and the public one from STUN
    pub own_candidates: Vec<String>,
    pub peers: Vec<PeerInfo>,
    pub voice: VoiceConfig,
    pub stream: StreamConfig,
}

/// Lobby member sent by the UI
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerMemberInput {
    pub user_id: String,
    pub virtual_ip_address: String,
    pub virtual_mac_address: String,
}

/// Running lobby session
struct ActiveSession {
    user_id: String,
    network_id: String,
    /// Backend access for reloading the member list, MEMBERS_CHANGED
    server_url: String,
    jwt: String,
    virtual_ip: String,
    virtual_mac: String,
    local_udp_port: u16,
    candidate_payload: String,
    /// The lobby's virtual subnet, TAP address, broadcast for games
    lan_subnet: Ipv4Net,
    udp_socket: Arc<UdpSocket>,
    stop_tx: watch::Sender<bool>,
    ws_outbound_tx: mpsc::UnboundedSender<SignalingMessage>,
    peers: Arc<RwLock<HashMap<String, PeerInfo>>>,
    ping_samples: Arc<Mutex<HashMap<String, Vec<f32>>>>,
    /// The thread reading the TAP, holds one descriptor of it
    tap_reader: Option<std::thread::JoinHandle<()>>,
    /// The TAP's write descriptor, held by the inbound task: gone once the session's tasks ended
    tap_writer: Weak<Mutex<File>>,
}

/// The active lobby as seen by execution plans, `{VIRTUAL_IP}`, `{VIRTUAL_BROADCAST}`, `{LOBBY_PEER_*}`
#[derive(Debug, Default, Clone)]
pub struct LobbyContext {
    /// The connected lobby, Fream network id
    pub network_id: Option<String>,
    pub virtual_ip: Option<String>,
    pub broadcast: Option<String>,
    pub peers: Vec<(String, String)>,
}

/// Lobby session of the app
pub struct MultiplayerManager {
    session: Arc<RwLock<Option<ActiveSession>>>,
    call_manager: CallManager,
    /// Start and stop run one after the other, two starts close together (e.g. a second click while the first
    /// connect still waited for pkexec) both ran: the first session was replaced without being stopped and kept
    /// running next to the second one
    lifecycle: tokio::sync::Mutex<()>,
}

impl Default for MultiplayerManager {
    fn default() -> Self {
        Self::new(CallManager::new())
    }
}

impl MultiplayerManager {
    pub fn new(call_manager: CallManager) -> Self {
        Self {
            session: Arc::new(RwLock::new(None)),
            call_manager,
            lifecycle: tokio::sync::Mutex::new(()),
        }
    }

    /// Our address, the lobby's broadcast address and the peers, user id, address for execution plans
    ///
    /// # Returns
    /// LobbyContext
    pub async fn get_active_lobby_context(&self) -> LobbyContext {
        let session_guard = self.session.read().await;
        let Some(session) = session_guard.as_ref() else {
            return LobbyContext::default();
        };
        let mut peers: Vec<(String, String)> = session
            .peers
            .read()
            .await
            .values()
            .map(|p| (p.user_id.clone(), p.virtual_ip.clone()))
            .collect();
        // Stable order: a plan writing the peers into a file writes the same file for the same lobby
        peers.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        LobbyContext {
            network_id: Some(session.network_id.clone()),
            virtual_ip: Some(session.virtual_ip.clone()),
            broadcast: Some(session.lan_subnet.broadcast().to_string()),
            peers,
        }
    }

    /// Subnet of the active lobby's virtual LAN
    ///
    /// # Returns
    /// Option<Ipv4Net>
    pub async fn active_lan_subnet(&self) -> Option<Ipv4Net> {
        self.session.read().await.as_ref().map(|s| s.lan_subnet)
    }
}

/// TAP interface exists
///
/// # Returns
/// true if present
pub fn tap_interface_exists() -> bool {
    Path::new(&format!("/sys/class/net/{}", TAP_INTERFACE_NAME)).exists()
}

/// Creates the TAP interface with pkexec if missing
///
/// # Returns
/// Ok when present
///
/// # Errors
/// Err when creating fails
pub fn ensure_tap_interface_internal() -> Result<(), String> {
    if tap_interface_exists() {
        return Ok(());
    }

    let uid = unsafe { libc::getuid() };
    let direct_status = crate::system::host_env::command("ip")
        .args([
            "tuntap",
            "add",
            "dev",
            TAP_INTERFACE_NAME,
            "mode",
            "tap",
            "user",
            &uid.to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    if let Ok(status) = direct_status {
        if status.success() {
            let _ = crate::system::host_env::command("ip")
                .args(["link", "set", "dev", TAP_INTERFACE_NAME, "up"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            return Ok(());
        }
    }

    let script = format!(
        "ip tuntap add dev {iface} mode tap user {uid} && ip link set dev {iface} up",
        iface = TAP_INTERFACE_NAME,
        uid = uid
    );

    let output = crate::system::host_env::command("pkexec")
        .args(["sh", "-c", &script])
        .output()
        .map_err(|e| format!("Failed to execute pkexec to create TAP interface: {}", e))?;

    if !output.status.success() {
        return Err(format!(
            "Failed to create TAP interface '{}': {}",
            TAP_INTERFACE_NAME,
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    Ok(())
}

/// Helper Method: Sets address, MAC and subnet of the TAP interface
///
/// # Arguments
/// * `virtual_ip` - own virtual IP
/// * `virtual_mac` - own MAC
/// * `subnet` - lobby subnet
///
/// # Returns
/// Ok when set
///
/// # Errors
/// Err when ip fails
fn configure_tap_ip_and_mac(virtual_ip: &str, virtual_mac: &str, subnet: Ipv4Net) -> Result<(), String> {
    let uid = unsafe { libc::getuid() };
    let prefix = subnet.prefix();
    let broadcast = subnet.broadcast();

    let direct_script = format!(
        "(ip link show {iface} >/dev/null 2>&1 || ip tuntap add dev {iface} mode tap user {uid}) && \
         ip link set dev {iface} down && \
         ip link set dev {iface} address {mac} && \
         ip addr flush dev {iface} && \
         ip addr add {ip}/{prefix} broadcast {broadcast} dev {iface} && \
         ip link set dev {iface} up",
        iface = TAP_INTERFACE_NAME,
        uid = uid,
        mac = virtual_mac,
        ip = virtual_ip
    );

    if let Ok(status) = crate::system::host_env::command("sh")
        .args(["-c", &direct_script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        if status.success() && open_tap_device(TAP_INTERFACE_NAME).is_ok() {
            let optional_script = format!(
                "ip route replace 255.255.255.255 dev {iface} src {ip} 2>/dev/null || true; \
                 firewall-cmd --zone=trusted --add-interface={iface} 2>/dev/null || true; \
                 iptables -C INPUT -i {iface} -j ACCEPT 2>/dev/null || iptables -I INPUT -i {iface} -j ACCEPT 2>/dev/null || true; \
                 iptables -C OUTPUT -o {iface} -j ACCEPT 2>/dev/null || iptables -I OUTPUT -o {iface} -j ACCEPT 2>/dev/null || true; \
                 modprobe uinput 2>/dev/null || true; \
                 chmod 0666 /dev/uinput /dev/input/uinput 2>/dev/null || true",
                iface = TAP_INTERFACE_NAME,
                ip = virtual_ip
            );
            let _ = crate::system::host_env::command("sh")
                .args(["-c", &optional_script])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            return Ok(());
        }
    }

    let pkexec_script = format!(
        "export PATH=\"/usr/sbin:/usr/bin:/sbin:/bin:$PATH\"; \
         ip link delete {iface} 2>/dev/null || true; \
         ip tuntap add dev {iface} mode tap user {uid} && \
         ip link set dev {iface} down && \
         ip link set dev {iface} address {mac} && \
         ip addr flush dev {iface} && \
         ip addr add {ip}/{prefix} broadcast {broadcast} dev {iface} && \
         ip link set dev {iface} up && \
         (ip route replace 255.255.255.255 dev {iface} src {ip} 2>/dev/null || true) && \
         (firewall-cmd --zone=trusted --add-interface={iface} 2>/dev/null || true) && \
         (iptables -C INPUT -i {iface} -j ACCEPT 2>/dev/null || iptables -I INPUT -i {iface} -j ACCEPT 2>/dev/null || true) && \
         (iptables -C OUTPUT -o {iface} -j ACCEPT 2>/dev/null || iptables -I OUTPUT -o {iface} -j ACCEPT 2>/dev/null || true) && \
         (modprobe uinput 2>/dev/null || true) && \
         (chmod 0666 /dev/uinput /dev/input/uinput 2>/dev/null || true)",
        iface = TAP_INTERFACE_NAME,
        uid = uid,
        mac = virtual_mac,
        ip = virtual_ip
    );

    let output = crate::system::host_env::command("pkexec")
        .args(["sh", "-c", &pkexec_script])
        .output()
        .map_err(|e| format!("Failed to configure TAP interface via pkexec: {}", e))?;

    if !output.status.success() {
        return Err(format!(
            "Failed to configure IP/MAC on '{}': {}",
            TAP_INTERFACE_NAME,
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    Ok(())
}

/// Helper Method: Opens the TAP device
///
/// # Arguments
/// * `iface_name` - interface
///
/// # Returns
/// File of the device
///
/// # Errors
/// Err when opening fails
fn open_tap_device(iface_name: &str) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/net/tun")
        .map_err(|e| format!("Failed to open /dev/net/tun: {}", e))?;

    let mut ifr = IfReq {
        ifr_name: [0; libc::IFNAMSIZ],
        ifr_flags: IFF_TAP | IFF_NO_PI,
        _padding: [0; 22],
    };

    for (i, byte) in iface_name.bytes().enumerate() {
        if i < libc::IFNAMSIZ - 1 {
            ifr.ifr_name[i] = byte as libc::c_char;
        }
    }

    let res = unsafe { libc::ioctl(file.as_raw_fd(), TUNSETIFF, &mut ifr) };
    if res < 0 {
        return Err(format!(
            "ioctl(TUNSETIFF) failed for {}: {}",
            iface_name,
            std::io::Error::last_os_error()
        ));
    }

    Ok(file)
}

/// Helper Method: MAC from text
///
/// # Arguments
/// * `mac_str` - aa:bb:cc:dd:ee:ff
///
/// # Returns
/// Six bytes
///
/// # Errors
/// Err when invalid
fn parse_mac(mac_str: &str) -> Result<[u8; 6], String> {
    let parts: Vec<&str> = mac_str.split(':').collect();
    if parts.len() != 6 {
        return Err(format!("Invalid MAC address: {}", mac_str));
    }
    let mut bytes = [0u8; 6];
    for (i, part) in parts.iter().enumerate() {
        bytes[i] = u8::from_str_radix(part, 16).map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}

/// Creates the TAP interface if missing
///
/// # Returns
/// true when present
///
/// # Errors
/// Err when creating fails
#[tauri::command]
pub async fn ensure_multiplayer_tap() -> Result<bool, String> {
    tokio::task::spawn_blocking(ensure_tap_interface_internal)
        .await
        .map_err(|e| e.to_string())??;
    Ok(tap_interface_exists())
}

/// Virtual LAN state
///
/// # Arguments
/// * `state` - multiplayer manager of the app
///
/// # Returns
/// MultiplayerStatus
///
/// # Errors
/// never
#[tauri::command]
pub async fn get_multiplayer_status(
    state: State<'_, MultiplayerManager>,
) -> Result<MultiplayerStatus, String> {
    let (voice, stream) = state.call_manager.get_configs();
    let session_guard = state.session.read().await;
    if let Some(session) = session_guard.as_ref() {
        let now = now_millis();
        let mut peers_map = session.peers.write().await;
        for peer in peers_map.values_mut() {
            peer.is_speaking = peer.in_voice
                && !peer.is_muted
                && now.saturating_sub(peer.last_voice_packet_ms) < 450;
        }
        let peers: Vec<PeerInfo> = peers_map.values().cloned().collect();

        Ok(MultiplayerStatus {
            tap_exists: tap_interface_exists(),
            active_network_id: Some(session.network_id.clone()),
            virtual_ip: Some(session.virtual_ip.clone()),
            virtual_mac: Some(session.virtual_mac.clone()),
            local_udp_port: Some(session.local_udp_port),
            own_candidates: split_candidates(&session.candidate_payload),
            peers,
            voice,
            stream,
        })
    } else {
        Ok(MultiplayerStatus {
            tap_exists: tap_interface_exists(),
            active_network_id: None,
            virtual_ip: None,
            virtual_mac: None,
            local_udp_port: None,
            own_candidates: Vec::new(),
            peers: Vec::new(),
            voice,
            stream,
        })
    }
}

/// Pings a peer
///
/// # Arguments
/// * `app` - app handle
/// * `target_user_id` - peer
/// * `state` - multiplayer manager of the app
///
/// # Returns
/// Ok when sent
///
/// # Errors
/// Err without session
#[tauri::command]
pub async fn ping_multiplayer_peer(
    app: AppHandle,
    target_user_id: String,
    state: State<'_, MultiplayerManager>,
) -> Result<(), String> {
    let (our_user_id, network_id, udp_socket, ws_tx, peers, ping_samples) = {
        let session_guard = state.session.read().await;
        let Some(session) = session_guard.as_ref() else {
            return Err("Not connected to any Virtual LAN".to_string());
        };
        (
            session.user_id.clone(),
            session.network_id.clone(),
            session.udp_socket.clone(),
            session.ws_outbound_tx.clone(),
            session.peers.clone(),
            session.ping_samples.clone(),
        )
    };

    if let Ok(mut guard) = ping_samples.lock() {
        guard.insert(target_user_id.clone(), Vec::new());
    }

    tokio::spawn(async move {
        let total_probes = 10usize;
        for sent in 1..=total_probes {
            let payload = format!("{}:{}", our_user_id, now_micros());
            let mut pkt = Vec::with_capacity(MAGIC_DIAG_PING.len() + payload.len());
            pkt.extend_from_slice(MAGIC_DIAG_PING);
            pkt.extend_from_slice(payload.as_bytes());

            let (is_direct, endpoint_opt) = {
                let guard = peers.read().await;
                if let Some(peer) = guard.get(&target_user_id) {
                    (peer.connected, peer.endpoint)
                } else {
                    (false, None)
                }
            };

            if is_direct {
                if let Some(ep) = endpoint_opt {
                    let _ = udp_socket.send_to(&pkt, ep).await;
                }
            } else {
                let _ = ws_tx.send(build_relay_message(
                    &our_user_id,
                    &target_user_id,
                    &network_id,
                    &pkt,
                ));
            }

            tokio::time::sleep(Duration::from_millis(500)).await;

            let samples = ping_samples
                .lock()
                .ok()
                .and_then(|g| g.get(&target_user_id).cloned())
                .unwrap_or_default();

            let received = samples.len();
            let (last_ms, avg_ms, min_ms, max_ms) = if received > 0 {
                let last = samples.last().copied();
                let sum: f32 = samples.iter().sum();
                let avg = sum / (received as f32);
                let min = samples.iter().copied().fold(f32::INFINITY, f32::min);
                let max = samples.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                (last, Some(avg), Some(min), Some(max))
            } else {
                (None, None, None, None)
            };

            let _ = app.emit(
                "fream://multiplayer-ping-update",
                PingResultEvent {
                    target_user_id: target_user_id.clone(),
                    running: sent < total_probes,
                    samples_sent: sent,
                    samples_received: received,
                    last_ms,
                    avg_ms,
                    min_ms,
                    max_ms,
                },
            );
        }
    });

    Ok(())
}

/// Takes over the member list of the lobby
///
/// # Arguments
/// * `app` - app handle
/// * `members` - lobby members
/// * `user_id` - own user
/// * `state` - multiplayer manager of the app
///
/// # Returns
/// Ok
///
/// # Errors
/// Err without session
#[tauri::command]
pub async fn update_multiplayer_peers(
    app: AppHandle,
    members: Vec<PeerMemberInput>,
    user_id: String,
    state: State<'_, MultiplayerManager>,
) -> Result<(), String> {
    let applied = {
        let session_guard = state.session.read().await;
        let Some(session) = session_guard.as_ref() else {
            return Ok(());
        };
        if session.user_id != user_id {
            return Ok(());
        }
        apply_member_list(session, members).await
    };
    if applied.changed {
        crate::library::run::notify_multiplayer_lobby_changed(&app).await;
    }
    Ok(())
}

/// What a new member list changed
struct MemberListUpdate {
    /// Peers were added or removed
    changed: bool,
    /// We are still a member of the lobby
    still_member: bool,
}

/// Helper Method: Makes the peer table match the lobby's member list: removed members are dropped, new ones added, offline
/// until their presence or first packet arrives, the signaling task offers to them within a second
///
/// # Arguments
/// * `session` - &ActiveSession
/// * `members` - Vec<PeerMemberInput>
///
/// # Returns
/// MemberListUpdate
async fn apply_member_list(session: &ActiveSession, members: Vec<PeerMemberInput>) -> MemberListUpdate {
    let still_member = members.iter().any(|m| m.user_id == session.user_id);
    let mut peers_guard = session.peers.write().await;
    let active_member_ids: HashSet<String> = members
        .iter()
        .filter(|m| m.user_id != session.user_id)
        .map(|m| m.user_id.clone())
        .collect();

    let before = peers_guard.len();
    peers_guard.retain(|peer_id, _| active_member_ids.contains(peer_id));
    let mut changed = peers_guard.len() != before;

    for m in members {
        if m.user_id == session.user_id {
            continue;
        }
        let mac_bytes = parse_mac(&m.virtual_mac_address).unwrap_or([0; 6]);
        match peers_guard.get_mut(&m.user_id) {
            Some(existing) => {
                // A new address, lobby subnet changed matters to running games like a new member
                changed |= existing.virtual_ip != m.virtual_ip_address;
                existing.virtual_ip = m.virtual_ip_address;
                existing.virtual_mac = m.virtual_mac_address;
                existing.mac_bytes = mac_bytes;
            }
            None => {
                changed = true;
                peers_guard.insert(
                    m.user_id.clone(),
                    PeerInfo::new(m.user_id, m.virtual_ip_address, m.virtual_mac_address, mac_bytes, false),
                );
            }
        }
    }
    MemberListUpdate { changed, still_member }
}

/// Reloads the active lobby's member list from the backend, on MEMBERS_CHANGED or a message from an unknown member,
/// independent of any open window, if we were removed from the lobby, the session ends
///
/// # Arguments
/// * `app` - AppHandle
pub async fn reload_lobby_members(app: AppHandle) {
    let Some(state) = app.try_state::<MultiplayerManager>() else {
        return;
    };
    let (server_url, jwt, network_id) = {
        let guard = state.session.read().await;
        let Some(session) = guard.as_ref() else {
            return;
        };
        (session.server_url.clone(), session.jwt.clone(), session.network_id.clone())
    };

    let url = format!(
        "{}/api/multiplayer/network/members?networkId={}",
        server_url.trim_end_matches('/'),
        network_id
    );
    let members = match reqwest::Client::new()
        .get(&url)
        .header("Authorization", format!("Bearer {}", jwt.trim_matches('"')))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => match r.json::<Vec<PeerMemberInput>>().await {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[Multiplayer] member list of {} unreadable: {}", network_id, e);
                return;
            }
        },
        Ok(r) => {
            eprintln!("[Multiplayer] member list of {} not available: HTTP {}", network_id, r.status());
            return;
        }
        Err(e) => {
            eprintln!("[Multiplayer] member list of {} not available: {}", network_id, e);
            return;
        }
    };

    let applied = {
        let guard = state.session.read().await;
        let Some(session) = guard.as_ref() else {
            return;
        };
        if session.network_id != network_id {
            return;
        }
        apply_member_list(session, members).await
    };

    if !applied.still_member {
        println!("[Multiplayer] no longer a member of lobby {} -> leaving the virtual LAN", network_id);
        stop_multiplayer_session_internal(&state).await;
    }
    if applied.changed || !applied.still_member {
        crate::library::run::notify_multiplayer_lobby_changed(&app).await;
    }
    let _ = app.emit("fream://multiplayer-members-changed", &network_id);
    let _ = app.emit("fream://multiplayer-peer-updated", "");
}

/// Starts a lobby session with virtual LAN
///
/// # Arguments
/// * `app` - app handle
/// * `server_url` - server
/// * `jwt` - JWT of the user
/// * `user_id` - own user
/// * `network_id` - lobby
/// * `virtual_ip` - own virtual IP
/// * `virtual_mac` - own MAC
/// * `base_ip` - subnet address
/// * `subnet_mask` - subnet mask
/// * `members` - lobby members
/// * `state` - multiplayer manager of the app
///
/// # Returns
/// Ok when started
///
/// # Errors
/// Err when TAP or sockets fail
#[tauri::command]
pub async fn start_multiplayer_session(
    app: AppHandle,
    server_url: String,
    jwt: String,
    user_id: String,
    network_id: String,
    virtual_ip: String,
    virtual_mac: String,
    base_ip: String,
    subnet_mask: String,
    members: Vec<PeerMemberInput>,
    state: State<'_, MultiplayerManager>,
) -> Result<MultiplayerStatus, String> {
    let _lifecycle = state.lifecycle.lock().await;
    stop_session_locked(&state).await;

    let lan_subnet = Ipv4Net::from_base_and_mask(&base_ip, &subnet_mask)
        .ok_or_else(|| format!("Invalid lobby subnet {} / {}", base_ip, subnet_mask))?;
    let p2p_config = fetch_p2p_config(&server_url, &jwt).await;

    let ip_clone = virtual_ip.clone();
    let mac_clone = virtual_mac.clone();
    tokio::task::spawn_blocking(move || configure_tap_ip_and_mac(&ip_clone, &mac_clone, lan_subnet))
        .await
        .map_err(|e| e.to_string())??;

    let tap_read = open_tap_device(TAP_INTERFACE_NAME)?;
    let tap_write = tap_read
        .try_clone()
        .map_err(|e| format!("Failed to clone TAP file descriptor: {}", e))?;

    let (udp_socket, local_udp_port, candidate_payload) = create_p2p_udp_socket(&p2p_config).await?;
    let (stop_tx, stop_rx) = watch::channel(false);
    let (ws_outbound_tx, ws_outbound_rx) = mpsc::unbounded_channel::<SignalingMessage>();

    let peers_map: Arc<RwLock<HashMap<String, PeerInfo>>> = Arc::new(RwLock::new(HashMap::new()));
    {
        let mut guard = peers_map.write().await;
        for m in members {
            if m.user_id == user_id {
                continue;
            }
            let mac_bytes = parse_mac(&m.virtual_mac_address).unwrap_or([0; 6]);
            guard.insert(
                m.user_id.clone(),
                PeerInfo::new(m.user_id, m.virtual_ip_address, m.virtual_mac_address, mac_bytes, false),
            );
        }
    }

    let ping_samples: Arc<Mutex<HashMap<String, Vec<f32>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let tap_writer = Arc::new(Mutex::new(tap_write));
    let tap_writer_weak = Arc::downgrade(&tap_writer);
    let call_manager = state.call_manager.clone();
    let signaling_connected = Arc::new(std::sync::atomic::AtomicBool::new(false));

    call_manager.attach_session(
        &app,
        CallTransport {
            user_id: user_id.clone(),
            network_id: network_id.clone(),
            udp_socket: udp_socket.clone(),
            ws_outbound_tx: ws_outbound_tx.clone(),
            peers: peers_map.clone(),
            signaling_connected: signaling_connected.clone(),
            own_candidates: split_candidates(&candidate_payload),
        },
    );

    spawn_p2p_connection_tasks(
        app.clone(),
        server_url.clone(),
        jwt.clone(),
        user_id.clone(),
        network_id.clone(),
        candidate_payload.clone(),
        p2p_config,
        udp_socket.clone(),
        peers_map.clone(),
        Some(tap_writer),
        ping_samples.clone(),
        call_manager.clone(),
        ws_outbound_tx.clone(),
        ws_outbound_rx,
        stop_rx.clone(),
        signaling_connected,
    );

    // Spawn TAP -> UDP / WebSocket Relay reader thread
    let (tap_frame_tx, mut tap_frame_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let tap_stop_rx = stop_rx.clone();

    let tap_reader = spawn_tap_reader(tap_read, tap_stop_rx, tap_frame_tx);

    let outbound_udp = udp_socket.clone();
    let outbound_ws_tx = ws_outbound_tx.clone();
    let outbound_user_id = user_id.clone();
    let outbound_net_id = network_id.clone();
    let outbound_peers = peers_map.clone();
    let mut outbound_stop_rx = stop_rx;

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = wait_for_stop(&mut outbound_stop_rx) => break,
                Some(frame) = tap_frame_rx.recv() => {
                    if frame.len() < 14 { continue; }
                    let dst_mac = &frame[0..6];
                    let is_broadcast_or_multicast =
                        dst_mac == [0xff, 0xff, 0xff, 0xff, 0xff, 0xff] || (dst_mac[0] & 0x01) == 1;

                    let mut l2_packet = Vec::with_capacity(MAGIC_L2_FRAME.len() + frame.len());
                    l2_packet.extend_from_slice(MAGIC_L2_FRAME);
                    l2_packet.extend_from_slice(&frame);

                    let peers_guard = outbound_peers.read().await;
                    for peer in peers_guard.values() {
                        if is_broadcast_or_multicast || peer.mac_bytes == dst_mac {
                            if peer.connected {
                                if let Some(endpoint) = peer.endpoint {
                                    let _ = outbound_udp.send_to(&l2_packet, endpoint).await;
                                }
                            } else if peer.relayed {
                                let _ = outbound_ws_tx.send(build_relay_message(
                                    &outbound_user_id,
                                    &peer.user_id,
                                    &outbound_net_id,
                                    &l2_packet,
                                ));
                            }
                        }
                    }
                }
                else => break,
            }
        }
    });

    let peers_list: Vec<PeerInfo> = peers_map.read().await.values().cloned().collect();
    let (voice_snapshot, stream_snapshot) = call_manager.get_configs();

    let new_session = ActiveSession {
        user_id,
        network_id: network_id.clone(),
        server_url,
        jwt,
        virtual_ip: virtual_ip.clone(),
        virtual_mac: virtual_mac.clone(),
        local_udp_port,
        candidate_payload: candidate_payload.clone(),
        lan_subnet,
        udp_socket,
        stop_tx,
        ws_outbound_tx,
        peers: peers_map,
        ping_samples,
        tap_reader: Some(tap_reader),
        tap_writer: tap_writer_weak,
    };

    let replaced = state.session.write().await.replace(new_session);
    if let Some(old) = replaced {
        // Cannot happen under the lifecycle lock, never leave a session running unstopped
        let _ = old.stop_tx.send(true);
    }

    // Connected while a game runs, e.g. from the in-game overlay: the game's plan gets our address and the peers
    // now, OnMultiplayerLobbyChange, not only at the next start, in the background: resolves user names
    let notify_app = app.clone();
    tokio::spawn(async move { crate::library::run::notify_multiplayer_lobby_changed(&notify_app).await });

    Ok(MultiplayerStatus {
        tap_exists: true,
        active_network_id: Some(network_id),
        virtual_ip: Some(virtual_ip),
        virtual_mac: Some(virtual_mac),
        local_udp_port: Some(local_udp_port),
        own_candidates: split_candidates(&candidate_payload),
        peers: peers_list,
        voice: voice_snapshot,
        stream: stream_snapshot,
    })
}

/// `"a:1,b:2"` -> `["a:1", "b:2"]`.
///
/// # Arguments
/// * `payload` - &str
///
/// # Returns
/// Vec<String>
pub fn split_candidates(payload: &str) -> Vec<String> {
    payload.split(',').map(str::trim).filter(|c| !c.is_empty()).map(str::to_string).collect()
}

const TAP_POLL_MS: i32 = 200;
/// How long a stop waits for the session's TAP descriptors to close
const TAP_RELEASE_TIMEOUT: Duration = Duration::from_secs(2);

/// Whether the TAP has a frame to read within `timeout_ms`.
///
/// # Arguments
/// * `file` - &File
/// * `timeout_ms` - i32
///
/// # Returns
/// bool
pub(crate) fn tap_readable(file: &File, timeout_ms: i32) -> bool {
    let mut fds = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let n = unsafe { libc::poll(&mut fds, 1, timeout_ms) };
    // An error, e.g. the interface was deleted counts as readable: read() then fails and ends the reader
    n > 0 && fds.revents != 0
}

/// Reads Ethernet frames from the TAP until the session stops, waits with a timeout: a blocking read() only returned
/// with the next frame, so a stopped session kept the TAP attached and a new one could not open it
///
/// # Arguments
/// * `file` - File
/// * `stop_rx` - watch::Receiver<bool>
/// * `frames` - mpsc::UnboundedSender<Vec<u8>>
///
/// # Returns
/// std::thread::JoinHandle<()>
pub(crate) fn spawn_tap_reader(
    file: File,
    stop_rx: watch::Receiver<bool>,
    frames: mpsc::UnboundedSender<Vec<u8>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut file = file;
        let mut buf = [0u8; 1536];
        while !*stop_rx.borrow() && stop_rx.has_changed().is_ok() {
            if !tap_readable(&file, TAP_POLL_MS) {
                continue;
            }
            match file.read(&mut buf) {
                Ok(n) if n >= 14 => {
                    if frames.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    })
}

/// Helper Method: Stops the session and its tasks
///
/// # Arguments
/// * `state` - multiplayer manager
async fn stop_multiplayer_session_internal(state: &MultiplayerManager) {
    let _lifecycle = state.lifecycle.lock().await;
    stop_session_locked(state).await;
}

/// Helper Method: Stops the session and waits until its TAP descriptors are closed, so the next session can attach to the TAP
/// (only one descriptor at a time: a second TUNSETIFF fails with EBUSY, measured)
///
/// # Arguments
/// * `state` - &MultiplayerManager
async fn stop_session_locked(state: &MultiplayerManager) {
    state.call_manager.detach_session();

    let Some(mut session) = state.session.write().await.take() else {
        return;
    };
    let _ = session.stop_tx.send(true);
    if let Some(reader) = session.tap_reader.take() {
        let _ = tokio::task::spawn_blocking(move || reader.join()).await;
    }
    let tap_writer = session.tap_writer.clone();
    drop(session);
    let deadline = Instant::now() + TAP_RELEASE_TIMEOUT;
    while tap_writer.strong_count() > 0 {
        if Instant::now() >= deadline {
            eprintln!("[Multiplayer] TAP writer of the stopped session still open after {:?}", TAP_RELEASE_TIMEOUT);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Stops the lobby session
///
/// # Arguments
/// * `state` - multiplayer manager of the app
///
/// # Returns
/// Ok
///
/// # Errors
/// never
#[tauri::command]
pub async fn stop_multiplayer_session(
    state: State<'_, MultiplayerManager>,
) -> Result<(), String> {
    stop_multiplayer_session_internal(&state).await;
    Ok(())
}
#[cfg(test)]
#[path = "../../tests/multiplayer/virtual_lan_test.rs"]
mod tests;
