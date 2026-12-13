//! The screen a game is started on: its real resolution in pixels
//!
//! A game started with the in-game overlay runs in a full-screen gamescope window, and gamescope must be told the
//! size in advance, `-W/-H/-w/-h`. The compositor places that window on the monitor Fream is used on, GNOME: the
//! monitor with the pointer, KDE: the active screen, both are the monitor of Fream's window when "Play" is clicked,
//! so the game gets the size of the monitor Fream's main window is on
//!
//! On Wayland, GDK3, and so Tauri knows no "primary" monitor and reports only logical sizes with an integer
//! scale: at 125 % a 2560x1440 monitor would come out as 4096x2304. The real pixel mode comes from the
//! compositor's `wl_output`, current mode, matched to the GDK monitor by its logical position

use tauri::{AppHandle, Manager, Monitor};
use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};

const MAIN_WINDOW: &str = "main";
const FALLBACK_SIZE: (u32, u32) = (1920, 1080);

/// One monitor as the Wayland compositor announces it
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WaylandOutput {
    /// Connector, e.g. `DP-2`, wl_output version 4
    pub name: Option<String>,
    /// Logical position in the compositor's layout, same coordinates GDK uses for its monitors
    pub x: i32,
    pub y: i32,
    /// Current mode in pixels, before the output's rotation
    pub mode_width: u32,
    pub mode_height: u32,
    /// Rotated by 90 or 270 degrees: width and height of the picture are swapped
    pub rotated: bool,
}

impl WaylandOutput {
    /// The screen's size in pixels as a game sees it
    ///
    /// # Returns
    /// (u32, u32)
    pub fn pixel_size(&self) -> (u32, u32) {
        if self.rotated {
            (self.mode_height, self.mode_width)
        } else {
            (self.mode_width, self.mode_height)
        }
    }
}

/// The monitor the game will appear on, as GDK/Tauri describe it
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GdkScreen {
    /// Logical position, Tauri's physical position divided by the scale factor
    pub logical_x: i32,
    pub logical_y: i32,
    /// Tauri's size, logical size times GDK's integer scale: exact on X11, a guess on Wayland
    pub width: u32,
    pub height: u32,
}

impl GdkScreen {
    /// Helper Method: Screen of a Tauri monitor
    ///
    /// # Arguments
    /// * `monitor` - monitor
    ///
    /// # Returns
    /// GdkScreen
    fn from_monitor(monitor: &Monitor) -> Self {
        let scale = monitor.scale_factor().max(1.0);
        let pos = monitor.position();
        let size = monitor.size();
        Self {
            logical_x: (pos.x as f64 / scale).round() as i32,
            logical_y: (pos.y as f64 / scale).round() as i32,
            width: size.width,
            height: size.height,
        }
    }
}

/// The Wayland output showing `screen`: the one at the same logical position, if there is only one output it
/// is that one
///
/// # Arguments
/// * `outputs` - &[WaylandOutput]
/// * `screen` - &GdkScreen
///
/// # Returns
/// Option<&WaylandOutput>
pub fn match_output<'a>(outputs: &'a [WaylandOutput], screen: &GdkScreen) -> Option<&'a WaylandOutput> {
    let usable = |o: &&WaylandOutput| o.mode_width > 0 && o.mode_height > 0;
    if let Some(o) = outputs.iter().filter(usable).find(|o| o.x == screen.logical_x && o.y == screen.logical_y) {
        return Some(o);
    }
    let mut all = outputs.iter().filter(usable);
    match (all.next(), all.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

/// Size in pixels of the screen a game started now will appear on, and where that came from, for the log
///
/// # Arguments
/// * `app` - &AppHandle
///
/// # Returns
/// ((u32, u32), String)
pub fn game_screen_size(app: &AppHandle) -> ((u32, u32), String) {
    let window_monitor = app.get_webview_window(MAIN_WINDOW).and_then(|w| w.current_monitor().ok().flatten());
    let (monitor, which) = match window_monitor {
        Some(m) => (Some(m), "monitor of Fream's window"),
        None => match app.primary_monitor().ok().flatten() {
            Some(m) => (Some(m), "primary monitor"),
            None => (app.available_monitors().ok().and_then(|m| m.into_iter().next()), "first monitor"),
        },
    };
    let screen = monitor.as_ref().map(GdkScreen::from_monitor);
    let outputs = if std::env::var_os("WAYLAND_DISPLAY").is_some() { wayland_outputs() } else { None };

    if let Some(outputs) = &outputs {
        let chosen = match &screen {
            Some(screen) => match_output(outputs, screen),
            // GDK knows no monitor at all: the first output the compositor lists
            None => outputs.iter().find(|o| o.mode_width > 0 && o.mode_height > 0),
        };
        if let Some(o) = chosen {
            let name = o.name.clone().unwrap_or_else(|| format!("{},{}", o.x, o.y));
            return (o.pixel_size(), format!("{} = Wayland output {} (current mode)", which, name));
        }
    }
    match screen {
        Some(s) if s.width > 0 && s.height > 0 => ((s.width, s.height), format!("{} (GDK)", which)),
        _ => (FALLBACK_SIZE, "no monitor found, default size".to_string()),
    }
}


/// Wayland client collecting the outputs
#[derive(Default)]
struct OutputCollector {
    outputs: Vec<WaylandOutput>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for OutputCollector {
    /// Binds every output of the registry
    ///
    /// # Arguments
    /// * `state` - collector
    /// * `registry` - registry
    /// * `event` - registry event
    /// * `qh` - queue
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, version } = event {
            if interface == "wl_output" {
                let index = state.outputs.len();
                state.outputs.push(WaylandOutput::default());
                registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), qh, index);
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for OutputCollector {
    /// Takes position, mode and scale of an output
    ///
    /// # Arguments
    /// * `state` - collector
    /// * `event` - output event
    /// * `index` - output index
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(out) = state.outputs.get_mut(*index) else { return };
        match event {
            wl_output::Event::Geometry { x, y, transform, .. } => {
                out.x = x;
                out.y = y;
                out.rotated = matches!(
                    transform,
                    WEnum::Value(
                        wl_output::Transform::_90
                            | wl_output::Transform::_270
                            | wl_output::Transform::Flipped90
                            | wl_output::Transform::Flipped270
                    )
                );
            }
            wl_output::Event::Mode { flags, width, height, .. } => {
                let current = matches!(flags, WEnum::Value(f) if f.contains(wl_output::Mode::Current));
                if current && width > 0 && height > 0 {
                    out.mode_width = width as u32;
                    out.mode_height = height as u32;
                }
            }
            wl_output::Event::Name { name } => out.name = Some(name),
            _ => {}
        }
    }
}

/// All monitors of the Wayland session with their current mode, own short-lived connection, `None` if the
/// compositor cannot be reached
///
/// # Returns
/// Option<Vec<WaylandOutput>>
pub fn wayland_outputs() -> Option<Vec<WaylandOutput>> {
    let conn = Connection::connect_to_env().ok()?;
    let mut queue = conn.new_event_queue::<OutputCollector>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut collector = OutputCollector::default();
    // 1st roundtrip: the globals, outputs get bound, 2nd: the outputs' geometry/mode/name events
    queue.roundtrip(&mut collector).ok()?;
    queue.roundtrip(&mut collector).ok()?;
    Some(collector.outputs)
}

#[cfg(test)]
#[path = "../../tests/system/screen_test.rs"]
mod tests;
