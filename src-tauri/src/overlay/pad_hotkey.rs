//! The controller combination that opens / closes the overlay, setting "Controller button", default the guide
//! button in the middle of the controller
//!
//! Format: controls of `native_gamepad` joined with `+`, e.g. `guide`, `back+start`, `l1+r1+y`. Buttons only, no
//! stick directions. The client reads the controllers anyway, see `native_gamepad`, so the watcher runs in the
//! client while an overlay is connected and sends `Toggle` over the bridge, the overlay process reads no controller
//!
//! While an overlay is open the watcher also sends the controller navigation of `ui_nav` to it, event
//! `fream://pad-nav`, and with the setting "Controller only for the overlay" grabs the controllers, so the game
//! gets no input until the overlay closes

use std::collections::HashMap;
use std::time::Duration;

use std::time::Instant;

use tauri::{AppHandle, Manager};

use crate::input::ui_nav::{NavEvent, NavState};

pub const DEFAULT_PAD_HOTKEY: &str = "guide";

/// Controls a combination may use, in the order of the stored text
pub const PAD_BUTTONS: [&str; 17] = [
    "a", "b", "x", "y", "l1", "r1", "l2", "r2", "back", "start", "guide", "l3", "r3", "dpadUp", "dpadDown",
    "dpadLeft", "dpadRight",
];

/// At most this many buttons at once
pub const MAX_BUTTONS: usize = 4;

/// A button or trigger counts as pressed from here on, 0..1
const PRESS_THRESHOLD: f32 = 0.5;
/// Poll interval while an overlay is connected
const TICK: Duration = Duration::from_millis(10);
/// Poll interval without an overlay
const IDLE: Duration = Duration::from_millis(250);

/// Reads a combination, unknown buttons, duplicates or too many make it invalid
///
/// # Arguments
/// * `text` - combination, e.g. `back+start`
///
/// # Returns
/// Option<Vec<&'static str>> the buttons in the order of `PAD_BUTTONS`, None if invalid
pub fn parse(text: &str) -> Option<Vec<&'static str>> {
    let mut buttons: Vec<&'static str> = Vec::new();
    for part in text.split('+').map(str::trim) {
        let button = PAD_BUTTONS.iter().find(|b| **b == part)?;
        if buttons.contains(button) {
            return None;
        }
        buttons.push(button);
    }
    if buttons.is_empty() || buttons.len() > MAX_BUTTONS {
        return None;
    }
    buttons.sort_by_key(|b| PAD_BUTTONS.iter().position(|p| p == b));
    Some(buttons)
}

/// Press detection of one combination
#[derive(Default)]
pub struct ComboState {
    /// All buttons were down at the last step
    down: bool,
}

impl ComboState {
    /// Advances with the current control values
    ///
    /// # Arguments
    /// * `combo` - &[&str] buttons of the combination
    /// * `controls` - &HashMap<String, f32> control values 0..1, see `native_gamepad::merged_ui_controls`
    ///
    /// # Returns
    /// bool true once when the last button of the combination goes down
    pub fn step(&mut self, combo: &[&str], controls: &HashMap<String, f32>) -> bool {
        let down = !combo.is_empty()
            && combo.iter().all(|b| controls.get(*b).copied().unwrap_or(0.0) >= PRESS_THRESHOLD);
        let pressed = down && !self.down;
        self.down = down;
        pressed
    }
}

/// Navigation events for the overlay, buttons of the combination are left out, they open and close it
///
/// # Arguments
/// * `events` - Vec<NavEvent> from `NavState::step`
/// * `combo` - &[&str] buttons of the combination
///
/// # Returns
/// Vec<NavEvent>
pub fn without_combo(events: Vec<NavEvent>, combo: &[&str]) -> Vec<NavEvent> {
    events
        .into_iter()
        .filter(|e| !matches!(e, NavEvent::Button { button } if combo.contains(button)))
        .collect()
}

/// Starts the watcher once, it toggles the connected overlays on every press of the combination and navigates
/// the open ones
///
/// # Arguments
/// * `app` - AppHandle of the client
pub fn spawn_watcher(app: AppHandle) {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("overlay-pad".into())
        .spawn(move || {
            let mut state = ComboState::default();
            let mut nav = NavState::default();
            let mut was_open = false;
            loop {
                let host = app.state::<super::host::OverlayHost>();
                if !host.has_sessions() {
                    state = ComboState::default();
                    was_open = false;
                    crate::input::native_gamepad::set_exclusive(false);
                    std::thread::sleep(IDLE);
                    continue;
                }
                std::thread::sleep(TICK);
                let combo = parse(&host.pad_hotkey()).unwrap_or_else(|| vec![DEFAULT_PAD_HOTKEY]);
                // None while a stream viewer forwards the controllers or without controllers
                let controls = crate::input::native_gamepad::merged_ui_controls().unwrap_or_default();
                if state.step(&combo, &controls) {
                    host.toggle_all();
                }
                let open = host.any_open();
                crate::input::native_gamepad::set_exclusive(open && host.pad_exclusive());
                if open && !was_open {
                    // What is held while the overlay opens, the combination, does not act in it
                    nav.reset_to(&controls);
                } else if open {
                    for event in without_combo(nav.step(&controls, Instant::now()), &combo) {
                        host.emit_to_open("fream://pad-nav", serde_json::to_value(&event).unwrap_or_default());
                    }
                }
                was_open = open;
            }
        })
        .ok();
}

#[cfg(test)]
#[path = "../../tests/overlay/pad_hotkey_test.rs"]
mod tests;
