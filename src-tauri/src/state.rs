use std::sync::Mutex;

use tauri::{AppHandle, Manager};

use crate::catalog::Catalog;
use crate::error::{AppError, Result};

/// Application-wide state managed by Tauri. The catalog is behind a `Mutex`
/// because `rusqlite::Connection` is `Send` but not `Sync`; lock for the
/// shortest span possible and never hold the guard across an `.await`.
pub struct AppState {
    pub catalog: Mutex<Catalog>,
}

impl AppState {
    pub fn new(app: &AppHandle) -> Result<Self> {
        let dir = app
            .path()
            .app_data_dir()
            .map_err(|e| AppError::Other(format!("could not resolve app data dir: {e}")))?;
        std::fs::create_dir_all(&dir)?;
        let catalog = Catalog::open(dir.join("recall.db"))?;
        Ok(Self {
            catalog: Mutex::new(catalog),
        })
    }
}
