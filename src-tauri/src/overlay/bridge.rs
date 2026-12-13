//! Protocol between the Fream client and its in-game overlay process: one JSON object per line over a Unix
//! socket, the overlay is a thin remote UI of the client: every command its pages invoke runs in the client
//! (`Invoke` / `Reply`), and the client's events are mirrored into the overlay, `Event`, so both always show the
//! same state, downloads, chat, library

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};

/// Message between main app and overlay
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum BridgeMessage {
    /// Client -> overlay, first message: which game the overlay belongs to
    #[serde(rename_all = "camelCase")]
    Hello { game_id: String },
    /// Overlay -> client: run this Tauri command in the client
    Invoke { id: u64, cmd: String, args: Value },
    /// Client -> overlay: result of an `Invoke`, `ok == false`: `value` is the error
    Reply { id: u64, ok: bool, value: Value },
    /// Client -> overlay: an event of the client, re-emitted in the overlay
    Event { name: String, payload: Value },
    /// Client -> overlay: the game ended, close the overlay
    Close,
    /// Client -> overlay: the controller combination was pressed, open or close the overlay
    Toggle,
    /// Overlay -> client: the overlay was opened or closed, while open the client sends the controller navigation
    /// `fream://pad-nav` as `Event`
    Opened { open: bool },
}

/// Events of the client that the overlay's pages listen to (see `listen()` in the frontend). Video frames
/// and Remote Play / call streaming events are left out: there is no overlay during Remote Play
pub const FORWARDED_EVENTS: &[&str] = &[
    "download-progress",
    "download-complete",
    "download-error",
    "download-paused",
    "download-cancelled",
    "game-started",
    "game-exited",
    "fream://chat-message",
    "fream://system-event",
    "fream://open-chat",
    "fream://multiplayer-members-changed",
    "fream://multiplayer-network-reconfigured",
    "fream://multiplayer-peer-updated",
    "fream://multiplayer-ping-update",
    "fream://voice-mic-level",
    // Notifications of the client, shown in the overlay too and its storage changes, language, settings
    "fream://overlay-toast",
    "fream://storage-changed",
    // The client's download queue, the overlay's download manager mirrors it, see downloadStore.ts
    "fream://download-queue",
    // A game asked for its invite dialog, Fream's emulator build, see `multiplayer::game_bridge`
    "fream://game-invite-dialog",
];

/// Writes one message, one line
///
/// # Arguments
/// * `writer` - &mut W
/// * `message` - &BridgeMessage
///
/// # Returns
/// std::io::Result<()>
///
/// # Errors
/// Err with the reason when it fails
pub fn write_message<W: Write>(writer: &mut W, message: &BridgeMessage) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(message).map_err(std::io::Error::other)?;
    line.push(b'\n');
    writer.write_all(&line)?;
    writer.flush()
}

/// Reads messages until the stream ends, unreadable lines are skipped, and logged
///
/// # Arguments
/// * `reader` - R
/// * `on_message` - impl FnMut(BridgeMessage)
pub fn read_messages<R: Read>(reader: R, mut on_message: impl FnMut(BridgeMessage)) {
    for line in BufReader::new(reader).lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<BridgeMessage>(&line) {
            Ok(message) => on_message(message),
            Err(e) => eprintln!("[Overlay] unreadable bridge message ({}): {:.200}", e, line),
        }
    }
}

/// Event payloads arrive as JSON text from Tauri, non-JSON text is passed on as a string
///
/// # Arguments
/// * `raw` - &str
///
/// # Returns
/// Value
pub fn payload_value(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()))
}

#[cfg(test)]
#[path = "../../tests/overlay/bridge_test.rs"]
mod tests;
