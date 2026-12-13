//! Keeps the desktop from blanking the screen, locking it or suspending while a game runs
//!
//! Uses `org.freedesktop.ScreenSaver.Inhibit` on the session bus, GNOME, KDE, Xfce, Cinnamon, MATE. Games
//! inside gamescope cannot inhibit the host desktop themselves, and many games never do it at all

use std::sync::mpsc;

const SERVICE: &str = "org.freedesktop.ScreenSaver";
const PATH: &str = "/org/freedesktop/ScreenSaver";

/// Held while a game runs, dropping it lifts the inhibition
pub struct IdleInhibit {
    _stop: mpsc::Sender<()>,
}

/// Inhibits idle on a background thread that keeps its own bus connection until the returned guard is dropped
/// Never blocks the caller, without a screensaver service, e.g. a gamescope session nothing happens
///
/// # Arguments
/// * `reason` - String
///
/// # Returns
/// IdleInhibit
pub fn inhibit(reason: String) -> IdleInhibit {
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let conn = match zbus::blocking::Connection::session() {
            Ok(conn) => conn,
            Err(e) => {
                eprintln!("[IdleInhibit] no session bus: {}", e);
                return;
            }
        };
        let cookie = conn
            .call_method(Some(SERVICE), PATH, Some(SERVICE), "Inhibit", &("Fream", reason.as_str()))
            .and_then(|reply| reply.body().deserialize::<u32>());
        let cookie = match cookie {
            Ok(cookie) => cookie,
            Err(e) => {
                eprintln!("[IdleInhibit] screensaver not inhibited: {}", e);
                return;
            }
        };
        // Returns once the guard is dropped, sender gone
        let _ = stop_rx.recv();
        let _ = conn.call_method(Some(SERVICE), PATH, Some(SERVICE), "UnInhibit", &(cookie,));
    });
    IdleInhibit { _stop: stop_tx }
}
