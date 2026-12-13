//! Client side of the in-game overlay: decides how a game is started so the overlay can be shown, inside gamescope,
//! starts the overlay process per game and serves its bridge
//!
//! Commands of the overlay's pages are executed by the client's main window (`fream://overlay-invoke` -> `invoke()`
//! -> `overlay_bridge_reply`), so they behave exactly like in the client

use std::collections::HashMap;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, EventId, Listener, Manager, State};

use super::app::SOCKET_ENV;
use super::bridge::{payload_value, read_messages, write_message, BridgeMessage, FORWARDED_EVENTS};

const MAIN_WINDOW: &str = "main";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const DISPLAY_FILE_TIMEOUT: Duration = Duration::from_secs(30);

/// How a game has to be started for the overlay
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayLaunch {
    /// Fream itself runs inside gamescope, e.g. the gaming mode of a handheld: start the game normally, the overlay
    /// joins the same gamescope
    ExistingGamescope { display: String },
    /// Start the game in a full-screen gamescope window, the wrapper writes gamescope's `DISPLAY` to the file
    Nested { width: u32, height: u32, display_file: PathBuf },
}

type Writer = Arc<Mutex<Option<UnixStream>>>;

/// Connected overlay of a game
struct HostSession {
    writer: Writer,
    /// The overlay is open, reported by the overlay process with `Opened`
    open: Arc<AtomicBool>,
    child: Option<std::process::Child>,
    socket_path: PathBuf,
    listeners: Vec<EventId>,
}

/// Overlay sessions of the running games
pub struct OverlayHost {
    /// User setting, "In-game overlay", sent by the frontend at start and on change
    enabled: AtomicBool,
    /// User setting "Overlay key", see `hotkey`, sent by the frontend at start and on change
    hotkey: Mutex<String>,
    /// User setting "Controller button", see `pad_hotkey`, sent by the frontend at start and on change
    pad_hotkey: Mutex<String>,
    /// User setting "Controller only for the overlay": while it is open the game gets no controller input
    pad_exclusive: AtomicBool,
    sessions: Mutex<HashMap<String, HostSession>>,
}

impl Default for OverlayHost {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(true),
            hotkey: Mutex::new(super::hotkey::DEFAULT_HOTKEY.to_string()),
            pad_hotkey: Mutex::new(super::pad_hotkey::DEFAULT_PAD_HOTKEY.to_string()),
            pad_exclusive: AtomicBool::new(true),
            sessions: Mutex::new(HashMap::new()),
        }
    }
}

/// Inside a gamescope session gamescope exports its Wayland socket to every client
///
/// # Returns
/// bool
pub fn running_inside_gamescope() -> bool {
    std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").is_some()
}

/// Helper Method: XDG runtime folder or temp
///
/// # Returns
/// PathBuf of the folder
fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

/// Helper Method: Safe name part of a game id
///
/// # Arguments
/// * `game_id` - id of the game
///
/// # Returns
/// Up to 64 letters, digits and dashes
fn file_tag(game_id: &str) -> String {
    game_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect()
}

/// Displays of a nested gamescope: the overlay's and, with two Xwayland servers the game's
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamescopeDisplays {
    pub overlay: String,
    pub game: Option<String>,
}

/// Env of the overlay process: the game's X display, Shift+Tab is grabbed there too
pub const GAME_DISPLAY_ENV: &str = "FREAM_OVERLAY_GAME_DISPLAY";

/// The `sh -c` script gamescope starts: tells Fream gamescope's X displays, then becomes the game, same PID,
/// arguments untouched
///
/// gamescope runs with two Xwayland servers, `--xwayland-count 2`, as in Steam's gamescope session: the overlay
/// stays on the first, `DISPLAY`, the game goes to the second, `STEAM_GAME_DISPLAY_0`. On one shared server the
/// game's X grabs and focus handling broke the overlay: with the input routed to the overlay, Wine lost the X
/// focus and the game minimized itself, black behind the overlay and after closing it, without moving the
/// focus, Wine's pointer grab kept the mouse in the game, on its own server the game keeps its X focus
pub const DISPLAY_WRAPPER_SCRIPT: &str = r#"printf '%s\n%s\n' "$DISPLAY" "${STEAM_GAME_DISPLAY_0:-}" > "$0.tmp" && mv "$0.tmp" "$0"; [ -n "$STEAM_GAME_DISPLAY_0" ] && export DISPLAY="$STEAM_GAME_DISPLAY_0"; exec "$@""#;

/// Reads what `DISPLAY_WRAPPER_SCRIPT` wrote, an older single-line file: one display for both
///
/// # Arguments
/// * `text` - &str
///
/// # Returns
/// Option<GamescopeDisplays>
pub fn parse_display_file(text: &str) -> Option<GamescopeDisplays> {
    let mut lines = text.lines().map(str::trim);
    let overlay = lines.next().filter(|d| !d.is_empty())?.to_string();
    let game = lines.next().filter(|d| !d.is_empty() && *d != overlay).map(str::to_string);
    Some(GamescopeDisplays { overlay, game })
}

impl OverlayHost {
    /// An overlay process runs for the game
    ///
    /// # Arguments
    /// * `game_id` - &str
    ///
    /// # Returns
    /// bool
    pub fn has_session(&self, game_id: &str) -> bool {
        self.sessions.lock().unwrap().contains_key(game_id)
    }

    /// Overlay is enabled by the user
    ///
    /// # Returns
    /// true if enabled
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// How to start `game_id` so the overlay works, or `None`, overlay off / gamescope missing
    ///
    /// # Arguments
    /// * `app` - &AppHandle
    /// * `game_id` - &str
    ///
    /// # Returns
    /// Option<OverlayLaunch>
    pub fn plan_launch(&self, app: &AppHandle, game_id: &str) -> Option<OverlayLaunch> {
        if !self.enabled() {
            return None;
        }
        if running_inside_gamescope() {
            let display = std::env::var("DISPLAY").ok().filter(|d| !d.is_empty())?;
            return Some(OverlayLaunch::ExistingGamescope { display });
        }
        if !crate::streaming::remote_play::is_gamescope_available() {
            println!("[Overlay] gamescope not installed: game starts without overlay");
            return None;
        }
        // The real resolution of the monitor the gamescope window will appear on (not `primary_monitor()`:
        // GDK on Wayland has none, which made every game start at a 1920x1080 fallback)
        let ((width, height), source) = crate::system::screen::game_screen_size(app);
        println!("[Overlay] game screen {}x{} ({})", width, height, source);
        let display_file = runtime_dir().join(format!("fream-overlay-{}.display", file_tag(game_id)));
        let _ = std::fs::remove_file(&display_file);
        Some(OverlayLaunch::Nested { width, height, display_file })
    }

    /// Starts the overlay process for a running game. `display`: gamescope's X display for the overlay,
    /// `game_display`: the game's, when it runs on its own Xwayland
    ///
    /// # Arguments
    /// * `app` - &AppHandle
    /// * `game_id` - &str
    /// * `display` - &str
    /// * `game_display` - Option<&str>
    ///
    /// # Returns
    /// Result<(), String>
    ///
    /// # Errors
    /// Err with the reason when it fails
    pub fn start_session(
        &self,
        app: &AppHandle,
        game_id: &str,
        display: &str,
        game_display: Option<&str>,
    ) -> Result<(), String> {
        self.stop_session(app, game_id);
        let socket_path =
            runtime_dir().join(format!("fream-overlay-{}-{}.sock", std::process::id(), file_tag(game_id)));
        let _ = std::fs::remove_file(&socket_path);
        let listener = UnixListener::bind(&socket_path).map_err(|e| format!("overlay socket: {}", e))?;

        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = std::process::Command::new(exe);
        cmd.env(SOCKET_ENV, &socket_path)
            .env(super::hotkey::HOTKEY_ENV, self.hotkey.lock().unwrap().as_str())
            .env("DISPLAY", display)
            .env("GDK_BACKEND", "x11")
            // The overlay is an X11 client of gamescope's Xwayland, never of the desktop
            .env_remove("WAYLAND_DISPLAY")
            // The game's environment, network isolation shim must not reach the overlay
            .env_remove("LD_PRELOAD");
        match game_display {
            Some(game) => cmd.env(GAME_DISPLAY_ENV, game),
            None => cmd.env_remove(GAME_DISPLAY_ENV),
        };
        let child = cmd.spawn().map_err(|e| format!("overlay process: {}", e))?;
        println!(
            "[Overlay] started overlay process pid {} for {} on DISPLAY {} (game on {})",
            child.id(),
            game_id,
            display,
            game_display.unwrap_or(display)
        );

        let writer: Writer = Arc::new(Mutex::new(None));
        let open = Arc::new(AtomicBool::new(false));
        let listeners = FORWARDED_EVENTS
            .iter()
            .map(|name| {
                let writer = writer.clone();
                let event = (*name).to_string();
                app.listen_any(*name, move |e| {
                    send(&writer, &BridgeMessage::Event { name: event.clone(), payload: payload_value(e.payload()) });
                })
            })
            .collect();

        self.sessions.lock().unwrap().insert(
            game_id.to_string(),
            HostSession {
                writer: writer.clone(),
                open: open.clone(),
                child: Some(child),
                socket_path: socket_path.clone(),
                listeners,
            },
        );
        super::pad_hotkey::spawn_watcher(app.clone());

        let app = app.clone();
        let session = game_id.to_string();
        std::thread::spawn(move || {
            let Some(stream) = accept_with_timeout(&listener, CONNECT_TIMEOUT) else {
                eprintln!("[Overlay] overlay process of {} did not connect", session);
                return;
            };
            let _ = std::fs::remove_file(&socket_path);
            let Ok(reader) = stream.try_clone() else { return };
            *writer.lock().unwrap() = Some(stream);
            send(&writer, &BridgeMessage::Hello { game_id: session.clone() });
            read_messages(reader, |message| match message {
                BridgeMessage::Invoke { id, cmd, args } => forward_invoke(&app, &writer, &session, id, cmd, args),
                BridgeMessage::Opened { open: now_open } => open.store(now_open, Ordering::Relaxed),
                _ => {}
            });
            open.store(false, Ordering::Relaxed);
            println!("[Overlay] overlay process of {} disconnected", session);
            *writer.lock().unwrap() = None;
        });
        Ok(())
    }

    /// Ends the overlay of a game, game ended / stopped
    ///
    /// # Arguments
    /// * `app` - &AppHandle
    /// * `game_id` - &str
    pub fn stop_session(&self, app: &AppHandle, game_id: &str) {
        let Some(mut session) = self.sessions.lock().unwrap().remove(game_id) else {
            return;
        };
        for id in session.listeners.drain(..) {
            app.unlisten(id);
        }
        send(&session.writer, &BridgeMessage::Close);
        let _ = std::fs::remove_file(&session.socket_path);
        if let Some(mut child) = session.child.take() {
            std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline {
                    if let Ok(Some(_)) = child.try_wait() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }

    /// At least one game runs with an overlay
    ///
    /// # Returns
    /// bool
    pub fn has_sessions(&self) -> bool {
        !self.sessions.lock().unwrap().is_empty()
    }

    /// The controller combination of the setting, e.g. `guide`
    ///
    /// # Returns
    /// String
    pub fn pad_hotkey(&self) -> String {
        self.pad_hotkey.lock().unwrap().clone()
    }

    /// The game gets no controller input while its overlay is open, user setting
    ///
    /// # Returns
    /// bool
    pub fn pad_exclusive(&self) -> bool {
        self.pad_exclusive.load(Ordering::Relaxed)
    }

    /// An overlay is open
    ///
    /// # Returns
    /// bool
    pub fn any_open(&self) -> bool {
        self.sessions.lock().unwrap().values().any(|s| s.open.load(Ordering::Relaxed))
    }

    /// Sends a client event to every open overlay, e.g. the controller navigation
    ///
    /// # Arguments
    /// * `name` - event name
    /// * `payload` - Value
    pub fn emit_to_open(&self, name: &str, payload: Value) {
        let writers: Vec<Writer> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter(|s| s.open.load(Ordering::Relaxed))
            .map(|s| s.writer.clone())
            .collect();
        for writer in writers {
            send(&writer, &BridgeMessage::Event { name: name.to_string(), payload: payload.clone() });
        }
    }

    /// Opens or closes the overlay of every running game, the controller combination was pressed
    pub fn toggle_all(&self) {
        let writers: Vec<Writer> = self.sessions.lock().unwrap().values().map(|s| s.writer.clone()).collect();
        for writer in writers {
            send(&writer, &BridgeMessage::Toggle);
        }
    }

    /// Helper Method: Answers a request of an overlay
    ///
    /// # Arguments
    /// * `session` - session id
    /// * `id` - request id
    /// * `ok` - success
    /// * `value` - result
    fn reply(&self, session: &str, id: u64, ok: bool, value: Value) {
        let writer = self.sessions.lock().unwrap().get(session).map(|s| s.writer.clone());
        if let Some(writer) = writer {
            send(&writer, &BridgeMessage::Reply { id, ok, value });
        }
    }
}

/// Helper Method: Writes a message to an overlay
///
/// # Arguments
/// * `writer` - connection
/// * `message` - message
fn send(writer: &Writer, message: &BridgeMessage) {
    if let Some(stream) = writer.lock().unwrap().as_mut() {
        if let Err(e) = write_message(stream, message) {
            eprintln!("[Overlay] bridge write failed: {}", e);
        }
    }
}

/// Helper Method: Waits for the overlay to connect
///
/// # Arguments
/// * `listener` - socket
/// * `timeout` - maximum wait
///
/// # Returns
/// Stream, None on timeout
fn accept_with_timeout(listener: &UnixListener, timeout: Duration) -> Option<UnixStream> {
    listener.set_nonblocking(true).ok()?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).ok()?;
                return Some(stream);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return None,
        }
    }
    None
}

/// Command call of an overlay
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OverlayInvokeRequest {
    session: String,
    id: u64,
    cmd: String,
    args: Value,
}

/// Helper Method: The main window runs the command, `invoke` and answers with `overlay_bridge_reply`.
///
/// # Arguments
/// * `app` - &AppHandle
/// * `writer` - &Writer
/// * `session` - &str
/// * `id` - u64
/// * `cmd` - String
/// * `args` - Value
fn forward_invoke(app: &AppHandle, writer: &Writer, session: &str, id: u64, cmd: String, args: Value) {
    let request = OverlayInvokeRequest { session: session.to_string(), id, cmd, args };
    let delivered = app.get_webview_window(MAIN_WINDOW).is_some()
        && app.emit_to(MAIN_WINDOW, "fream://overlay-invoke", request).is_ok();
    if !delivered {
        send(writer, &BridgeMessage::Reply { id, ok: false, value: json!("Fream main window is not available") });
    }
}

/// Waits until the wrapper inside gamescope wrote gamescope's X displays
///
/// # Arguments
/// * `path` - &Path
///
/// # Returns
/// Option<GamescopeDisplays>
pub fn wait_for_display_file(path: &Path) -> Option<GamescopeDisplays> {
    let deadline = Instant::now() + DISPLAY_FILE_TIMEOUT;
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Some(displays) = parse_display_file(&text) {
                let _ = std::fs::remove_file(path);
                return Some(displays);
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}


/// Result of a command the main window ran for an overlay
///
/// # Arguments
/// * `session` - String
/// * `id` - u64
/// * `ok` - bool
/// * `value` - Value
/// * `host` - State<, OverlayHost>
#[tauri::command]
pub fn overlay_bridge_reply(session: String, id: u64, ok: bool, value: Value, host: State<'_, OverlayHost>) {
    host.reply(&session, id, ok, value);
}

/// The overlay key, e.g. `Shift+Tab`, `Ctrl+Shift+KeyO`, used for overlays started from now on, a running overlay
/// takes changes over through its page
///
/// # Arguments
/// * `hotkey` - String
/// * `host` - State<, OverlayHost>
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
pub fn overlay_set_hotkey(hotkey: String, host: State<'_, OverlayHost>) -> Result<(), String> {
    super::hotkey::Hotkey::parse(&hotkey).ok_or_else(|| format!("invalid hotkey '{}'", hotkey))?;
    *host.hotkey.lock().unwrap() = hotkey;
    Ok(())
}

/// The controller combination, e.g. `guide`, `back+start`, applies at once, also in a running game
///
/// # Arguments
/// * `hotkey` - String
/// * `host` - State<, OverlayHost>
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err for unknown buttons, duplicates or more than four buttons
#[tauri::command]
pub fn overlay_set_pad_hotkey(hotkey: String, host: State<'_, OverlayHost>) -> Result<(), String> {
    super::pad_hotkey::parse(&hotkey).ok_or_else(|| format!("invalid controller combination '{}'", hotkey))?;
    *host.pad_hotkey.lock().unwrap() = hotkey;
    Ok(())
}

/// While the overlay is open only Fream reads the controllers, the game gets no input, applies at once
///
/// # Arguments
/// * `enabled` - bool
/// * `host` - State<, OverlayHost>
#[tauri::command]
pub fn overlay_set_pad_exclusive(enabled: bool, host: State<'_, OverlayHost>) {
    host.pad_exclusive.store(enabled, Ordering::Relaxed);
}

/// Turns the overlay on or off
///
/// # Arguments
/// * `enabled` - on
/// * `host` - overlay host
#[tauri::command]
pub fn overlay_set_enabled(enabled: bool, host: State<'_, OverlayHost>) {
    host.enabled.store(enabled, Ordering::Relaxed);
}

/// For the settings page: is an overlay possible on this system, and how
///
/// # Arguments
/// * `host` - State<, OverlayHost>
///
/// # Returns
/// Value
#[tauri::command]
pub fn overlay_info(host: State<'_, OverlayHost>) -> Value {
    let mode = if running_inside_gamescope() {
        "gamescope"
    } else if crate::streaming::remote_play::is_gamescope_available() {
        "nested"
    } else {
        "unavailable"
    };
    json!({ "enabled": host.enabled(), "mode": mode })
}

/// Called with the app handle when the game process ended
///
/// # Arguments
/// * `app` - &AppHandle
/// * `game_id` - &str
pub fn on_game_ended(app: &AppHandle, game_id: &str) {
    app.state::<OverlayHost>().stop_session(app, game_id);
}

#[cfg(test)]
#[path = "../../tests/overlay/host_test.rs"]
mod tests;
