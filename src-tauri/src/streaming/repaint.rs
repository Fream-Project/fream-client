//! Asks the game in a headless gamescope to draw its picture again
//!
//! gamescope only puts a frame into its PipeWire stream when the picture changes, and a consumer that connects
//! while it is static gets nothing (measured 2026-11-13: FIFA 18 launcher, a new PipeWire consumer received no
//! frame, neither did `gamescopectl debug_force_repaint`). A capture started on an already running, static game
//! ("stream anyway") would therefore wait for a picture until the player changes something they cannot see
//! An `Expose` event makes the game's windows redraw, Wine repaints the window, which gives gamescope a new
//! frame, measured: frame arrives within one vblank, also 0.3 s after the consumer connected

use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, EventMask, ExposeEvent, MapState, WindowClass, EXPOSE_EVENT};
use x11rb::wrapper::ConnectionExt as _;

/// Sends an `Expose` for the whole area to every visible top-level window of X display `display`.
/// Returns how many windows were asked to redraw
///
/// # Arguments
/// * `display` - &str
///
/// # Returns
/// Result<usize, String>
///
/// # Errors
/// Err with the reason when it fails
pub fn request_repaint(display: &str) -> Result<usize, String> {
    let (conn, screen_num) = x11rb::connect(Some(display)).map_err(|e| format!("X11 connect {}: {}", display, e))?;
    let root = conn.setup().roots[screen_num].root;
    let children = conn
        .query_tree(root)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?
        .children;
    let mut count = 0;
    for window in children {
        let Ok(Ok(attrs)) = conn.get_window_attributes(window).map(|c| c.reply()) else { continue };
        if attrs.map_state != MapState::VIEWABLE || attrs.class != WindowClass::INPUT_OUTPUT {
            continue;
        }
        let Ok(Ok(geo)) = conn.get_geometry(window).map(|c| c.reply()) else { continue };
        let event = ExposeEvent {
            response_type: EXPOSE_EVENT,
            sequence: 0,
            window,
            x: 0,
            y: 0,
            width: geo.width,
            height: geo.height,
            count: 0,
        };
        if conn.send_event(false, window, EventMask::EXPOSURE, event).is_ok() {
            count += 1;
        }
    }
    conn.sync().map_err(|e| e.to_string())?;
    Ok(count)
}

/// Remote Play host: right after the capture started, asks the game to redraw a few times, the capture needs a moment
/// until its PipeWire stream runs, a game that renders continuously is not affected
///
/// # Arguments
/// * `display` - String
pub fn nudge_after_capture_start(display: String) {
    tokio::spawn(async move {
        for delay_ms in [500u64, 1000, 1500] {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            let d = display.clone();
            match tokio::task::spawn_blocking(move || request_repaint(&d)).await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    rp_log!("[RP-DIAG] repaint request on {} failed: {}", display, e);
                    return;
                }
                Err(_) => return,
            }
        }
    });
}
