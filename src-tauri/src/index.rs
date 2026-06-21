//! The indexing pipeline: scan a directory, register media, embed it.
//!
//! Locking note: we take the catalog `Mutex` for each individual DB operation
//! and release it before every `.await`. Never hold a `std::sync::MutexGuard`
//! across an await point in an async Tauri command.

use std::path::Path;
use std::sync::Mutex;

use crate::catalog::Catalog;
use crate::embed::{Embedder, GeminiEmbedder};
use crate::error::Result;
use crate::media;

/// Scan `root`, upsert every supported media file, and (when an embedder is
/// provided) embed each item so it becomes searchable. Returns the number of
/// media files seen.
pub async fn index_directory(
    catalog: &Mutex<Catalog>,
    embedder: Option<&GeminiEmbedder>,
    root: impl AsRef<Path>,
) -> Result<usize> {
    let found = media::scan(root);
    let count = found.len();

    for (path, kind) in found {
        let path_str = path.to_string_lossy().to_string();

        let id = {
            let catalog = catalog.lock().expect("catalog mutex poisoned");
            catalog.upsert(&path_str, kind.as_str(), None)?
        };

        if let Some(embedder) = embedder {
            // TODO: replace the path with a real vision annotation of the media
            // (Gemini multimodal) so search matches on content, not filename.
            if let Ok(vector) = embedder.embed_text(&path_str).await {
                let catalog = catalog.lock().expect("catalog mutex poisoned");
                catalog.set_embedding(id, &vector)?;
            }
        }
    }

    Ok(count)
}
