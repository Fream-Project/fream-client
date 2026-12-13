//! Remote Play host: keyboard & mouse of the viewer go straight into the game's headless gamescope via
//! libei, gamescope's emulated-input socket `$XDG_RUNTIME_DIR/<display>-ei`
//!
//! Unlike a uinput device this is exclusive: the events only exist inside that gamescope (its focused game
//! window), the host's desktop never sees them, and the host's own keyboard/mouse never reach the headless
//! game, measured on the PC, gamescope 3.16, 2026-11-11: keys, relative motion and buttons arrive in an X11
//! window inside a headless gamescope

use reis::ei;
use reis::event::{Connection, Device, DeviceCapability, EiEvent};
use std::collections::HashSet;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BTN_LEFT: u32 = 0x110;
/// Viewer mouse button bits -> evdev button codes, left, right, middle, side, extra
const MOUSE_BUTTONS: [(u8, u32); 5] = [(0, BTN_LEFT), (1, 0x111), (2, 0x112), (3, 0x113), (4, 0x114)];

/// EI connection and its devices
#[derive(Default)]
struct Shared {
    connection: Option<Connection>,
    /// Resumed devices we are emulating on
    devices: Vec<Device>,
}

/// Keys and buttons held down
#[derive(Default)]
struct Pressed {
    keys: HashSet<u16>,
    buttons: u8,
}

/// An emulated-input connection to one gamescope, dropping it closes the connection, gamescope then releases every
/// key/button that is still held
pub struct EiInjector {
    socket: PathBuf,
    /// gamescope's output size, absolute positions are given relative to it
    size: (u32, u32),
    /// Second handle of the socket: shutting it down ends the event thread
    stream: UnixStream,
    shared: Arc<Mutex<Shared>>,
    pressed: Mutex<Pressed>,
}

impl EiInjector {
    /// Connects to `socket`, gamescope of output `size` and waits, up to 3 s until gamescope offers a
    /// keyboard/pointer device. Blocking, call from `spawn_blocking`.
    ///
    /// # Arguments
    /// * `socket` - &Path
    /// * `size` - (u32, u32)
    ///
    /// # Returns
    /// Result<Self, String>
    ///
    /// # Errors
    /// Err with the reason when it fails
    pub fn connect(socket: &Path, size: (u32, u32)) -> Result<Self, String> {
        let stream = UnixStream::connect(socket).map_err(|e| format!("connect {}: {}", socket.display(), e))?;
        let control = stream.try_clone().map_err(|e| e.to_string())?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let thread_shared = shared.clone();
        std::thread::Builder::new()
            .name("rp-ei".into())
            .spawn(move || event_loop(stream, thread_shared, ready_tx))
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => {
                let _ = control.shutdown(std::net::Shutdown::Both);
                return Err("gamescope offered no input device within 3 s".to_string());
            }
        }
        Ok(Self { socket: socket.to_path_buf(), size, stream: control, shared, pressed: Mutex::new(Pressed::default()) })
    }

    /// Socket the EI server listens on
    ///
    /// # Returns
    /// Path
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Moves the cursor to, `nx`, `ny` = position in the picture, 0..1 each, viewer shows its own cursor
    ///
    /// # Arguments
    /// * `nx` - f32
    /// * `ny` - f32
    pub fn move_absolute(&self, nx: f32, ny: f32) {
        let shared = self.shared.lock().unwrap();
        let Some(connection) = shared.connection.as_ref() else { return };
        let x = nx.clamp(0.0, 1.0) * (self.size.0.saturating_sub(1)) as f32;
        let y = ny.clamp(0.0, 1.0) * (self.size.1.saturating_sub(1)) as f32;
        let mut sent = false;
        for device in &shared.devices {
            if let Some(abs) = device.interface::<ei::PointerAbsolute>() {
                abs.motion_absolute(x, y);
                device.device().frame(connection.serial(), timestamp_us());
                sent = true;
            }
        }
        if sent {
            let _ = connection.flush();
        }
    }

    /// Applies the viewer's full keyboard/mouse state, same semantics as the uinput keyboard/mouse: `keycodes` = all
    /// keys held now, `dx/dy/wheel` = relative deltas, `mouse_buttons` = bit mask
    ///
    /// # Arguments
    /// * `keycodes` - &[u16]
    /// * `dx` - i32
    /// * `dy` - i32
    /// * `wheel` - i32
    /// * `mouse_buttons` - u8
    /// * `allow_mouse` - bool
    pub fn apply_kbm_state(&self, keycodes: &[u16], dx: i32, dy: i32, wheel: i32, mouse_buttons: u8, allow_mouse: bool) {
        let shared = self.shared.lock().unwrap();
        let Some(connection) = shared.connection.as_ref() else {
            crate::streaming::input_diag::count("host.ei_drop_disconnected");
            return;
        };
        if !keycodes.is_empty() && !shared.devices.iter().any(|d| d.interface::<ei::Keyboard>().is_some()) {
            crate::streaming::input_diag::count("host.ei_drop_no_keyboard_device");
        }
        let mut pressed = self.pressed.lock().unwrap();
        let now = timestamp_us();
        let serial = connection.serial();
        let new_keys: HashSet<u16> = keycodes.iter().copied().collect();
        let mut sent = false;
        for device in &shared.devices {
            let mut any = false;
            if let Some(kbd) = device.interface::<ei::Keyboard>() {
                for k in pressed.keys.difference(&new_keys) {
                    kbd.key(*k as u32, ei::keyboard::KeyState::Released);
                    any = true;
                }
                for k in new_keys.difference(&pressed.keys) {
                    kbd.key(*k as u32, ei::keyboard::KeyState::Press);
                    any = true;
                }
            }
            if allow_mouse {
                if let Some(btn) = device.interface::<ei::Button>() {
                    for (bit, code) in MOUSE_BUTTONS {
                        let now_down = (mouse_buttons >> bit) & 1 != 0;
                        let was_down = (pressed.buttons >> bit) & 1 != 0;
                        if now_down != was_down {
                            let state = if now_down { ei::button::ButtonState::Press } else { ei::button::ButtonState::Released };
                            btn.button(code, state);
                            any = true;
                        }
                    }
                }
                if dx != 0 || dy != 0 {
                    if let Some(ptr) = device.interface::<ei::Pointer>() {
                        ptr.motion_relative(dx as f32, dy as f32);
                        any = true;
                    }
                }
                if wheel != 0 {
                    if let Some(scroll) = device.interface::<ei::Scroll>() {
                        // evdev REL_WHEEL > 0 = up, ei: positive y = down, 120 per detent
                        scroll.scroll_discrete(0, -wheel * 120);
                        any = true;
                    }
                }
            }
            if any {
                device.device().frame(serial, now);
                sent = true;
            }
        }
        pressed.keys = new_keys;
        if allow_mouse {
            pressed.buttons = mouse_buttons;
        }
        if sent {
            crate::streaming::input_diag::count("host.ei_frames_sent");
            if connection.flush().is_err() {
                crate::streaming::input_diag::count("host.ei_flush_failed");
            }
        }
    }
}

impl Drop for EiInjector {
    /// Stops the server
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// Helper Method: Monotonic time
///
/// # Returns
/// Microseconds
fn timestamp_us() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0)
}

/// Helper Method: Handshake + event loop, the event iterator is not `Send`, so everything lives on this thread
///
/// # Arguments
/// * `stream` - UnixStream
/// * `shared` - Arc<Mutex<Shared>>
/// * `ready` - std::sync::mpsc::Sender<Result<(), String>>
fn event_loop(stream: UnixStream, shared: Arc<Mutex<Shared>>, ready: std::sync::mpsc::Sender<Result<(), String>>) {
    let context = match ei::Context::new(stream) {
        Ok(c) => c,
        Err(e) => {
            let _ = ready.send(Err(e.to_string()));
            return;
        }
    };
    let (connection, events) = match context.handshake_blocking("Fream Remote Play", ei::handshake::ContextType::Sender) {
        Ok(r) => r,
        Err(e) => {
            let _ = ready.send(Err(format!("libei handshake: {:?}", e)));
            return;
        }
    };
    shared.lock().unwrap().connection = Some(connection.clone());
    let mut ready = Some(ready);
    let mut sequence = 0u32;
    for event in events {
        let event = match event {
            Ok(e) => e,
            Err(e) => {
                rp_log!("[RP-INPUT] libei: connection error {:?}", e);
                break;
            }
        };
        match event {
            EiEvent::SeatAdded(s) => {
                s.seat.bind_capabilities(
                    DeviceCapability::Keyboard
                        | DeviceCapability::Pointer
                        | DeviceCapability::PointerAbsolute
                        | DeviceCapability::Button
                        | DeviceCapability::Scroll,
                );
                let _ = connection.flush();
            }
            EiEvent::DeviceResumed(d) => {
                sequence += 1;
                d.device.device().start_emulating(connection.serial(), sequence);
                let _ = connection.flush();
                rp_log!(
                    "[RP-INPUT] libei: emulating on '{}' (keyboard={}, pointer={}, button={}, scroll={})",
                    d.device.name().unwrap_or("?"),
                    d.device.has_capability(DeviceCapability::Keyboard),
                    d.device.has_capability(DeviceCapability::Pointer),
                    d.device.has_capability(DeviceCapability::Button),
                    d.device.has_capability(DeviceCapability::Scroll)
                );
                let mut sh = shared.lock().unwrap();
                sh.devices.retain(|x| x != &d.device);
                sh.devices.push(d.device.clone());
                drop(sh);
                if let Some(tx) = ready.take() {
                    let _ = tx.send(Ok(()));
                }
            }
            EiEvent::DevicePaused(d) => {
                rp_log!("[RP-INPUT] libei: gamescope paused device '{}'", d.device.name().unwrap_or("?"));
                shared.lock().unwrap().devices.retain(|x| x != &d.device);
            }
            EiEvent::DeviceRemoved(d) => {
                rp_log!("[RP-INPUT] libei: gamescope removed device '{}'", d.device.name().unwrap_or("?"));
                shared.lock().unwrap().devices.retain(|x| x != &d.device);
            }
            EiEvent::Disconnected(d) => {
                rp_log!("[RP-INPUT] libei: gamescope closed the input connection ({:?})", d.reason);
                break;
            }
            _ => {}
        }
    }
    let mut sh = shared.lock().unwrap();
    sh.devices.clear();
    sh.connection = None;
}

#[cfg(test)]
#[path = "../../tests/input/ei_injector_test.rs"]
mod tests;
