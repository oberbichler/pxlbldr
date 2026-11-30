use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{Emitter, Manager, Runtime};

pub mod commands;
pub mod details;
pub mod device;
pub mod export;
pub mod fsutil;
pub mod media;
pub mod motion;
pub mod thumbs;
pub mod trash;

/// App menu. "Alles auswählen" (⌘A) and "Einstellungen …" (⌘,) are our own items: the native
/// Select All would swallow ⌘A before the web view sees it. The frontend gets `menu-select-all`
/// (selects all tiles, or the text of a focused field) and `menu-settings`.
fn build_menu<R: Runtime>(app: &tauri::AppHandle<R>) -> tauri::Result<Menu<R>> {
    let sep = || PredefinedMenuItem::separator(app);
    let app_menu = Submenu::with_items(
        app,
        "pxlbldr",
        true,
        &[
            &PredefinedMenuItem::about(app, Some("Über pxlbldr"), None)?,
            &sep()?,
            &MenuItem::with_id(
                app,
                "settings",
                "Einstellungen …",
                true,
                Some("CmdOrCtrl+,"),
            )?,
            &sep()?,
            &PredefinedMenuItem::hide(app, Some("pxlbldr ausblenden"))?,
            &PredefinedMenuItem::hide_others(app, Some("Andere ausblenden"))?,
            &PredefinedMenuItem::show_all(app, Some("Alle einblenden"))?,
            &sep()?,
            &PredefinedMenuItem::quit(app, Some("pxlbldr beenden"))?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        "Bearbeiten",
        true,
        &[
            &PredefinedMenuItem::undo(app, Some("Widerrufen"))?,
            &PredefinedMenuItem::redo(app, Some("Wiederholen"))?,
            &sep()?,
            &PredefinedMenuItem::cut(app, Some("Ausschneiden"))?,
            &PredefinedMenuItem::copy(app, Some("Kopieren"))?,
            &PredefinedMenuItem::paste(app, Some("Einsetzen"))?,
            &MenuItem::with_id(
                app,
                "select-all",
                "Alles auswählen",
                true,
                Some("CmdOrCtrl+A"),
            )?,
        ],
    )?;
    let window = Submenu::with_items(
        app,
        "Fenster",
        true,
        &[
            &PredefinedMenuItem::minimize(app, Some("Im Dock ablegen"))?,
            &PredefinedMenuItem::fullscreen(app, Some("Vollbild"))?,
            &sep()?,
            &PredefinedMenuItem::close_window(app, Some("Fenster schließen"))?,
        ],
    )?;
    Menu::with_items(app, &[&app_menu, &edit, &window])
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .menu(build_menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "select-all" => {
                let _ = app.emit("menu-select-all", ());
            }
            "settings" => {
                let _ = app.emit("menu-settings", ());
            }
            _ => {}
        })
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
