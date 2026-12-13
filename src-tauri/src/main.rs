#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Starts the overlay or the app
#[tokio::main]
async fn main() {
    client_lib::run();
}