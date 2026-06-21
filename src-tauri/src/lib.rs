//! Recall — local-first semantic search over personal media.
//!
//! Architecture (all native Rust, no Python backend):
//!   media   — filesystem scanning + classification
//!   catalog — SQLite store for media rows and their embedding vectors
//!   embed   — embedding providers (Gemini today; trait-based for swapping)
//!   search  — vector similarity (brute-force cosine for now)
//!   index   — the scan -> embed -> store pipeline
//!   commands/state — the Tauri bridge exposed to the React frontend

mod catalog;
mod commands;
mod embed;
mod error;
mod index;
mod media;
mod search;
mod state;

pub use error::{AppError, Result};

use state::AppState;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let state = AppState::new(app.handle())?;
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::index_directory,
            commands::search,
            commands::catalog_stats,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
