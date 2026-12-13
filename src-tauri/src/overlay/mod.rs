//! In-game overlay, Shift+Tab or the guide button of a controller by default, configurable: `hotkey`, `pad_hotkey`:
//! Fream pages, a web browser and pinnable windows over the game
//!
//! The game runs inside gamescope (nested on a desktop, or the system gamescope e.g. in the gaming
//! mode of a handheld). A second Fream process, `app` shows the overlay as a transparent window that gamescope composites
//! over the game and gives the input to while it is open, `x11`. It is a thin remote UI of the client:
//! commands and events go through `bridge` to the client, `host`, so the overlay always shows the client's
//! state, there is no overlay during Remote Play

pub mod app;
pub mod bridge;
pub mod browser;
pub mod host;
pub mod hotkey;
pub mod pad_hotkey;
pub mod x11;
