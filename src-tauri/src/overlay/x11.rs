//! gamescope integration of the overlay window, inside gamescope's Xwayland
//!
//! gamescope composites a window with `STEAM_OVERLAY = 1` on top of the game, with alpha, whatever the game
//! renders with, Vulkan, OpenGL, DirectX via Proton. `_NET_WM_WINDOW_OPACITY` shows / hides it and
//! `STEAM_INPUT_FOCUS = 1` routes keyboard AND mouse to it, with `0` all input goes to the game even where
//! the overlay is drawn, pinned windows
//!
//! In a nested gamescope the game runs on its own Xwayland server, see `DISPLAY_WRAPPER_SCRIPT`: the input
//! focus moving to the overlay is no X focus change for the game, so Wine keeps it active (on one shared server
//! full-screen games minimized themselves when the overlay opened) and its pointer grab does not hold the mouse
//! The hotkey, default Shift+Tab is a passive key grab on the root window of both servers: delivered to us
//! whichever has the keyboard
//!
//! In an existing gamescope, gaming mode of a handheld the overlay goes to gamescope's server 0, see
//! `gamescope_root_display` and the game stays on Fream's server: the same two-server layout as nested

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, GrabMode, InputFocus, ModMask, PropMode, Window,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::hotkey::Hotkey;
/// ICCCM `WM_STATE` values
const WM_STATE_NORMAL: u32 = 1;
const WM_STATE_ICONIC: u32 = 3;
/// Holding the hotkey, key repeat must not toggle the overlay several times
const TOGGLE_DEBOUNCE: Duration = Duration::from_millis(300);

/// The overlay window's gamescope properties
pub struct OverlayWindowX11 {
    conn: RustConnection,
    window: Window,
    steam_overlay: u32,
    opacity: u32,
    input_focus: u32,
    /// Connection to the game's X server, its own Xwayland for the minimize safety net
    game: Option<RustConnection>,
}

/// Helper Method: Atom of a name
///
/// # Arguments
/// * `conn` - X11 connection
/// * `name` - atom name
///
/// # Returns
/// Atom
///
/// # Errors
/// Err when X11 fails
fn intern(conn: &RustConnection, name: &str) -> Result<u32, String> {
    conn.intern_atom(false, name.as_bytes())
        .map_err(|e| e.to_string())?
        .reply()
        .map(|r| r.atom)
        .map_err(|e| e.to_string())
}

impl OverlayWindowX11 {
    /// Connects to the X display of the overlay process, `DISPLAY` = gamescope's Xwayland and, if the game runs
    /// on another one, to the game's
    pub fn new(window: Window, game_display: Option<&str>) -> Result<Self, String> {
        let (conn, _) = x11rb::connect(None).map_err(|e| format!("X11 connect: {}", e))?;
        let steam_overlay = intern(&conn, "STEAM_OVERLAY")?;
        let opacity = intern(&conn, "_NET_WM_WINDOW_OPACITY")?;
        let input_focus = intern(&conn, "STEAM_INPUT_FOCUS")?;
        let game = game_display.and_then(|d| match x11rb::connect(Some(d)) {
            Ok((c, _)) => Some(c),
            Err(e) => {
                eprintln!("[Overlay] game display {}: {}", d, e);
                None
            }
        });
        Ok(Self { conn, window, steam_overlay, opacity, input_focus, game })
    }

    /// `visible`: drawn over the game, open, or closed with pinned windows. `input`: keyboard and mouse go to
    /// the overlay, open instead of the game
    ///
    /// # Arguments
    /// * `visible` - bool
    /// * `input` - bool
    ///
    /// # Returns
    /// Result<(), String>
    ///
    /// # Errors
    /// Err with the reason when it fails
    pub fn apply(&self, visible: bool, input: bool) -> Result<(), String> {
        let set = |atom: u32, value: u32| {
            self.conn
                .change_property32(PropMode::REPLACE, self.window, atom, AtomEnum::CARDINAL, &[value])
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        set(self.steam_overlay, 1)?;
        set(self.opacity, if visible { 0xFFFF_FFFF } else { 0 })?;
        set(self.input_focus, u32::from(input))?;
        if input && self.game.is_some() {
            // gamescope routes the keyboard to this server but sets no X focus on an overlay window: without it
            // X drops the key events, measured: typing in the overlay did nothing, no game on this server, so
            // taking the focus here does not touch the game
            self.conn
                .set_input_focus(InputFocus::PARENT, self.window, x11rb::CURRENT_TIME)
                .map_err(|e| e.to_string())?;
        }
        self.conn.flush().map_err(|e| e.to_string())
    }

    /// Safety net when the overlay closes: a top-level window of the game that minimized itself anyway (Iconic,
    /// e.g. when the game shares the overlay's X server) is set back to Normal, Wine restores the window on that
    /// `WM_STATE` change, measured: the picture comes back at once. Returns the windows restored
    ///
    /// # Returns
    /// Result<Vec<Window>, String>
    ///
    /// # Errors
    /// Err with the reason when it fails
    pub fn restore_minimized_games(&self) -> Result<Vec<Window>, String> {
        let conn = self.game.as_ref().unwrap_or(&self.conn);
        let wm_state = intern(conn, "WM_STATE")?;
        let root = conn.setup().roots[0].root;
        let tree = conn.query_tree(root).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
        let mut restored = Vec::new();
        for window in tree.children.into_iter().filter(|w| *w != self.window) {
            let Ok(cookie) = conn.get_property(false, window, wm_state, wm_state, 0, 2) else { continue };
            let Ok(state) = cookie.reply() else { continue };
            let values: Vec<u32> = state.value32().map(|v| v.collect()).unwrap_or_default();
            if values.first() == Some(&WM_STATE_ICONIC) {
                let icon = values.get(1).copied().unwrap_or(0);
                conn.change_property32(PropMode::REPLACE, window, wm_state, wm_state, &[WM_STATE_NORMAL, icon])
                    .map_err(|e| e.to_string())?;
                restored.push(window);
            }
        }
        conn.flush().map_err(|e| e.to_string())?;
        Ok(restored)
    }
}

/// The overlay hotkey grabbed on the root window of one X display, passive grab: delivered to us whichever window has
/// the keyboard. `set` grabs another combination at once, setting changed while the game runs
pub struct HotkeyGrab {
    conn: Arc<RustConnection>,
    root: Window,
    display: String,
    /// Grabbed now: X key code and modifier mask
    current: Arc<Mutex<Option<(u8, u16)>>>,
}

/// Lock keys that must not stop the hotkey from matching: Caps Lock, Num Lock, Mod2
const LOCK_VARIANTS: [u16; 4] = [0, 1 << 1, 1 << 4, (1 << 1) | (1 << 4)];
/// Modifiers a hotkey can use, Shift, Control, Mod1, Mod4, everything else in the event state is ignored
const HOTKEY_MODIFIERS: u16 = 1 | (1 << 2) | (1 << 3) | (1 << 6);

impl HotkeyGrab {
    /// Grabs `hotkey` on `display`, `None`: `DISPLAY` and calls `on_toggle` for every press, own thread
    ///
    /// # Arguments
    /// * `display` - Option<&str>
    /// * `hotkey` - Hotkey
    /// * `on_toggle` - impl Fn() + Send +
    ///
    /// # Returns
    /// Result<Self, String>
    ///
    /// # Errors
    /// Err with the reason when it fails
    pub fn spawn(display: Option<&str>, hotkey: Hotkey, on_toggle: impl Fn() + Send + 'static) -> Result<Self, String> {
        let (conn, screen_num) = x11rb::connect(display).map_err(|e| format!("X11 connect: {}", e))?;
        let conn = Arc::new(conn);
        let root = conn.setup().roots[screen_num].root;
        let grab = Self {
            conn: conn.clone(),
            root,
            display: display.map(str::to_string).unwrap_or_else(|| std::env::var("DISPLAY").unwrap_or_default()),
            current: Arc::new(Mutex::new(None)),
        };
        grab.set(hotkey)?;

        let current = grab.current.clone();
        std::thread::Builder::new()
            .name("overlay-hotkey".into())
            .spawn(move || {
                let mut last = Instant::now() - TOGGLE_DEBOUNCE;
                loop {
                    match conn.wait_for_event() {
                        Ok(Event::KeyPress(ev)) => {
                            let Some((keycode, mods)) = *current.lock().unwrap() else { continue };
                            if ev.detail == keycode && (u16::from(ev.state) & HOTKEY_MODIFIERS) == mods {
                                if last.elapsed() >= TOGGLE_DEBOUNCE {
                                    last = Instant::now();
                                    on_toggle();
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(e) => {
                            eprintln!("[Overlay] hotkey connection ended: {}", e);
                            break;
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(grab)
    }

    /// Display name
    ///
    /// # Returns
    /// Display text
    pub fn display(&self) -> &str {
        &self.display
    }

    /// Releases the current combination and grabs `hotkey` instead
    ///
    /// # Arguments
    /// * `hotkey` - Hotkey
    ///
    /// # Returns
    /// Result<(), String>
    ///
    /// # Errors
    /// Err with the reason when it fails
    pub fn set(&self, hotkey: Hotkey) -> Result<(), String> {
        let keycode = hotkey.x_keycode().ok_or("key has no X11 key code")?;
        let mods = hotkey.x_modifiers();
        let mut current = self.current.lock().unwrap();
        if let Some((old_key, old_mods)) = current.take() {
            for extra in LOCK_VARIANTS {
                let _ = self.conn.ungrab_key(old_key, self.root, ModMask::from(old_mods | extra));
            }
        }
        for extra in LOCK_VARIANTS {
            self.conn
                .grab_key(true, self.root, ModMask::from(mods | extra), keycode, GrabMode::ASYNC, GrabMode::ASYNC)
                .map_err(|e| e.to_string())?
                .check()
                .map_err(|e| format!("grab failed (taken by another program?): {:?}", e))?;
        }
        self.conn.flush().map_err(|e| e.to_string())?;
        *current = Some((keycode, mods));
        Ok(())
    }
}

/// Inside an existing gamescope with several Xwayland servers (e.g. the gaming mode of a handheld: the launcher on server 0,
/// games and Fream on server 1): gamescope only composites an overlay window, `STEAM_OVERLAY` from server 0
/// (`root_ctx->focus.overlayWindow` in steamcompmgr.cpp), so the overlay must live there. gamescope sets
/// `GAMESCOPE_PID` and `GAMESCOPE_XWAYLAND_SERVER_ID` on the root of every server, the candidates are the running
/// Xwayland processes (gamescope's sockets are not necessarily in `/tmp/.X11-unix`, connecting to a socket without
/// a running server can block, and gamescope double-forks them, so they are no children of gamescope)
/// `own` itself when it is server 0 or nothing better is found
///
/// # Arguments
/// * `own` - &str
///
/// # Returns
/// String
pub fn gamescope_root_display(own: &str) -> String {
    let Some((pid, server)) = gamescope_server_of(own) else {
        return own.to_string();
    };
    if server == 0 {
        return own.to_string();
    }
    running_xwayland_displays()
        .into_iter()
        .filter(|d| d != own)
        .find(|d| gamescope_server_of(d) == Some((pid, 0)))
        .unwrap_or_else(|| own.to_string())
}

/// Helper Method: Displays, `:N` of the running Xwayland processes, those this user can see
///
/// # Returns
/// Vec<String>
fn running_xwayland_displays() -> Vec<String> {
    let mut out = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else { return out };
    for entry in procs.flatten() {
        let dir = entry.path();
        let Ok(comm) = std::fs::read_to_string(dir.join("comm")) else { continue };
        if comm.trim() != "Xwayland" {
            continue;
        }
        let Ok(cmdline) = std::fs::read(dir.join("cmdline")) else { continue };
        if let Some(display) = parse_xwayland_display(&cmdline) {
            out.push(display);
        }
    }
    out.sort();
    out
}

/// The display argument, `:N` of an Xwayland command line, NUL-separated
///
/// # Arguments
/// * `cmdline` - &[u8]
///
/// # Returns
/// Option<String>
pub(crate) fn parse_xwayland_display(cmdline: &[u8]) -> Option<String> {
    cmdline
        .split(|b| *b == 0)
        .filter_map(|a| std::str::from_utf8(a).ok())
        .find(|a| a.len() > 1 && a.starts_with(':') && a[1..].bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_string)
}

/// Helper Method: (`GAMESCOPE_PID`, `GAMESCOPE_XWAYLAND_SERVER_ID`) of an X display, if it is a gamescope Xwayland
///
/// # Arguments
/// * `display` - &str
///
/// # Returns
/// Option<(u32, u32)>
fn gamescope_server_of(display: &str) -> Option<(u32, u32)> {
    let (conn, screen) = x11rb::connect(Some(display)).ok()?;
    let root = conn.setup().roots[screen].root;
    let read = |name: &str| -> Option<u32> {
        let atom = conn.intern_atom(true, name.as_bytes()).ok()?.reply().ok()?.atom;
        if atom == 0 {
            return None;
        }
        let prop = conn.get_property(false, root, atom, AtomEnum::CARDINAL, 0, 1).ok()?.reply().ok()?;
        let value = prop.value32()?.next();
        value
    };
    Some((read("GAMESCOPE_PID")?, read("GAMESCOPE_XWAYLAND_SERVER_ID")?))
}
