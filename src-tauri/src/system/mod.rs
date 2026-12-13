//! Desktop / OS integration: host program environment, Wi-Fi tuning, UI diagnostics, game screen size, keyboard layout,
//! the client folder inside the storage folder, this machine's device identity, idle inhibition while games run

pub mod host_env;
pub mod idle_inhibit;
pub mod open;
pub mod perf;
pub mod vkfps;
pub mod keyboard;
pub mod screen;
pub mod wifi_tuning;
pub mod ui_log;
pub mod client_dir;
pub mod device;
