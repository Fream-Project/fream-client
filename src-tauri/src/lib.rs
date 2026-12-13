// `streaming` first: it defines the `rp_log!` macro used by the other modules
#[macro_use]
mod streaming;
mod input;
mod library;
mod multiplayer;
mod overlay;
mod plugins;
mod system;

use library::config::ConfigStore;
use library::download::DownloadManager;
use library::run::RunManager;
use library::sync::SyncManagerState;
use multiplayer::call::CallManager;
use multiplayer::virtual_lan::MultiplayerManager;
use overlay::host::OverlayHost;

/// Builds and runs the Tauri app
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let context = tauri::generate_context!();
    // Started by the client as the in-game overlay of a running game, see `overlay`
    if let Some(socket) = overlay::app::socket_from_env() {
        overlay::app::run_overlay(socket, context);
        return;
    }

    let sync_state = SyncManagerState::new();
    let credentials_ref = sync_state.credentials.clone();

    let call_manager = CallManager::new();
    let multiplayer_manager = MultiplayerManager::new(call_manager.clone());

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(ConfigStore::new())
        .manage(DownloadManager::new())
        .manage(RunManager::new())
        .manage(OverlayHost::default())
        .manage(plugins::native::NativeHost::default())
        .manage(call_manager)
        .manage(multiplayer_manager)
        .manage(sync_state)
        .manage(multiplayer::game_bridge::GameBridge::default())
        .register_uri_scheme_protocol(plugins::SCHEME, |ctx, request| {
            plugins::handle_protocol(ctx.app_handle(), request.uri().path())
        })
        .setup(move |app| {
            if let Ok(dir) = tauri::Manager::path(app).app_config_dir() {
                system::device::init(dir);
            }
            multiplayer::game_bridge::start(app.handle());
            // Remove virtual Remote Play audio outputs a crashed session left behind
            std::thread::spawn(streaming::game_audio::remove_leftover_sinks);
            // Restore Wi-Fi settings, BSSID lock / power save a crashed Remote Play session left behind
            std::thread::spawn(system::wifi_tuning::restore_pending_wifi_tuning);
            library::sync::start_sync_loop(app.handle().clone(), credentials_ref);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            plugins::plugin_cached,
            plugins::plugin_install,
            plugins::plugin_uninstall,
            plugins::plugin_http,
            plugins::client_safe_mode,
            plugins::native::plugin_native_platform,
            plugins::native::plugin_native_start,
            plugins::native::plugin_native_send,
            plugins::native::plugin_native_stop,
            library::storage::init_library_storage,
            library::storage::scan_resumable_downloads,
            library::storage::open_in_file_manager,
            library::storage::open_external_url,
            library::download::start_download,
            library::download::start_runtime_download,
            library::download::pause_download,
            library::download::cancel_download,
            library::download::active_downloads,
            library::download::set_download_settings,
            library::download::start_import,
            library::download::check_import_source,
            library::run::check_game_readiness,
            library::run::launch_game,
            library::run::executor_missing_runtimes,
            library::run::running_games,
            library::run::stop_game,
            library::run::run_installer_in_prefix,
            library::savegame::sync_savegames,
            library::savegame::list_save_entries,
            library::savegame::restore_save_version,
            library::savegame::apply_save_version,
            library::savegame::open_save_entry,
            overlay::host::overlay_bridge_reply,
            overlay::host::overlay_set_enabled,
            overlay::host::overlay_set_hotkey,
            overlay::host::overlay_set_pad_hotkey,
            overlay::host::overlay_set_pad_exclusive,
            overlay::host::overlay_info,
            system::ui_log::ui_log,
            system::client_dir::set_client_storage_root,
            library::config::get_game_config,
            library::config::list_game_configs,
            library::config::update_game_config,
            library::config::list_runtimes,
            library::config::list_executors,
            library::config::save_local_executor,
            library::config::remove_runtime,
            library::config::uninstall_game,
            library::config::verify_library,
            library::config::reinitialize_game,
            library::sync::set_auth_credentials,
            library::sync::clear_auth_credentials,
            library::sync::sync_executor_plan,
            library::sync::sync_all_executors,
            multiplayer::virtual_lan::ensure_multiplayer_tap,
            multiplayer::virtual_lan::get_multiplayer_status,
            multiplayer::virtual_lan::ping_multiplayer_peer,
            multiplayer::virtual_lan::update_multiplayer_peers,
            multiplayer::virtual_lan::start_multiplayer_session,
            multiplayer::virtual_lan::stop_multiplayer_session,
            streaming::remote_play::start_remote_play_host,
            streaming::remote_play::start_remote_play_client,
            streaming::remote_play::stop_remote_play_session,
            streaming::remote_play::begin_remote_play_stream,
            streaming::set_stream_self_view,
            streaming::set_screen_stream_codec,
            streaming::get_stream_controllers,
            streaming::set_screen_share_picture,
            streaming::get_stream_pad_players,
            streaming::get_stream_input_permissions,
            streaming::remote_play::get_remote_play_peer_status,
            system::device::get_device_identity,
            system::device::set_device_name,
            multiplayer::call::get_audio_devices,
            multiplayer::call::set_voice_test_active,
            multiplayer::call::update_voice_settings,
            multiplayer::call::set_peer_voice_settings,
            streaming::get_shareable_sources,
            streaming::start_screen_stream,
            streaming::stop_screen_stream,
            streaming::set_watching_stream,
            streaming::update_stream_settings,
            streaming::send_remote_input,
            streaming::send_remote_bitrate_request,
            streaming::set_stream_auto_quality,
            streaming::report_stream_decoder_lag,
            system::wifi_tuning::get_remote_play_wifi_status,
            system::wifi_tuning::allow_wifi_tuning,
            streaming::send_remote_quality_request,
            streaming::send_remote_keyframe_request,
            streaming::send_remote_codec_request,
            input::native_gamepad::native_pads_snapshot,
            streaming::log::stream_log_event,
            streaming::log::open_stream_log_dir,
            input::native_gamepad::native_pads_set_config,
            input::native_gamepad::native_pads_set_forwarding,
            input::ui_nav::ui_nav_register,
            multiplayer::game_bridge::game_bridge_join,
            multiplayer::game_bridge::game_bridge_state,
        ])
        .build(context)
        .expect("Error on Starting Tauri Application")
        .run(|app, event| {
            // Plugin helper programs end with the client
            if let tauri::RunEvent::Exit = event {
                tauri::Manager::state::<plugins::native::NativeHost>(app).stop_all();
            }
        });
}