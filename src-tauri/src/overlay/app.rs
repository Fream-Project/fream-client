//! The overlay process: the same Fream binary started with `FREAM_OVERLAY_SOCKET` (and `DISPLAY` = gamescope's
//! Xwayland). It shows one transparent full-screen window, `/overlay` route that gamescope composites over the
//! game, its pages are the client's own pages, every command they invoke is forwarded to the client over the
//! bridge, and the client's events are mirrored here, so nothing runs twice and everything stays in sync

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindowBuilder};

use super::browser;
use super::bridge::{read_messages, write_message, BridgeMessage};
use super::hotkey::{self, Hotkey};
use super::x11::{HotkeyGrab, OverlayWindowX11};

/// Set by the client when it starts the overlay process
pub const SOCKET_ENV: &str = "FREAM_OVERLAY_SOCKET";
const WINDOW_LABEL: &str = "overlay";
/// Commands of the client can take long, e.g. preparing a download, the bridge waits this long for a reply
const INVOKE_TIMEOUT: Duration = Duration::from_secs(600);

/// Socket of the main app from the env
///
/// # Returns
/// Path, None outside the overlay
pub fn socket_from_env() -> Option<String> {
    std::env::var(SOCKET_ENV).ok().filter(|s| !s.trim().is_empty())
}

/// Overlay open and pinned state
#[derive(Default, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct Visibility {
    /// Overlay open: drawn and receiving keyboard / mouse
    open: bool,
    /// At least one pinned window: drawn while closed, input stays with the game
    pinned: bool,
    /// A notification is shown: drawn while closed, input stays with the game
    notifying: bool,
}

/// Connection of the overlay to the main app
#[derive(Default)]
pub struct OverlayProcess {
    writer: Mutex<Option<UnixStream>>,
    pending: Mutex<HashMap<u64, tokio::sync::oneshot::Sender<(bool, Value)>>>,
    next_id: AtomicU64,
    game_id: Mutex<String>,
    visibility: Mutex<Visibility>,
    x11: Mutex<Option<OverlayWindowX11>>,
    /// The overlay was open at the last `apply`, closing it checks for a minimized game
    was_open: Mutex<bool>,
    /// The hotkey grabs, overlay's server and game's server
    hotkeys: Mutex<Vec<HotkeyGrab>>,
}

impl OverlayProcess {
    /// Helper Method: Sends a message to the main app
    ///
    /// # Arguments
    /// * `message` - message
    ///
    /// # Returns
    /// Ok when sent
    ///
    /// # Errors
    /// Err without connection
    fn send(&self, message: &BridgeMessage) -> Result<(), String> {
        let mut guard = self.writer.lock().unwrap();
        let stream = guard.as_mut().ok_or("not connected to Fream")?;
        write_message(stream, message).map_err(|e| e.to_string())
    }

    /// Helper Method: Pushes the current visibility to gamescope and to the page
    ///
    /// # Arguments
    /// * `app` - &AppHandle
    fn apply(&self, app: &AppHandle) {
        let v = *self.visibility.lock().unwrap();
        let was_open = std::mem::replace(&mut *self.was_open.lock().unwrap(), v.open);
        if was_open != v.open {
            let _ = self.send(&BridgeMessage::Opened { open: v.open });
        }
        if let Some(x) = self.x11.lock().unwrap().as_ref() {
            if let Err(e) = x.apply(v.open || v.pinned || v.notifying, v.open) {
                eprintln!("[Overlay] could not update gamescope properties: {}", e);
            }
            if was_open && !v.open {
                match x.restore_minimized_games() {
                    Ok(restored) if !restored.is_empty() => {
                        println!("[Overlay] game window(s) {:x?} had minimized themselves: restored", restored)
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!("[Overlay] could not check the game window: {}", e),
                }
            }
        }
        let _ = app.emit("overlay://state", v);
    }

    /// Helper Method: Opens or closes the overlay
    ///
    /// # Arguments
    /// * `app` - app handle
    fn toggle(&self, app: &AppHandle) {
        {
            let mut v = self.visibility.lock().unwrap();
            v.open = !v.open;
        }
        self.apply(app);
    }
}


/// Helper Method: Runs a client command in the Fream client, all non-overlay commands of the overlay's pages end up here
///
/// # Arguments
/// * `cmd` - String
/// * `args` - Value
/// * `state` - State<, OverlayProcess>
///
/// # Returns
/// Result<Value, Value>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
async fn overlay_forward_invoke(cmd: String, args: Value, state: State<'_, OverlayProcess>) -> Result<Value, Value> {
    let id = state.next_id.fetch_add(1, Ordering::Relaxed) + 1;
    let (tx, rx) = tokio::sync::oneshot::channel();
    state.pending.lock().unwrap().insert(id, tx);
    if let Err(e) = state.send(&BridgeMessage::Invoke { id, cmd: cmd.clone(), args }) {
        state.pending.lock().unwrap().remove(&id);
        return Err(Value::String(e));
    }
    match tokio::time::timeout(INVOKE_TIMEOUT, rx).await {
        Ok(Ok((true, value))) => Ok(value),
        Ok(Ok((false, error))) => Err(error),
        Ok(Err(_)) => Err(Value::String("Fream closed the connection".into())),
        Err(_) => {
            state.pending.lock().unwrap().remove(&id);
            Err(Value::String(format!("{} did not answer in time", cmd)))
        }
    }
}

/// Helper Method: Open and pinned state for the UI
///
/// # Arguments
/// * `state` - overlay process
///
/// # Returns
/// JSON state
#[tauri::command]
fn overlay_get_state(state: State<'_, OverlayProcess>) -> Value {
    let v = *state.visibility.lock().unwrap();
    json!({ "open": v.open, "pinned": v.pinned, "gameId": state.game_id.lock().unwrap().clone() })
}

/// Helper Method: The hotkey setting changed while the game runs: grab the new combination at once
///
/// # Arguments
/// * `hotkey` - String
/// * `state` - State<, OverlayProcess>
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
fn overlay_apply_hotkey(hotkey: String, state: State<'_, OverlayProcess>) -> Result<(), String> {
    let key = Hotkey::parse(&hotkey).ok_or_else(|| format!("invalid hotkey '{}'", hotkey))?;
    for grab in state.hotkeys.lock().unwrap().iter() {
        if let Err(e) = grab.set(key) {
            eprintln!("[Overlay] hotkey {} on {}: {}", hotkey, grab.display(), e);
        }
    }
    println!("[Overlay] hotkey now {}", hotkey);
    Ok(())
}

/// Helper Method: Opens or closes the overlay from the UI
///
/// # Arguments
/// * `open` - open
/// * `app` - app handle
/// * `state` - overlay process
#[tauri::command]
fn overlay_set_open(open: bool, app: AppHandle, state: State<'_, OverlayProcess>) {
    state.visibility.lock().unwrap().open = open;
    state.apply(&app);
}

/// Helper Method: The page reports whether windows are pinned, they stay visible while the overlay is closed
///
/// # Arguments
/// * `pinned` - bool
/// * `app` - AppHandle
/// * `state` - State<, OverlayProcess>
#[tauri::command]
fn overlay_set_pinned(pinned: bool, app: AppHandle, state: State<'_, OverlayProcess>) {
    let changed = {
        let mut v = state.visibility.lock().unwrap();
        let changed = v.pinned != pinned;
        v.pinned = pinned;
        changed
    };
    if changed {
        state.apply(&app);
    }
}

/// Helper Method: The page reports whether notifications are on screen, they are shown while the overlay is closed too
///
/// # Arguments
/// * `notifying` - bool
/// * `app` - AppHandle
/// * `state` - State<, OverlayProcess>
#[tauri::command]
fn overlay_set_notifying(notifying: bool, app: AppHandle, state: State<'_, OverlayProcess>) {
    let changed = {
        let mut v = state.visibility.lock().unwrap();
        let changed = v.notifying != notifying;
        v.notifying = notifying;
        changed
    };
    if changed {
        state.apply(&app);
    }
}


/// Helper Method: Checks a browser URL
///
/// # Arguments
/// * `url` - URL
///
/// # Returns
/// URL text
///
/// # Errors
/// Err for other schemes than http and https
fn parse_web_url(url: &str) -> Result<String, String> {
    let parsed = tauri::Url::parse(url).map_err(|e| format!("invalid URL {}: {}", url, e))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed.to_string()),
        other => Err(format!("unsupported URL scheme {}", other)),
    }
}

/// Helper Method: Opens a browser tab at a place
///
/// # Arguments
/// * `app` - app handle
/// * `tab` - tab id
/// * `url` - URL
/// * `x` - left
/// * `y` - top
/// * `width` - width
/// * `height` - height
///
/// # Returns
/// Ok when opened
///
/// # Errors
/// Err for invalid URLs
#[tauri::command]
fn overlay_browser_open(
    app: AppHandle,
    tab: String,
    url: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let url = parse_web_url(&url)?;
    let handle = app.clone();
    app.run_on_main_thread(move || browser::open(&handle, &tab, &url, x, y, width, height))
        .map_err(|e| e.to_string())
}

/// Helper Method: Position / size of a tab, the browser window's content area and whether it is shown
///
/// # Arguments
/// * `app` - AppHandle
/// * `tab` - String
/// * `x` - f64
/// * `y` - f64
/// * `width` - f64
/// * `height` - f64
/// * `visible` - bool
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[tauri::command]
fn overlay_browser_set_bounds(
    app: AppHandle,
    tab: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    visible: bool,
) -> Result<(), String> {
    app.run_on_main_thread(move || browser::set_bounds(&tab, x, y, width, height, visible))
        .map_err(|e| e.to_string())
}

/// Helper Method: Loads a URL in a tab
///
/// # Arguments
/// * `app` - app handle
/// * `tab` - tab id
/// * `url` - URL
///
/// # Returns
/// Ok
///
/// # Errors
/// Err for invalid URLs
#[tauri::command]
fn overlay_browser_navigate(app: AppHandle, tab: String, url: String) -> Result<(), String> {
    let url = parse_web_url(&url)?;
    app.run_on_main_thread(move || browser::navigate(&tab, &url)).map_err(|e| e.to_string())
}

/// Helper Method: Back, forward or reload of a tab
///
/// # Arguments
/// * `app` - app handle
/// * `tab` - tab id
/// * `action` - back, forward or reload
///
/// # Returns
/// Ok
///
/// # Errors
/// Err when the main thread is gone
#[tauri::command]
fn overlay_browser_action(app: AppHandle, tab: String, action: String) -> Result<(), String> {
    app.run_on_main_thread(move || browser::action(&tab, &action)).map_err(|e| e.to_string())
}

/// Helper Method: Closes a tab
///
/// # Arguments
/// * `app` - app handle
/// * `tab` - tab id
///
/// # Returns
/// Ok
///
/// # Errors
/// Err when the main thread is gone
#[tauri::command]
fn overlay_browser_close(app: AppHandle, tab: String) -> Result<(), String> {
    app.run_on_main_thread(move || browser::close(&tab)).map_err(|e| e.to_string())
}


/// Helper Method: Connects to the main app, retries a few times
///
/// # Arguments
/// * `socket` - socket path
///
/// # Returns
/// UnixStream
///
/// # Errors
/// Err when it never answers
fn connect(socket: &str) -> Result<UnixStream, String> {
    let mut last_error = String::new();
    for _ in 0..50 {
        match UnixStream::connect(socket) {
            Ok(stream) => return Ok(stream),
            Err(e) => last_error = e.to_string(),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!("could not connect to Fream at {}: {}", socket, last_error))
}

/// Helper Method: Reads the client's messages: replies, mirrored events, controller toggle, end of the game
///
/// # Arguments
/// * `app` - AppHandle
/// * `stream` - UnixStream
fn spawn_bridge_reader(app: AppHandle, stream: UnixStream) {
    std::thread::spawn(move || {
        read_messages(stream, |message| {
            let state = app.state::<OverlayProcess>();
            match message {
                BridgeMessage::Reply { id, ok, value } => {
                    if let Some(tx) = state.pending.lock().unwrap().remove(&id) {
                        let _ = tx.send((ok, value));
                    }
                }
                BridgeMessage::Event { name, payload } => {
                    let _ = app.emit(&name, payload);
                }
                BridgeMessage::Hello { game_id } => {
                    *state.game_id.lock().unwrap() = game_id.clone();
                    let _ = app.emit("overlay://hello", json!({ "gameId": game_id }));
                }
                BridgeMessage::Close => {
                    println!("[Overlay] game ended, closing");
                    app.exit(0);
                }
                BridgeMessage::Toggle => {
                    let inner = app.clone();
                    let _ = app.run_on_main_thread(move || inner.state::<OverlayProcess>().toggle(&inner));
                }
                BridgeMessage::Invoke { .. } | BridgeMessage::Opened { .. } => {}
            }
        });
        // The client is gone, closed or crashed: nothing to show anymore
        println!("[Overlay] connection to Fream closed, exiting");
        app.exit(0);
    });
}

/// Helper Method: Creates the full-screen overlay window and hands it to gamescope as overlay, before it is ever shown, so
/// gamescope never treats it as an app window that would take the focus from the game
///
/// # Arguments
/// * `app` - &tauri::App
///
/// # Returns
/// Result<(), Box<dyn std::error::Error>>
///
/// # Errors
/// Err with the reason when it fails
fn create_overlay_window(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let mut builder = WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::App("overlay".into()))
        .title("Fream Overlay")
        .decorations(false)
        .transparent(true)
        .resizable(false)
        .skip_taskbar(true)
        .visible(false);
    if let Ok(dir) = app.path().app_data_dir() {
        // Own web storage: the client's storage is in use by the client process
        builder = builder.data_directory(dir.join("overlay-webview"));
    }
    let window = builder.build()?;

    if let Ok(Some(monitor)) = window.primary_monitor() {
        let _ = window.set_position(PhysicalPosition::new(0, 0));
        let _ = window.set_size(*monitor.size());
        println!("[Overlay] screen {}x{}", monitor.size().width, monitor.size().height);
    }
    use gtk::prelude::*;
    let gtk_window = window.gtk_window()?;
    // Browser tabs are laid over the page, before the window is realized
    browser::install(&gtk_window, &window.default_vbox()?)?;

    gtk_window.realize();
    let xid = gtk_window
        .window()
        .and_then(|w| w.downcast::<gdkx11::X11Window>().ok())
        .map(|w| w.xid() as u32)
        .ok_or("overlay window has no X11 id (not running on X11 / gamescope?)")?;

    let state = app.state::<OverlayProcess>();
    let game_display = std::env::var(super::host::GAME_DISPLAY_ENV).ok().filter(|d| !d.is_empty());
    match OverlayWindowX11::new(xid, game_display.as_deref()) {
        Ok(x) => {
            if let Err(e) = x.apply(false, false) {
                eprintln!("[Overlay] gamescope properties: {}", e);
            }
            *state.x11.lock().unwrap() = Some(x);
        }
        Err(e) => eprintln!("[Overlay] X11 not available: {}", e),
    }
    window.show()?;

    // The hotkey on the overlay's server, overlay open and on the game's, game has the keyboard
    let key = hotkey::from_env();
    let mut displays: Vec<Option<String>> = vec![None];
    if let Some(game) = game_display {
        displays.push(Some(game));
    }
    for display in displays {
        let hotkey_app = app.handle().clone();
        match HotkeyGrab::spawn(display.as_deref(), key, move || {
            let app = hotkey_app.clone();
            let inner = app.clone();
            // State changes go through the main thread like every other UI change
            let _ = app.run_on_main_thread(move || inner.state::<OverlayProcess>().toggle(&inner));
        }) {
            Ok(grab) => state.hotkeys.lock().unwrap().push(grab),
            Err(e) => eprintln!("[Overlay] hotkey not available on {}: {}", display.as_deref().unwrap_or("DISPLAY"), e),
        }
    }
    Ok(())
}

/// Runs the overlay process
///
/// # Arguments
/// * `socket` - socket of the main app
/// * `context` - Tauri context
pub fn run_overlay(socket: String, mut context: tauri::Context<tauri::Wry>) {
    println!("[Overlay] starting (socket {}, DISPLAY {:?})", socket, std::env::var("DISPLAY").ok());
    // No windows from the config: the overlay creates its own
    context.config_mut().app.windows.clear();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(OverlayProcess::default())
        .manage(crate::system::perf::PerfState::default())
        // Plugin pages in overlay windows: same cache as the client
        .register_uri_scheme_protocol(crate::plugins::SCHEME, |ctx, request| {
            crate::plugins::handle_protocol(ctx.app_handle(), request.uri().path())
        })
        // src/app.html runs exactly these commands locally for pages in overlay windows, keep both lists equal
        .invoke_handler(tauri::generate_handler![
            overlay_forward_invoke,
            crate::system::perf::overlay_perf_snapshot,
            overlay_get_state,
            overlay_set_open,
            overlay_apply_hotkey,
            overlay_set_pinned,
            overlay_set_notifying,
            overlay_browser_open,
            overlay_browser_set_bounds,
            overlay_browser_navigate,
            overlay_browser_action,
            overlay_browser_close,
        ])
        .setup(move |app| {
            let stream = connect(&socket)?;
            let reader = stream.try_clone()?;
            *app.state::<OverlayProcess>().writer.lock().unwrap() = Some(stream);
            spawn_bridge_reader(app.handle().clone(), reader);
            create_overlay_window(app)?;
            Ok(())
        })
        .run(context)
        .expect("error while running the Fream overlay");
}
