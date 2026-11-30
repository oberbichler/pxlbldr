use tauri::Manager;

pub mod commands;
pub mod details;
pub mod device;
pub mod export;
pub mod fsutil;
pub mod media;
pub mod motion;
pub mod thumbs;
pub mod trash;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let cache_dir = app.path().app_cache_dir()?;
            // Our own adb key (`pxlbldr-adbkey`) if `~/.android/adbkey` does not exist.
            device::usb::set_key_dir(app.path().app_data_dir()?);
            app.manage(commands::AppState::new(cache_dir));
            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("thumb", commands::thumb_protocol)
        .register_asynchronous_uri_scheme_protocol("original", commands::original_protocol)
        .invoke_handler(tauri::generate_handler![
            commands::list_devices,
            commands::load_library,
            commands::start_export,
            commands::template_preview,
            commands::cancel_export,
            commands::trash_export,
            commands::trash_entries,
            commands::cancel_trash,
            commands::set_adb_path,
            commands::original_path,
            commands::motion_video_path,
            commands::media_details,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
