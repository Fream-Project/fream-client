//! Controller navigation of Fream's own windows, menus, lists, dialogs
//!
//! The controllers are read natively, `native_gamepad`, all enabled controllers merged. This module turns
//! their state into UI actions and sends them to the focused Fream window that asked for them
//! (`ui_nav_register`), the frontend, `lib/padNav.ts` moves the focus, clicks, scrolls
//!
//! * D-pad / left stick: move, held: repeats after `REPEAT_DELAY`, then every `REPEAT_EVERY`
//! * A, B, X, Y, LB, RB, Start, Back: one action per press. LT / RT: repeat like a direction (page scrolling)
//! * Right stick: continuous scrolling, `scroll` with the deflection, every `SCROLL_EVERY`
//!
//! Nothing is sent while a stream viewer forwards the controllers to a game, nor to an unfocused window, a game in
//! the foreground keeps its controller

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

pub const REPEAT_DELAY: Duration = Duration::from_millis(400);
pub const REPEAT_EVERY: Duration = Duration::from_millis(110);
pub const SCROLL_EVERY: Duration = Duration::from_millis(16);
/// A stick or trigger counts as pressed from here on, 0..1
const PRESS_THRESHOLD: f32 = 0.5;
/// Right stick: no scrolling below this deflection
const SCROLL_DEADZONE: f32 = 0.2;
const TICK: Duration = Duration::from_millis(8);

/// Navigation event for the UI
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NavEvent {
    /// `up` / `down` / `left` / `right`.
    Move { dir: &'static str },
    /// `a`, `b`, `x`, `y`, `l1`, `r1`, `l2`, `r2`, `start`, `back`.
    Button { button: &'static str },
    /// Right stick deflection, -1..1 each, y > 0 = down
    Scroll { x: f32, y: f32 },
}

/// Inputs that move or repeat while held: (event, controls that trigger it)
const REPEATING: [(NavEvent, &[&str]); 6] = [
    (NavEvent::Move { dir: "up" }, &["dpadUp", "lsUp"]),
    (NavEvent::Move { dir: "down" }, &["dpadDown", "lsDown"]),
    (NavEvent::Move { dir: "left" }, &["dpadLeft", "lsLeft"]),
    (NavEvent::Move { dir: "right" }, &["dpadRight", "lsRight"]),
    (NavEvent::Button { button: "l2" }, &["l2"]),
    (NavEvent::Button { button: "r2" }, &["r2"]),
];
/// One action per press
const SINGLE: [&str; 8] = ["a", "b", "x", "y", "l1", "r1", "start", "back"];

/// Pad state for UI navigation
#[derive(Default)]
pub struct NavState {
    /// Index into `REPEATING` -> when the next repeat is due
    held: HashMap<usize, Instant>,
    pressed: HashSet<&'static str>,
    last_scroll: Option<Instant>,
}

impl NavState {
    /// Advances with the current control values, 0..1, see `native_gamepad::CONTROLS`
    ///
    /// # Arguments
    /// * `controls` - &HashMap<String, f32>
    /// * `now` - Instant
    ///
    /// # Returns
    /// Vec<NavEvent>
    pub fn step(&mut self, controls: &HashMap<String, f32>, now: Instant) -> Vec<NavEvent> {
        let value = |c: &str| controls.get(c).copied().unwrap_or(0.0);
        let mut out = Vec::new();

        for (i, (event, sources)) in REPEATING.iter().enumerate() {
            let down = sources.iter().any(|c| value(c) >= PRESS_THRESHOLD);
            match (down, self.held.get(&i).copied()) {
                (true, None) => {
                    out.push(event.clone());
                    self.held.insert(i, now + REPEAT_DELAY);
                }
                (true, Some(due)) if now >= due => {
                    out.push(event.clone());
                    self.held.insert(i, now + REPEAT_EVERY);
                }
                (false, Some(_)) => {
                    self.held.remove(&i);
                }
                _ => {}
            }
        }

        for button in SINGLE {
            let down = value(button) >= PRESS_THRESHOLD;
            if down && self.pressed.insert(button) {
                out.push(NavEvent::Button { button });
            } else if !down {
                self.pressed.remove(button);
            }
        }

        let x = value("rsRight") - value("rsLeft");
        let y = value("rsDown") - value("rsUp");
        if x.abs() >= SCROLL_DEADZONE || y.abs() >= SCROLL_DEADZONE {
            if self.last_scroll.map(|t| now.duration_since(t) >= SCROLL_EVERY).unwrap_or(true) {
                self.last_scroll = Some(now);
                let dz = |v: f32| if v.abs() < SCROLL_DEADZONE { 0.0 } else { v };
                out.push(NavEvent::Scroll { x: dz(x), y: dz(y) });
            }
        } else {
            self.last_scroll = None;
        }
        out
    }

    /// Forgets everything held, e.g. while no window listens: a held button must not fire on focus
    ///
    /// # Arguments
    /// * `controls` - &HashMap<String, f32>
    pub fn reset_to(&mut self, controls: &HashMap<String, f32>) {
        let now = Instant::now();
        let _ = self.step(controls, now);
        // Everything currently held counts as already handled, repeats start over
        for due in self.held.values_mut() {
            *due = now + Duration::from_secs(3600);
        }
    }
}

/// Helper Method: Windows, labels that want controller navigation
///
/// # Returns
/// &Mutex<HashSet<String>>
fn registered() -> &'static Mutex<HashSet<String>> {
    static WINDOWS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    WINDOWS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// The calling window asks for, or stops controller navigation
///
/// # Arguments
/// * `app` - AppHandle
/// * `window` - tauri::WebviewWindow
/// * `enabled` - bool
#[tauri::command]
pub fn ui_nav_register(app: AppHandle, window: tauri::WebviewWindow, enabled: bool) {
    let label = window.label().to_string();
    {
        let mut set = registered().lock().unwrap();
        if enabled {
            set.insert(label);
        } else {
            set.remove(&label);
        }
    }
    if enabled {
        spawn_loop(app);
    }
}

/// Helper Method: Reads pads and sends navigation events
///
/// # Arguments
/// * `app` - app handle
fn spawn_loop(app: AppHandle) {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("ui-nav".into())
        .spawn(move || {
            let mut state = NavState::default();
            // The window that got the last event: checked first, focus lookups go through the main thread
            let mut last_target: Option<String> = None;
            loop {
                std::thread::sleep(TICK);
                let labels: Vec<String> = registered().lock().unwrap().iter().cloned().collect();
                let Some(controls) = (!labels.is_empty()).then(super::native_gamepad::merged_ui_controls).flatten()
                else {
                    state = NavState::default();
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let events = state.step(&controls, Instant::now());
                if events.is_empty() {
                    continue;
                }
                // Closed windows never unregister, the page is gone before its cleanup runs: forget them
                let gone: Vec<&String> = labels.iter().filter(|l| app.get_webview_window(l).is_none()).collect();
                if !gone.is_empty() {
                    let mut set = registered().lock().unwrap();
                    for l in gone {
                        set.remove(l);
                    }
                }
                let focused = last_target
                    .iter()
                    .chain(labels.iter())
                    .find(|l| {
                        labels.contains(l)
                            && app.get_webview_window(l).and_then(|w| w.is_focused().ok()).unwrap_or(false)
                    })
                    .cloned();
                match focused {
                    Some(label) => {
                        for event in &events {
                            let _ = app.emit_to(label.as_str(), "fream://pad-nav", event);
                        }
                        last_target = Some(label);
                    }
                    // No Fream window in front, e.g. a game: its presses are not ours, not even later
                    None => state.reset_to(&controls),
                }
            }
        })
        .ok();
}

#[cfg(test)]
#[path = "../../tests/input/ui_nav_test.rs"]
mod tests;
