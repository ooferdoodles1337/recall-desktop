mod catalog;
mod clipboard;
mod commands;
mod config;
mod database;
mod diagnostics;
mod domain;
mod embed;
mod error;
mod index;
mod media;
mod monitor;
mod search;
mod state;

pub use error::{RecallError, Result};

use state::AppState;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let data_directory = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&data_directory)?;
            let log_path = diagnostics::init(&data_directory)?;
            tracing::info!(
                log_path = %log_path.display(),
                version = env!("CARGO_PKG_VERSION"),
                debug_build = cfg!(debug_assertions),
                "Recall diagnostics initialized"
            );
            let state = AppState::new(app.handle())?;
            for source in state.catalog.list_sources()? {
                app.asset_protocol_scope()
                    .allow_directory(source.root_path, true)?;
            }
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_app_status,
            commands::set_embedding_dimensions,
            commands::save_gemini_settings,
            commands::test_gemini_connection,
            commands::remove_gemini_settings,
            commands::choose_source_folder,
            commands::choose_source_subfolder,
            commands::add_source,
            commands::list_sources,
            commands::remove_source,
            commands::scan_source,
            commands::cancel_operation,
            commands::get_operation,
            commands::list_recent_operations,
            commands::retry_failed_items,
            commands::list_media,
            commands::list_missing_media,
            commands::get_media,
            commands::search_media,
            commands::list_assets,
            commands::get_asset,
            commands::get_asset_indexing,
            commands::list_embedding_batches,
            commands::get_api_usage,
            commands::get_asset_display_path,
            commands::open_asset,
            commands::reveal_asset,
            commands::reindex_asset,
            commands::search_assets,
            commands::open_original,
            commands::reveal_original,
            commands::copy_original_file,
            commands::copy_original_path,
            commands::list_folder_groups,
            commands::create_folder_group,
            commands::rename_folder_group,
            commands::replace_folder_group_folders,
            commands::delete_folder_group,
            commands::list_source_index_rules,
            commands::preview_source_index_rules,
            commands::apply_source_index_rules,
            commands::get_index_queue_snapshot,
            commands::set_index_lane_paused,
            commands::set_source_indexing_paused,
            commands::reprioritize_source,
            commands::list_index_failures,
            commands::retry_index_failures,
            commands::save_media_note,
            commands::preview_source_relocation,
            commands::confirm_source_relocation,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Recall");
}
