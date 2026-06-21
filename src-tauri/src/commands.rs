//! Tauri commands — the IPC surface the React frontend calls via `invoke`.

use serde::Serialize;
use tauri::State;

use crate::catalog::MediaItem;
use crate::embed::{Embedder, GeminiEmbedder};
use crate::error::Result;
use crate::index;
use crate::search;
use crate::state::AppState;

#[derive(Serialize)]
pub struct SearchHit {
    pub item: MediaItem,
    pub score: f32,
}

#[derive(Serialize)]
pub struct CatalogStats {
    pub total: i64,
}

/// Scan a folder and add its media to the catalog. When `api_key` is provided,
/// each item is embedded so it becomes semantically searchable.
#[tauri::command]
pub async fn index_directory(
    state: State<'_, AppState>,
    path: String,
    api_key: Option<String>,
) -> Result<usize> {
    let embedder = api_key.map(GeminiEmbedder::new);
    index::index_directory(&state.catalog, embedder.as_ref(), &path).await
}

/// Embed `query` and return the `limit` most similar catalog items.
#[tauri::command]
pub async fn search(
    state: State<'_, AppState>,
    query: String,
    api_key: String,
    limit: Option<usize>,
) -> Result<Vec<SearchHit>> {
    let k = limit.unwrap_or(24);

    // Embed first (network) — no lock held across the await.
    let embedder = GeminiEmbedder::new(api_key);
    let query_vec = embedder.embed_text(&query).await?;

    // Snapshot the vectors, score, then hydrate the winners.
    let items = {
        let catalog = state.catalog.lock().expect("catalog mutex poisoned");
        catalog.embeddings()?
    };
    let scored = search::top_k(&query_vec, &items, k);

    let catalog = state.catalog.lock().expect("catalog mutex poisoned");
    let mut hits = Vec::with_capacity(scored.len());
    for s in scored {
        if let Some(item) = catalog.get(s.id)? {
            hits.push(SearchHit {
                item,
                score: s.score,
            });
        }
    }
    Ok(hits)
}

#[tauri::command]
pub fn catalog_stats(state: State<'_, AppState>) -> Result<CatalogStats> {
    let catalog = state.catalog.lock().expect("catalog mutex poisoned");
    Ok(CatalogStats {
        total: catalog.count()?,
    })
}
