//! The game bridge: emulators inside running games, e.g. Fream's gbe_fork build talk to Fream for game invites
//!
//! Emulator-neutral, "Fream game bridge protocol", version `PROTOCOL`. Fream listens on 127.0.0.1, random port;
//! whether a game gets the address is up to its executor's execution plan: the placeholder `{FREAM_BRIDGE}`
//! (`<host>:<port>/<game id>`) goes into an environment variable the emulator reads (gbe_fork build:
//! `FREAM_BRIDGE`). Games whose plan does not set it, or whose emulator does not speak the protocol, never
//! connect: nothing changes for them
//!
//! One JSON object per line. Players are Fream's numeric user ids, `{USER_NUMID}`, decimal strings, how to join
//! a session is an opaque `join_token` of the emulator, gbe_fork: Steam lobby id / connect string, which Fream
//! only carries from the inviter's emulator to the invitee's
//! - emulator -> Fream: `hello {protocol, game, emulator, user, capabilities}`, `session {join_token}`, the session
//!   others can join now, `""` = none, `invite_dialog {join_token}`, the game wants to invite -> Fream's invite
//!   window, `invite_sent {to, join_token}`, the game invited a player itself -> chat invite, `invite_received {from,
//!   join_token}`, not accepted automatically: the chat invite asks the player
//! - Fream -> emulator: `join {join_token, from}` when an invite is accepted, for a game that is still starting
//!   it waits until its emulator connects

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

/// Version of the protocol this client speaks, an emulator with another one is turned away
pub const PROTOCOL: u64 = 1;
/// A join for a game that is still starting waits this long for its emulator
const PENDING_JOIN_TTL: Duration = Duration::from_secs(5 * 60);
/// A line longer than this is not a message of the emulator, the connection is closed
const MAX_LINE: usize = 64 * 1024;

/// What the emulator of a game reported
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameEvent {
    pub game_id: String,
    /// `invite_dialog`, `invite_sent`, `invite_received`, `session`, `connected`, `disconnected`.
    pub kind: String,
    pub join_token: String,
    /// Numeric Fream id of the other player, `invite_sent`: invitee, `invite_received`: sender
    pub peer: String,
}

/// Bridge connection of a game for the UI
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameBridgeState {
    pub connected: bool,
    /// Name the emulator gave itself, e.g. `gbe_fork`, for logs and the UI
    pub emulator: String,
    /// Numeric Fream id the emulator runs as
    pub user: String,
    /// What it supports, `invite_dialog`, `invite_sent`, `invite_received`, `join`
    pub capabilities: Vec<String>,
    /// The session others can join now, `""` = none
    pub join_token: String,
}

/// Connected game
struct Conn {
    id: u64,
    tx: mpsc::UnboundedSender<String>,
    state: GameBridgeState,
}

/// Connections per game
#[derive(Default)]
struct Inner {
    conns: HashMap<String, Conn>,
    pending: HashMap<String, (String, Instant)>,
}

type EventSink = Arc<dyn Fn(GameEvent) + Send + Sync>;

/// The listener and the games connected to it
#[derive(Clone, Default)]
pub struct GameBridge {
    port: Arc<OnceLock<u16>>,
    inner: Arc<Mutex<Inner>>,
    next_id: Arc<AtomicU64>,
}

impl GameBridge {
    /// Listens on 127.0.0.1, any free port, `on_event` gets every report of a game
    ///
    /// # Arguments
    /// * `on_event` - EventSink
    ///
    /// # Returns
    /// std::io::Result<u16>
    ///
    /// # Errors
    /// Err with the reason when it fails
    pub async fn start(&self, on_event: EventSink) -> std::io::Result<u16> {
        if let Some(port) = self.port.get() {
            return Ok(*port);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let _ = self.port.set(port);
        let bridge = self.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let bridge = bridge.clone();
                        let on_event = on_event.clone();
                        tokio::spawn(async move { bridge.serve(stream, on_event).await });
                    }
                    Err(e) => {
                        eprintln!("[GameBridge] accept failed: {}", e);
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        });
        println!("[GameBridge] listening on 127.0.0.1:{}", port);
        Ok(port)
    }

    /// Value of `{FREAM_BRIDGE}` for a game start: `127.0.0.1:<port>/<game id>`, `None` while not listening
    ///
    /// # Arguments
    /// * `game_id` - &str
    ///
    /// # Returns
    /// Option<String>
    pub fn address(&self, game_id: &str) -> Option<String> {
        self.port.get().map(|port| format!("127.0.0.1:{}/{}", port, game_id))
    }

    /// Bridge state of a game
    ///
    /// # Arguments
    /// * `game_id` - id of the game
    ///
    /// # Returns
    /// GameBridgeState, default if not connected
    pub fn state(&self, game_id: &str) -> GameBridgeState {
        self.inner.lock().unwrap().conns.get(game_id).map(|c| c.state.clone()).unwrap_or_default()
    }

    /// Sends a command to the game's emulator, while the game is not connected, yet it waits for it
    /// Returns whether it was sent now
    ///
    /// # Arguments
    /// * `game_id` - &str
    /// * `command` - Value
    ///
    /// # Returns
    /// bool
    pub fn send_or_queue(&self, game_id: &str, command: Value) -> bool {
        let line = command.to_string();
        let mut inner = self.inner.lock().unwrap();
        if let Some(conn) = inner.conns.get(game_id) {
            if conn.tx.send(line.clone()).is_ok() {
                return true;
            }
        }
        inner.pending.insert(game_id.to_string(), (line, Instant::now()));
        false
    }

    /// Helper Method: Reads messages of a game until it disconnects
    ///
    /// # Arguments
    /// * `stream` - connection
    /// * `on_event` - event sink
    async fn serve(&self, stream: TcpStream, on_event: EventSink) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (read, mut write) = stream.into_split();
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                if write.write_all(format!("{}\n", line).as_bytes()).await.is_err() {
                    break;
                }
            }
        });

        let mut lines = BufReader::new(read);
        let mut buf = String::new();
        let mut game_id: Option<String> = None;
        loop {
            buf.clear();
            match lines.read_line(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) if buf.len() > MAX_LINE => break,
                Ok(_) => {}
            }
            let Ok(msg) = serde_json::from_str::<Value>(buf.trim()) else {
                continue;
            };
            let kind = msg.get("t").and_then(Value::as_str).unwrap_or_default().to_string();
            if kind == "hello" {
                let game = text(&msg, "game");
                let protocol = msg.get("protocol").and_then(Value::as_u64);
                if game.is_empty() || protocol != Some(PROTOCOL) {
                    eprintln!("[GameBridge] turned away an emulator (game '{}', protocol {:?}, need {})", game, protocol, PROTOCOL);
                    break;
                }
                let capabilities = msg
                    .get("capabilities")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                let state = GameBridgeState {
                    connected: true,
                    emulator: text(&msg, "emulator"),
                    user: text(&msg, "user"),
                    capabilities,
                    join_token: String::new(),
                };
                let pending = {
                    let mut inner = self.inner.lock().unwrap();
                    inner.conns.insert(game.clone(), Conn { id, tx: tx.clone(), state: state.clone() });
                    inner.pending.remove(&game).filter(|(_, at)| at.elapsed() < PENDING_JOIN_TTL)
                };
                if let Some((line, _)) = pending {
                    let _ = tx.send(line);
                }
                println!(
                    "[GameBridge] game {} connected ({}, user {}, capabilities {:?})",
                    game, state.emulator, state.user, state.capabilities
                );
                on_event(event(&game, "connected", &msg));
                game_id = Some(game);
                continue;
            }
            let Some(game) = game_id.as_ref() else {
                // nothing before hello
                continue;
            };
            {
                let mut inner = self.inner.lock().unwrap();
                let Some(conn) = inner.conns.get_mut(game).filter(|c| c.id == id) else {
                    // replaced by a newer connection of the same game
                    break;
                };
                if kind == "session" {
                    conn.state.join_token = text(&msg, "join_token");
                }
            }
            match kind.as_str() {
                "session" | "invite_dialog" | "invite_sent" | "invite_received" => {
                    println!("[GameBridge] game {}: {}", game, buf.trim());
                    on_event(event(game, &kind, &msg));
                }
                _ => {}
            }
        }

        if let Some(game) = game_id {
            let removed = {
                let mut inner = self.inner.lock().unwrap();
                match inner.conns.get(&game) {
                    Some(conn) if conn.id == id => inner.conns.remove(&game).is_some(),
                    _ => false,
                }
            };
            if removed {
                println!("[GameBridge] game {} disconnected", game);
                on_event(event(&game, "disconnected", &Value::Null));
            }
        }
        writer.abort();
    }
}

/// Helper Method: Text field of a message
///
/// # Arguments
/// * `msg` - message
/// * `key` - field
///
/// # Returns
/// Text, empty if missing
fn text(msg: &Value, key: &str) -> String {
    match msg.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Helper Method: Game event of a message
///
/// # Arguments
/// * `game_id` - id of the game
/// * `kind` - message type
/// * `msg` - message
///
/// # Returns
/// GameEvent
fn event(game_id: &str, kind: &str, msg: &Value) -> GameEvent {
    let peer = match kind {
        "invite_sent" => text(msg, "to"),
        "invite_received" => text(msg, "from"),
        _ => String::new(),
    };
    GameEvent {
        game_id: game_id.to_string(),
        kind: kind.to_string(),
        join_token: text(msg, "join_token"),
        peer,
    }
}

/// Starts the listener, its reports go to the windows, and, forwarded, to the in-game overlay of that game
///
/// # Arguments
/// * `app` - &AppHandle
pub fn start(app: &AppHandle) {
    let bridge = app.state::<GameBridge>().inner().clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let emit_app = app.clone();
        let sink: EventSink = Arc::new(move |e: GameEvent| {
            let name = match e.kind.as_str() {
                "invite_dialog" => "fream://game-invite-dialog",
                "invite_sent" => "fream://game-invite-sent",
                _ => "fream://game-bridge",
            };
            let overlay = emit_app.state::<crate::overlay::host::OverlayHost>().has_session(&e.game_id);
            let mut payload = serde_json::to_value(&e).unwrap_or(Value::Null);
            if let Value::Object(map) = &mut payload {
                map.insert("overlay".to_string(), json!(overlay));
            }
            let _ = emit_app.emit(name, payload);
        });
        if let Err(e) = bridge.start(sink).await {
            eprintln!("[GameBridge] could not listen: {}", e);
        }
    });
}

/// Joins the invite's session in the game, `join_token` of the inviter's emulator, `from` = inviter's numeric id;
/// for a game still starting, once its emulator is ready
///
/// # Arguments
/// * `game_id` - String
/// * `join_token` - String
/// * `from` - String
/// * `bridge` - tauri::State<, GameBridge>
///
/// # Returns
/// Result<bool, String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub fn game_bridge_join(
    game_id: String,
    join_token: String,
    from: String,
    bridge: tauri::State<'_, GameBridge>,
) -> Result<bool, String> {
    if join_token.is_empty() {
        return Err("invite without join token".to_string());
    }
    let command = json!({ "t": "join", "join_token": join_token, "from": from });
    let sent = bridge.send_or_queue(&game_id, command);
    println!("[GameBridge] join for game {} {}", game_id, if sent { "sent" } else { "waits for the game" });
    Ok(sent)
}

/// Bridge state of a game
///
/// # Arguments
/// * `game_id` - id of the game
/// * `bridge` - game bridge
///
/// # Returns
/// GameBridgeState
#[tauri::command]
pub fn game_bridge_state(game_id: String, bridge: tauri::State<'_, GameBridge>) -> GameBridgeState {
    bridge.state(&game_id)
}

#[cfg(test)]
#[path = "../../tests/multiplayer/game_bridge_test.rs"]
mod tests;
