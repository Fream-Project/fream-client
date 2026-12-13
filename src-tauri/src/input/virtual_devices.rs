//! Linux uinput devices on the host: virtual gamepads, the common XInput pad layout, a virtual keyboard/mouse per viewer, and
//! the grab of physical host controllers during Remote Play

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use crate::streaming::RemoteInputPayload;

// Linux /dev/uinput & evdev ioctl constants
pub(crate) const UI_SET_EVBIT: libc::c_ulong = 0x40045564;
pub(crate) const UI_SET_KEYBIT: libc::c_ulong = 0x40045565;
pub(crate) const UI_SET_RELBIT: libc::c_ulong = 0x40045566;
pub(crate) const UI_SET_ABSBIT: libc::c_ulong = 0x40045567;
pub(crate) const UI_DEV_SETUP: libc::c_ulong = 0x405c5503;
pub(crate) const UI_ABS_SETUP: libc::c_ulong = 0x401c5504;
pub(crate) const UI_DEV_CREATE: libc::c_ulong = 0x5501;
pub(crate) const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
/// `UI_GET_SYSNAME(64)`: name of the created device in `/sys/devices/virtual/input/`.
pub(crate) const UI_GET_SYSNAME_64: libc::c_ulong = 0x8040_552c;
pub(crate) const EVIOCGRAB: libc::c_ulong = 0x40044590;

pub(crate) const EV_SYN: u16 = 0x00;
pub(crate) const EV_KEY: u16 = 0x01;
pub(crate) const EV_REL: u16 = 0x02;
pub(crate) const EV_ABS: u16 = 0x03;
pub(crate) const SYN_REPORT: u16 = 0x00;
pub(crate) const BUS_USB: u16 = 0x03;

// Relative Mouse axes & buttons
pub(crate) const REL_X: u16 = 0x00;
pub(crate) const REL_Y: u16 = 0x01;
pub(crate) const REL_WHEEL: u16 = 0x08;

pub(crate) const BTN_LEFT: u16 = 0x110;
pub(crate) const BTN_RIGHT: u16 = 0x111;
pub(crate) const BTN_MIDDLE: u16 = 0x112;
pub(crate) const BTN_SIDE: u16 = 0x113;
pub(crate) const BTN_EXTRA: u16 = 0x114;

// Standard Linux Gamepad Button codes
// A
pub(crate) const BTN_SOUTH: u16 = 0x130;
// B
pub(crate) const BTN_EAST: u16 = 0x131;
// X
pub(crate) const BTN_NORTH: u16 = 0x133;
// Y
pub(crate) const BTN_WEST: u16 = 0x134;
// L1
pub(crate) const BTN_TL: u16 = 0x136;
// R1
pub(crate) const BTN_TR: u16 = 0x137;
// Back / Select
pub(crate) const BTN_SELECT: u16 = 0x13a;
// Start
pub(crate) const BTN_START: u16 = 0x13b;
// Guide / Home
pub(crate) const BTN_MODE: u16 = 0x13c;
// L3
pub(crate) const BTN_THUMBL: u16 = 0x13d;
// R3
pub(crate) const BTN_THUMBR: u16 = 0x13e;

// Standard Linux Gamepad Axis codes
pub(crate) const ABS_X: u16 = 0x00;
pub(crate) const ABS_Y: u16 = 0x01;
pub(crate) const ABS_Z: u16 = 0x02;
pub(crate) const ABS_RX: u16 = 0x03;
pub(crate) const ABS_RY: u16 = 0x04;
pub(crate) const ABS_RZ: u16 = 0x05;
pub(crate) const ABS_HAT0X: u16 = 0x10;
pub(crate) const ABS_HAT0Y: u16 = 0x11;

/// Kernel input_id
#[repr(C)]
pub(crate) struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

/// Kernel uinput_setup
#[repr(C)]
pub(crate) struct UinputSetup {
    id: InputId,
    name: [libc::c_char; 80],
    ff_effects_max: u32,
}

/// Kernel input_absinfo
#[repr(C)]
pub(crate) struct InputAbsinfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

/// Kernel uinput_abs_setup
#[repr(C)]
pub(crate) struct UinputAbsSetup {
    code: u16,
    absinfo: InputAbsinfo,
}

/// Kernel input_event
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct RawInputEvent {
    tv_sec: libc::time_t,
    tv_usec: libc::suseconds_t,
    type_: u16,
    code: u16,
    value: i32,
}

/// Pure Linux `/dev/uinput` Virtual Controller, `045e:028e` for XInput/Proton compatibility
/// Batches all changed button & axis events into a single kernel `write` syscall for sub-10µs latency
pub struct VirtualInputDevice {
    file: File,
    /// Kernel name of the device, `input123`, for diagnostics
    sysname: Option<String>,
    last_buttons: u32,
    last_axes: [i32; 8],
    initialized: bool,
}

impl VirtualInputDevice {
    /// Creates a virtual pad
    ///
    /// # Arguments
    /// * `label` - name of the device
    ///
    /// # Returns
    /// VirtualInputDevice
    ///
    /// # Errors
    /// Err when uinput fails
    pub fn create(label: &str) -> Result<Self, String> {
        ensure_uinput_accessible();

        let path = if Path::new("/dev/uinput").exists() {
            "/dev/uinput"
        } else {
            "/dev/input/uinput"
        };

        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| format!("Failed to open {}: {}", path, e))?;

        let fd = file.as_raw_fd();

        unsafe {
            libc::ioctl(fd, UI_SET_EVBIT, libc::c_int::from(EV_KEY));
            libc::ioctl(fd, UI_SET_EVBIT, libc::c_int::from(EV_SYN));
            libc::ioctl(fd, UI_SET_EVBIT, libc::c_int::from(EV_ABS));

            let btns = [
                BTN_SOUTH, BTN_EAST, BTN_NORTH, BTN_WEST, BTN_TL, BTN_TR,
                BTN_SELECT, BTN_START, BTN_MODE, BTN_THUMBL, BTN_THUMBR,
            ];
            for &b in &btns {
                libc::ioctl(fd, UI_SET_KEYBIT, libc::c_int::from(b));
            }

            let stick_axes = [ABS_X, ABS_Y, ABS_RX, ABS_RY];
            for &axis in &stick_axes {
                libc::ioctl(fd, UI_SET_ABSBIT, libc::c_int::from(axis));
                let abs_setup = UinputAbsSetup {
                    code: axis,
                    absinfo: InputAbsinfo {
                        value: 0,
                        minimum: -32768,
                        maximum: 32767,
                        fuzz: 8,
                        flat: 64,
                        resolution: 0,
                    },
                };
                libc::ioctl(fd, UI_ABS_SETUP, &abs_setup);
            }

            let trig_axes = [ABS_Z, ABS_RZ];
            for &axis in &trig_axes {
                libc::ioctl(fd, UI_SET_ABSBIT, libc::c_int::from(axis));
                let abs_setup = UinputAbsSetup {
                    code: axis,
                    absinfo: InputAbsinfo {
                        value: 0,
                        minimum: 0,
                        maximum: 255,
                        fuzz: 0,
                        flat: 0,
                        resolution: 0,
                    },
                };
                libc::ioctl(fd, UI_ABS_SETUP, &abs_setup);
            }

            let hat_axes = [ABS_HAT0X, ABS_HAT0Y];
            for &axis in &hat_axes {
                libc::ioctl(fd, UI_SET_ABSBIT, libc::c_int::from(axis));
                let abs_setup = UinputAbsSetup {
                    code: axis,
                    absinfo: InputAbsinfo {
                        value: 0,
                        minimum: -1,
                        maximum: 1,
                        fuzz: 0,
                        flat: 0,
                        resolution: 0,
                    },
                };
                libc::ioctl(fd, UI_ABS_SETUP, &abs_setup);
            }

            let mut setup = UinputSetup {
                id: InputId {
                    bustype: BUS_USB,
                    vendor: 0x045e,
                    product: 0x028e,
                    version: 0x0110,
                },
                name: [0; 80],
                ff_effects_max: 0,
            };

            let short_label = &label[..label.len().min(10)];
            let dev_name = format!("Microsoft X-Box 360 pad ({})", short_label);
            for (i, b) in dev_name.bytes().enumerate() {
                if i < 79 {
                    setup.name[i] = b as libc::c_char;
                }
            }

            if libc::ioctl(fd, UI_DEV_SETUP, &setup) < 0 {
                return Err("UI_DEV_SETUP ioctl failed".to_string());
            }
            if libc::ioctl(fd, UI_DEV_CREATE) < 0 {
                return Err("UI_DEV_CREATE ioctl failed".to_string());
            }
        }

        Ok(Self {
            sysname: device_sysname(file.as_raw_fd()),
            file,
            last_buttons: 0,
            last_axes: [0; 8],
            initialized: false,
        })
    }

    /// Writes a pad state as events
    ///
    /// # Arguments
    /// * `input` - pad state
    pub fn apply_input(&mut self, input: &RemoteInputPayload) {
        let btns = input.buttons;

        let btn_map: [(u32, u16); 11] = [
            // A
            (0, BTN_SOUTH),
            // B
            (1, BTN_EAST),
            // X
            (2, BTN_NORTH),
            // Y
            (3, BTN_WEST),
            // L1
            (4, BTN_TL),
            // R1
            (5, BTN_TR),
            // Back / Select
            (8, BTN_SELECT),
            // Start
            (9, BTN_START),
            // L3
            (10, BTN_THUMBL),
            // R3
            (11, BTN_THUMBR),
            // Guide / Home
            (16, BTN_MODE),
        ];

        let dpad_up = ((btns >> 12) & 1) != 0;
        let dpad_down = ((btns >> 13) & 1) != 0;
        let dpad_left = ((btns >> 14) & 1) != 0;
        let dpad_right = ((btns >> 15) & 1) != 0;
        let hat_x = if dpad_left && !dpad_right {
            -1
        } else if dpad_right && !dpad_left {
            1
        } else {
            0
        };
        let hat_y = if dpad_up && !dpad_down {
            -1
        } else if dpad_down && !dpad_up {
            1
        } else {
            0
        };

        let scale_axis = |v: f32| -> i32 { (v.clamp(-1.0, 1.0) * 32767.0) as i32 };
        let new_axes: [(u16, i32); 8] = [
            (ABS_X, scale_axis(input.lx)),
            (ABS_Y, scale_axis(input.ly)),
            (ABS_RX, scale_axis(input.rx)),
            (ABS_RY, scale_axis(input.ry)),
            (ABS_Z, (input.lt.clamp(0.0, 1.0) * 255.0) as i32),
            (ABS_RZ, (input.rt.clamp(0.0, 1.0) * 255.0) as i32),
            (ABS_HAT0X, hat_x),
            (ABS_HAT0Y, hat_y),
        ];

        let mut batch = [RawInputEvent {
            tv_sec: 0,
            tv_usec: 0,
            type_: 0,
            code: 0,
            value: 0,
        }; 20];
        let mut count = 0usize;

        for (bit, linux_btn) in btn_map {
            let pressed = ((btns >> bit) & 1) != 0;
            let was_pressed = ((self.last_buttons >> bit) & 1) != 0;
            if !self.initialized || pressed != was_pressed {
                batch[count] = RawInputEvent {
                    tv_sec: 0,
                    tv_usec: 0,
                    type_: EV_KEY,
                    code: linux_btn,
                    value: if pressed { 1 } else { 0 },
                };
                count += 1;
            }
        }

        for (i, &(axis_code, val)) in new_axes.iter().enumerate() {
            if !self.initialized || self.last_axes[i] != val {
                self.last_axes[i] = val;
                batch[count] = RawInputEvent {
                    tv_sec: 0,
                    tv_usec: 0,
                    type_: EV_ABS,
                    code: axis_code,
                    value: val,
                };
                count += 1;
            }
        }

        self.last_buttons = btns;
        self.initialized = true;

        if count > 0 {
            batch[count] = RawInputEvent {
                tv_sec: 0,
                tv_usec: 0,
                type_: EV_SYN,
                code: SYN_REPORT,
                value: 0,
            };
            count += 1;

            let bytes = unsafe {
                std::slice::from_raw_parts(
                    batch.as_ptr() as *const u8,
                    count * std::mem::size_of::<RawInputEvent>(),
                )
            };
            if self.file.write_all(bytes).is_err() {
                crate::streaming::input_diag::count("host.pad_write_failed");
            }
        }
    }

    /// Directly forwards raw kernel input events, e.g. from a grabbed physical host controller into this virtual pad
    ///
    /// # Arguments
    /// * `raw_bytes` - &[u8]
    pub fn write_raw_bytes(&mut self, raw_bytes: &[u8]) {
        let _ = self.file.write_all(raw_bytes);
    }
}

impl Drop for VirtualInputDevice {
    /// Destroys the virtual pad
    fn drop(&mut self) {
        unsafe {
            let _ = libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY);
        }
    }
}

/// Pure Linux `/dev/uinput` Virtual Keyboard & Relative Mouse device
/// Used for Remote Play and Multiplayer Keyboard/Mouse sharing
pub struct VirtualKbmDevice {
    file: File,
    pressed_keys: HashSet<u16>,
    last_mouse_buttons: u8,
}

impl VirtualKbmDevice {
    /// Creates a virtual keyboard and mouse
    ///
    /// # Arguments
    /// * `label` - name of the device
    ///
    /// # Returns
    /// VirtualKbmDevice
    ///
    /// # Errors
    /// Err when uinput fails
    pub fn create(label: &str) -> Result<Self, String> {
        ensure_uinput_accessible();

        let path = if Path::new("/dev/uinput").exists() {
            "/dev/uinput"
        } else {
            "/dev/input/uinput"
        };

        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| format!("Failed to open {}: {}", path, e))?;

        let fd = file.as_raw_fd();

        unsafe {
            libc::ioctl(fd, UI_SET_EVBIT, libc::c_int::from(EV_KEY));
            libc::ioctl(fd, UI_SET_EVBIT, libc::c_int::from(EV_REL));
            libc::ioctl(fd, UI_SET_EVBIT, libc::c_int::from(EV_SYN));

            // Enable all standard keyboard scancodes, KEY_ESC=1 .. KEY_MICMUTE=248
            for keycode in 1u16..=248u16 {
                libc::ioctl(fd, UI_SET_KEYBIT, libc::c_int::from(keycode));
            }

            // Enable mouse buttons
            for &btn in &[BTN_LEFT, BTN_RIGHT, BTN_MIDDLE, BTN_SIDE, BTN_EXTRA] {
                libc::ioctl(fd, UI_SET_KEYBIT, libc::c_int::from(btn));
            }

            // Enable relative mouse axes
            for &rel in &[REL_X, REL_Y, REL_WHEEL] {
                libc::ioctl(fd, UI_SET_RELBIT, libc::c_int::from(rel));
            }

            let mut setup = UinputSetup {
                id: InputId {
                    bustype: BUS_USB,
                    vendor: 0x1d6b,
                    product: 0x0104,
                    version: 0x0100,
                },
                name: [0; 80],
                ff_effects_max: 0,
            };

            let short_label = &label[..label.len().min(10)];
            let dev_name = format!("Fream Virtual Keyboard & Mouse ({})", short_label);
            for (i, b) in dev_name.bytes().enumerate() {
                if i < 79 {
                    setup.name[i] = b as libc::c_char;
                }
            }

            if libc::ioctl(fd, UI_DEV_SETUP, &setup) < 0 {
                return Err("UI_DEV_SETUP (KBM) ioctl failed".to_string());
            }
            if libc::ioctl(fd, UI_DEV_CREATE) < 0 {
                return Err("UI_DEV_CREATE (KBM) ioctl failed".to_string());
            }
        }

        Ok(Self {
            file,
            pressed_keys: HashSet::new(),
            last_mouse_buttons: 0,
        })
    }

    /// Writes keys and mouse as events
    ///
    /// # Arguments
    /// * `active_keycodes` - pressed keys
    /// * `mouse_dx` - x move
    /// * `mouse_dy` - y move
    /// * `mouse_wheel` - wheel steps
    /// * `mouse_buttons` - button bits
    /// * `allow_mouse` - mouse allowed
    pub fn apply_kbm_state(
        &mut self,
        active_keycodes: &[u16],
        mouse_dx: i32,
        mouse_dy: i32,
        mouse_wheel: i32,
        mouse_buttons: u8,
        allow_mouse: bool,
    ) {
        let mut events: Vec<RawInputEvent> = Vec::with_capacity(24);
        let new_set: HashSet<u16> = active_keycodes.iter().copied().collect();

        // 1. Released keys
        for &old_k in &self.pressed_keys {
            if !new_set.contains(&old_k) {
                events.push(RawInputEvent {
                    tv_sec: 0,
                    tv_usec: 0,
                    type_: EV_KEY,
                    code: old_k,
                    value: 0,
                });
            }
        }

        // 2. Newly pressed keys
        for &new_k in &new_set {
            if !self.pressed_keys.contains(&new_k) {
                events.push(RawInputEvent {
                    tv_sec: 0,
                    tv_usec: 0,
                    type_: EV_KEY,
                    code: new_k,
                    value: 1,
                });
            }
        }
        self.pressed_keys = new_set;

        // 3. Mouse buttons & relative movement
        if allow_mouse {
            let mouse_btn_map: [(u8, u16); 5] = [
                (0, BTN_LEFT),
                (1, BTN_RIGHT),
                (2, BTN_MIDDLE),
                (3, BTN_SIDE),
                (4, BTN_EXTRA),
            ];

            for (bit, btn_code) in mouse_btn_map {
                let pressed = ((mouse_buttons >> bit) & 1) != 0;
                let was_pressed = ((self.last_mouse_buttons >> bit) & 1) != 0;
                if pressed != was_pressed {
                    events.push(RawInputEvent {
                        tv_sec: 0,
                        tv_usec: 0,
                        type_: EV_KEY,
                        code: btn_code,
                        value: if pressed { 1 } else { 0 },
                    });
                }
            }
            self.last_mouse_buttons = mouse_buttons;

            if mouse_dx != 0 {
                events.push(RawInputEvent {
                    tv_sec: 0,
                    tv_usec: 0,
                    type_: EV_REL,
                    code: REL_X,
                    value: mouse_dx,
                });
            }
            if mouse_dy != 0 {
                events.push(RawInputEvent {
                    tv_sec: 0,
                    tv_usec: 0,
                    type_: EV_REL,
                    code: REL_Y,
                    value: mouse_dy,
                });
            }
            if mouse_wheel != 0 {
                events.push(RawInputEvent {
                    tv_sec: 0,
                    tv_usec: 0,
                    type_: EV_REL,
                    code: REL_WHEEL,
                    value: mouse_wheel,
                });
            }
        }

        if !events.is_empty() {
            events.push(RawInputEvent {
                tv_sec: 0,
                tv_usec: 0,
                type_: EV_SYN,
                code: SYN_REPORT,
                value: 0,
            });

            let bytes = unsafe {
                std::slice::from_raw_parts(
                    events.as_ptr() as *const u8,
                    events.len() * std::mem::size_of::<RawInputEvent>(),
                )
            };
            let _ = self.file.write_all(bytes);
        }
    }
}

impl Drop for VirtualKbmDevice {
    /// Releases keys and destroys the device
    fn drop(&mut self) {
        unsafe {
            let _ = libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY);
        }
    }
}

/// Maps standard W3C DOM `KeyboardEvent.code` strings to Linux `<linux/input-event-codes.h>` keycodes
///
/// # Arguments
/// * `code` - &str
///
/// # Returns
/// Option<u16>
pub fn dom_code_to_linux_key(code: &str) -> Option<u16> {
    match code {
        "Escape" => Some(1),
        "Digit1" => Some(2),
        "Digit2" => Some(3),
        "Digit3" => Some(4),
        "Digit4" => Some(5),
        "Digit5" => Some(6),
        "Digit6" => Some(7),
        "Digit7" => Some(8),
        "Digit8" => Some(9),
        "Digit9" => Some(10),
        "Digit0" => Some(11),
        "Minus" => Some(12),
        "Equal" => Some(13),
        "Backspace" => Some(14),
        "Tab" => Some(15),
        "KeyQ" => Some(16),
        "KeyW" => Some(17),
        "KeyE" => Some(18),
        "KeyR" => Some(19),
        "KeyT" => Some(20),
        "KeyY" => Some(21),
        "KeyU" => Some(22),
        "KeyI" => Some(23),
        "KeyO" => Some(24),
        "KeyP" => Some(25),
        "BracketLeft" => Some(26),
        "BracketRight" => Some(27),
        "Enter" => Some(28),
        "ControlLeft" => Some(29),
        "KeyA" => Some(30),
        "KeyS" => Some(31),
        "KeyD" => Some(32),
        "KeyF" => Some(33),
        "KeyG" => Some(34),
        "KeyH" => Some(35),
        "KeyJ" => Some(36),
        "KeyK" => Some(37),
        "KeyL" => Some(38),
        "Semicolon" => Some(39),
        "Quote" => Some(40),
        "Backquote" => Some(41),
        "ShiftLeft" => Some(42),
        "Backslash" => Some(43),
        "KeyZ" => Some(44),
        "KeyX" => Some(45),
        "KeyC" => Some(46),
        "KeyV" => Some(47),
        "KeyB" => Some(48),
        "KeyN" => Some(49),
        "KeyM" => Some(50),
        "Comma" => Some(51),
        "Period" => Some(52),
        "Slash" => Some(53),
        "ShiftRight" => Some(54),
        "NumpadMultiply" => Some(55),
        "AltLeft" => Some(56),
        "Space" => Some(57),
        "CapsLock" => Some(58),
        "F1" => Some(59),
        "F2" => Some(60),
        "F3" => Some(61),
        "F4" => Some(62),
        "F5" => Some(63),
        "F6" => Some(64),
        "F7" => Some(65),
        "F8" => Some(66),
        "F9" => Some(67),
        "F10" => Some(68),
        "NumLock" => Some(69),
        "ScrollLock" => Some(70),
        "Numpad7" => Some(71),
        "Numpad8" => Some(72),
        "Numpad9" => Some(73),
        "NumpadSubtract" => Some(74),
        "Numpad4" => Some(75),
        "Numpad5" => Some(76),
        "Numpad6" => Some(77),
        "NumpadAdd" => Some(78),
        "Numpad1" => Some(79),
        "Numpad2" => Some(80),
        "Numpad3" => Some(81),
        "Numpad0" => Some(82),
        "NumpadDecimal" => Some(83),
        "F11" => Some(87),
        "F12" => Some(88),
        "NumpadEnter" => Some(96),
        "ControlRight" => Some(97),
        "NumpadDivide" => Some(98),
        "AltRight" => Some(100),
        "Home" => Some(102),
        "ArrowUp" => Some(103),
        "PageUp" => Some(104),
        "ArrowLeft" => Some(105),
        "ArrowRight" => Some(106),
        "End" => Some(107),
        "ArrowDown" => Some(108),
        "PageDown" => Some(109),
        "Insert" => Some(110),
        "Delete" => Some(111),
        "MetaLeft" => Some(125),
        "MetaRight" => Some(126),
        _ => None,
    }
}

/// Helper Method: `/dev/input/eventN` of the uinput device `sysname`, `input123`
///
/// # Arguments
/// * `sysname` - &str
///
/// # Returns
/// Option<PathBuf>
fn event_node_of(sysname: &str) -> Option<PathBuf> {
    std::fs::read_dir(Path::new("/sys/devices/virtual/input").join(sysname))
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .find(|n| n.starts_with("event"))
        .map(|n| Path::new("/dev/input").join(n))
}

/// Helper Method: Sysfs name of a uinput device
///
/// # Arguments
/// * `fd` - device file
///
/// # Returns
/// Name, None if it fails
fn device_sysname(fd: i32) -> Option<String> {
    let mut buf = [0u8; 64];
    let r = unsafe { libc::ioctl(fd, UI_GET_SYSNAME_64, buf.as_mut_ptr()) };
    if r < 0 {
        return None;
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    std::str::from_utf8(&buf[..end]).ok().filter(|s| !s.is_empty()).map(str::to_string)
}

/// Remote Play diagnostics: logs which processes open controller `label`, once udev created its node
///
/// # Arguments
/// * `label` - &str
/// * `dev` - &VirtualInputDevice
pub fn watch_pad_readers(label: &str, dev: &VirtualInputDevice) {
    let Some(sysname) = dev.sysname.clone() else { return };
    let label = label.to_string();
    std::thread::spawn(move || {
        // udev needs a moment for /dev/input/eventN
        for _ in 0..20 {
            if let Some(node) = event_node_of(&sysname).filter(|n| n.exists()) {
                crate::streaming::input_diag::watch_pad_readers(label, node);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
}

/// Player-1 Guarantee:
/// Grabs physical host gamepads via `EVIOCGRAB`, temporarily cloaks their `/dev/input/event*` & `/dev/input/js*`
/// device nodes so newly started games only see Fream's virtual Player-1 controller, and forwards physical
/// controller events directly into the virtual Player-1 controller!
pub struct HostControllerGrabber {
    stop_flag: Arc<AtomicBool>,
    grabbed_files: Vec<File>,
    cloaked_paths: Vec<(PathBuf, u32)>,
}

/// Creates the Player-1 virtual controller `key` if it does not exist yet
///
/// # Arguments
/// * `virtual_devices` - &Mutex<HashMap<String, VirtualInputDevice>>
/// * `key` - &str
pub fn ensure_player1_pad(virtual_devices: &Mutex<HashMap<String, VirtualInputDevice>>, key: &str) {
    if let Ok(mut devs) = virtual_devices.lock() {
        if !devs.contains_key(key) {
            match VirtualInputDevice::create("player1") {
                Ok(dev) => {
                    rp_log!("[RP-INPUT] created Player-1 virtual controller ({})", key);
                    watch_pad_readers("player1", &dev);
                    devs.insert(key.to_string(), dev);
                }
                Err(e) => rp_log!("[RP-INPUT] FAILED to create Player-1 virtual controller: {}", e),
            }
        }
    }
}

impl HostControllerGrabber {
    /// Screen sharing in a call: physical host pads are grabbed and forwarded into the Player-1 pad
    ///
    /// # Arguments
    /// * `virtual_devices` - Arc<Mutex<HashMap<String, VirtualInputDevice>>>
    /// * `primary_key` - String
    ///
    /// # Returns
    /// Self
    pub fn activate(virtual_devices: Arc<Mutex<HashMap<String, VirtualInputDevice>>>, primary_key: String) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let mut grabbed_files = Vec::new();
        let mut cloaked_paths = Vec::new();

        // Ensure Player-1 virtual controller is created FIRST before cloaking physical pads
        ensure_player1_pad(&virtual_devices, &primary_key);

        if let Ok(entries) = std::fs::read_dir("/sys/class/input") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.starts_with("event") {
                    continue;
                }
                let sys_path = entry.path();
                // Skip virtual / uinput devices, our own Fream controllers!
                if let Ok(canon) = std::fs::canonicalize(&sys_path) {
                    if canon.to_string_lossy().contains("/virtual/") {
                        continue;
                    }
                }
                let dev_name = std::fs::read_to_string(sys_path.join("device/name"))
                    .unwrap_or_default();
                if dev_name.contains("Microsoft X-Box 360 pad (")
                    || dev_name.contains("Fream Virtual")
                {
                    continue;
                }

                // Check if this physical input device has Gamepad capabilities, BTN_SOUTH = 0x130
                let key_caps = std::fs::read_to_string(sys_path.join("device/capabilities/key"))
                    .unwrap_or_default();
                if !has_gamepad_btn_south(&key_caps) {
                    continue;
                }

                let dev_node = PathBuf::from(format!("/dev/input/{}", name));
                if let Ok(file) = OpenOptions::new().read(true).open(&dev_node) {
                    let fd = file.as_raw_fd();
                    let grabbed = unsafe { libc::ioctl(fd, EVIOCGRAB, 1 as libc::c_int) == 0 };
                    if grabbed {
                        // Record original permissions and cloak node so games skip it during enumeration
                        if let Ok(meta) = std::fs::metadata(&dev_node) {
                            let orig_mode = meta.permissions().mode();
                            if std::fs::set_permissions(
                                &dev_node,
                                std::fs::Permissions::from_mode(0o000),
                            )
                                .is_ok()
                            {
                                cloaked_paths.push((dev_node.clone(), orig_mode));
                            }
                        }

                        // Also cloak corresponding /dev/input/js* node if present
                        if let Ok(dev_dir) = std::fs::read_dir(sys_path.join("device")) {
                            for sub in dev_dir.flatten() {
                                let sub_name = sub.file_name().to_string_lossy().to_string();
                                if sub_name.starts_with("js") {
                                    let js_node = PathBuf::from(format!("/dev/input/{}", sub_name));
                                    if let Ok(meta) = std::fs::metadata(&js_node) {
                                        let orig_mode = meta.permissions().mode();
                                        if std::fs::set_permissions(
                                            &js_node,
                                            std::fs::Permissions::from_mode(0o000),
                                        )
                                            .is_ok()
                                        {
                                            cloaked_paths.push((js_node, orig_mode));
                                        }
                                    }
                                }
                            }
                        }

                        // Spawn forwarding thread so physical host pad also controls Player 1!
                        if let Ok(mut reader_file) = file.try_clone() {
                            let stop_clone = stop_flag.clone();
                            let vdevs_clone = virtual_devices.clone();
                            let pkey_clone = primary_key.clone();
                            std::thread::spawn(move || {
                                let mut buf = [0u8; std::mem::size_of::<RawInputEvent>() * 16];
                                while !stop_clone.load(Ordering::Relaxed) {
                                    match reader_file.read(&mut buf) {
                                        Ok(n) if n > 0 => {
                                            if let Ok(mut devs) = vdevs_clone.lock() {
                                                if let Some(p1) = devs.get_mut(&pkey_clone) {
                                                    p1.write_raw_bytes(&buf[..n]);
                                                }
                                            }
                                        }
                                        _ => break,
                                    }
                                }
                            });
                        }

                        grabbed_files.push(file);
                    }
                }
            }
        }

        Self {
            stop_flag,
            grabbed_files,
            cloaked_paths,
        }
    }
}

impl Drop for HostControllerGrabber {
    /// Stops grabbing and releases the pads
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        for (path, orig_mode) in self.cloaked_paths.drain(..) {
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(orig_mode));
        }
        for file in self.grabbed_files.drain(..) {
            unsafe {
                let _ = libc::ioctl(file.as_raw_fd(), EVIOCGRAB, 0 as libc::c_int);
            }
        }
    }
}

/// Checks if `/sys/class/input/eventX/device/capabilities/key` contains `BTN_SOUTH`, `0x130` = bit 304
///
/// # Arguments
/// * `caps_hex_line` - &str
///
/// # Returns
/// bool
pub(crate) fn has_gamepad_btn_south(caps_hex_line: &str) -> bool {
    let words: Vec<&str> = caps_hex_line.split_whitespace().collect();
    if words.is_empty() {
        return false;
    }
    // Words are printed MSB-first in 64-bit chunks on 64-bit Linux kernels, bit 304 is in word index 4 from right, bit 48
    let total = words.len();
    // 4
    let idx_from_right = 304 / 64;
    // 48
    let bit_in_word = 304 % 64;
    if total > idx_from_right {
        if let Ok(val) = u64::from_str_radix(words[total - 1 - idx_from_right], 16) {
            if ((val >> bit_in_word) & 1) != 0 {
                return true;
            }
        }
    }
    false
}

/// Makes /dev/uinput writable with pkexec if needed
pub(crate) fn ensure_uinput_accessible() {
    let uinput_path = if Path::new("/dev/uinput").exists() {
        "/dev/uinput"
    } else {
        "/dev/input/uinput"
    };

    if OpenOptions::new().read(true).write(true).open(uinput_path).is_ok() {
        return;
    }

    let _ = crate::system::host_env::command("pkexec")
        .args([
            "sh",
            "-c",
            "modprobe uinput 2>/dev/null || true; chmod 0666 /dev/uinput /dev/input/uinput 2>/dev/null || true",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
#[path = "../../tests/input/virtual_devices_test.rs"]
mod tests;
