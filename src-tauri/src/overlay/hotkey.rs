//! The key combination that opens / closes the overlay, setting "Overlay key", default Shift+Tab
//!
//! Stored by the UI as text: modifiers and the physical key, DOM `KeyboardEvent.code`, joined with `+`,
//! e.g. `Shift+Tab`, `Ctrl+Shift+KeyO`, `F12`. A physical key, so it does not depend on the keyboard layout
//! The client hands it to the overlay process at start, `HOTKEY_ENV`, changes later arrive through the
//! overlay page, `overlay_apply_hotkey` and are grabbed again at once

use crate::input::virtual_devices::dom_code_to_linux_key;

pub const HOTKEY_ENV: &str = "FREAM_OVERLAY_HOTKEY";
pub const DEFAULT_HOTKEY: &str = "Shift+Tab";

/// Key combination of the overlay
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_key: bool,
    /// Linux evdev key code
    pub evdev: u16,
}

impl Hotkey {
    /// `Ctrl+Shift+KeyO` -> modifiers + key, `None` for an unknown key or modifier
    ///
    /// # Arguments
    /// * `spec` - &str
    ///
    /// # Returns
    /// Option<Self>
    pub fn parse(spec: &str) -> Option<Self> {
        let mut parts: Vec<&str> = spec.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
        let code = parts.pop()?;
        let mut key = Hotkey { ctrl: false, shift: false, alt: false, super_key: false, evdev: dom_code_to_linux_key(code)? };
        for m in parts {
            match m {
                "Ctrl" => key.ctrl = true,
                "Shift" => key.shift = true,
                "Alt" => key.alt = true,
                "Super" => key.super_key = true,
                _ => return None,
            }
        }
        Some(key)
    }

    /// X11 key code, evdev + 8 under Xwayland
    ///
    /// # Returns
    /// Option<u8>
    pub fn x_keycode(&self) -> Option<u8> {
        u8::try_from(self.evdev + 8).ok()
    }

    /// X11 modifier mask: Shift, Control, Mod1, Alt, Mod4, Super
    ///
    /// # Returns
    /// u16
    pub fn x_modifiers(&self) -> u16 {
        let mut mask = 0u16;
        if self.shift {
            mask |= 1;
        }
        if self.ctrl {
            mask |= 1 << 2;
        }
        if self.alt {
            mask |= 1 << 3;
        }
        if self.super_key {
            mask |= 1 << 6;
        }
        mask
    }
}

/// The hotkey from the environment the client started the overlay process with, default if missing/invalid
///
/// # Returns
/// Hotkey
pub fn from_env() -> Hotkey {
    std::env::var(HOTKEY_ENV)
        .ok()
        .and_then(|s| Hotkey::parse(&s))
        .unwrap_or_else(|| Hotkey::parse(DEFAULT_HOTKEY).expect("default hotkey"))
}

#[cfg(test)]
#[path = "../../tests/overlay/hotkey_test.rs"]
mod tests;
