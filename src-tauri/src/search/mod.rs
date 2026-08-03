use std::{collections::HashMap, sync::Arc, time::Instant};

use serde::{Deserialize, Serialize};

use crate::{
    catalog::{CatalogRepository, RankedRow},
    config::{CANDIDATES_PER_INDEX, CONTENT_WEIGHT, DEFAULT_RESULTS, METADATA_WEIGHT, RRF_K},
    domain::{EmbeddingKind, MediaSummary, MediaType},
    embed::{CredentialService, EmbeddingProvider},
    error::Result,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchInput {
    pub query: String,
    pub media_type: Option<MediaType>,
    pub limit: Option<u32>,
    pub group_id: Option<uuid::Uuid>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub item: MediaSummary,
    pub rank: u32,
    pub fused_score: f32,
    pub content_rank: Option<u32>,
    pub metadata_rank: Option<u32>,
    pub matches: Vec<SearchMatch>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMatch {
    pub embedding_unit_id: uuid::Uuid,
    pub kind: EmbeddingKind,
    pub representation: String,
    pub rank: u32,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub query: String,
    pub results: Vec<SearchResult>,
    pub incomplete: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSearchResult {
    pub asset: MediaSummary,
    pub rank: u32,
    pub fused_score: f32,
    pub content_rank: Option<u32>,
    pub metadata_rank: Option<u32>,
    pub matches: Vec<SearchMatch>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSearchResponse {
    pub query: String,
    pub results: Vec<AssetSearchResult>,
    pub incomplete: bool,
}

impl From<SearchResponse> for AssetSearchResponse {
    fn from(response: SearchResponse) -> Self {
        Self {
            query: response.query,
            incomplete: response.incomplete,
            results: response
                .results
                .into_iter()
                .map(|result| AssetSearchResult {
                    asset: result.item,
                    rank: result.rank,
                    fused_score: result.fused_score,
                    content_rank: result.content_rank,
                    metadata_rank: result.metadata_rank,
                    matches: result.matches,
                })
                .collect(),
        }
    }
}

pub struct SearchService {
    catalog: Arc<CatalogRepository>,
    credentials: Arc<CredentialService>,
}

impl SearchService {
    pub fn new(catalog: Arc<CatalogRepository>, credentials: Arc<CredentialService>) -> Self {
        Self {
            catalog,
            credentials,
        }
    }

    pub async fn search(&self, input: SearchInput) -> Result<SearchResponse> {
        let started = Instant::now();
        let provider = self.credentials.provider().await?;
        let result = search_catalog(&self.catalog, &provider, input).await;
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis(),
            success = result.is_ok(),
            "semantic search request finished"
        );
        result
    }
}

async fn search_catalog(
    catalog: &CatalogRepository,
    provider: &dyn EmbeddingProvider,
    input: SearchInput,
) -> Result<SearchResponse> {
    let search_started = Instant::now();
    let query_chars = input.query.chars().count();
    let media_type = input.media_type.map(|kind| kind.as_str());
    let requested_limit = input.limit.unwrap_or(DEFAULT_RESULTS as u32).clamp(1, 100);
    tracing::info!(
        query_chars,
        media_type = ?media_type,
        requested_limit,
        "semantic search started"
    );
    let embedding_started = Instant::now();
    let embedding_result = provider.embed_query(&input.query).await;
    tracing::info!(
        elapsed_ms = embedding_started.elapsed().as_millis(),
        success = embedding_result.is_ok(),
        "query embedding stage finished"
    );
    let embedding = embedding_result?;
    embedding.ensure_current(catalog.embedding_dimensions())?;
    let content_started = Instant::now();
    let content = catalog.search_vectors(
        EmbeddingKind::Content,
        &embedding.values,
        CANDIDATES_PER_INDEX,
    )?;
    tracing::debug!(
        elapsed_ms = content_started.elapsed().as_millis(),
        candidate_count = content.len(),
        "content vector search stage finished"
    );
    let metadata_started = Instant::now();
    let metadata = catalog.search_vectors(
        EmbeddingKind::Metadata,
        &embedding.values,
        CANDIDATES_PER_INDEX,
    )?;
    tracing::debug!(
        elapsed_ms = metadata_started.elapsed().as_millis(),
        candidate_count = metadata.len(),
        "metadata vector search stage finished"
    );
    let fusion_started = Instant::now();
    let fused = fuse_rankings(&content, &metadata);
    let row_ids = fused.iter().map(|row| row.media_row_id).collect::<Vec<_>>();
    let summaries = catalog
        .media_summaries_by_rows(&row_ids)?
        .into_iter()
        .collect::<HashMap<_, _>>();
    tracing::debug!(
        elapsed_ms = fusion_started.elapsed().as_millis(),
        fused_count = fused.len(),
        summary_count = summaries.len(),
        "search ranking fusion stage finished"
    );
    let limit = requested_limit as usize;
    let mut results = Vec::with_capacity(limit);
    for fused_row in fused {
        let Some(item) = summaries.get(&fused_row.media_row_id) else {
            continue;
        };
        if input.media_type.is_some_and(|kind| item.media_type != kind) {
            continue;
        }
        if input.group_id.is_some_and(|group_id| {
            !catalog
                .media_matches_group(item.id, group_id)
                .unwrap_or(false)
        }) {
            continue;
        }
        results.push(SearchResult {
            item: item.clone(),
            rank: (results.len() + 1) as u32,
            fused_score: fused_row.score,
            content_rank: fused_row.content_rank,
            metadata_rank: fused_row.metadata_rank,
            matches: fused_row.matches.clone(),
        });
        if results.len() == limit {
            break;
        }
    }
    let response = SearchResponse {
        query: input.query,
        results,
        incomplete: catalog.has_incomplete_items()?,
    };
    tracing::info!(
        elapsed_ms = search_started.elapsed().as_millis(),
        query_chars,
        result_count = response.results.len(),
        incomplete = response.incomplete,
        "semantic search completed"
    );
    Ok(response)
}

#[derive(Debug, Clone)]
struct FusedRow {
    media_row_id: i64,
    score: f32,
    content_rank: Option<u32>,
    metadata_rank: Option<u32>,
    matches: Vec<SearchMatch>,
}

fn fuse_rankings(content: &[RankedRow], metadata: &[RankedRow]) -> Vec<FusedRow> {
    let mut rows = HashMap::<i64, FusedRow>::new();
    let mut content_seen = std::collections::HashSet::new();
    let mut content_rank = 0_u32;
    for candidate in content {
        if !content_seen.insert(candidate.media_row_id) {
            continue;
        }
        content_rank += 1;
        let rank = content_rank;
        let row = rows.entry(candidate.media_row_id).or_insert(FusedRow {
            media_row_id: candidate.media_row_id,
            score: 0.0,
            content_rank: None,
            metadata_rank: None,
            matches: Vec::new(),
        });
        row.content_rank = Some(rank);
        row.score += CONTENT_WEIGHT / (RRF_K + rank as f32);
        row.matches.push(SearchMatch {
            embedding_unit_id: candidate.embedding_unit_id,
            kind: EmbeddingKind::Content,
            representation: candidate.representation.clone(),
            rank,
            start_ms: candidate.start_ms,
            end_ms: candidate.end_ms,
        });
    }
    let mut metadata_seen = std::collections::HashSet::new();
    let mut metadata_rank = 0_u32;
    for candidate in metadata {
        if !metadata_seen.insert(candidate.media_row_id) {
            continue;
        }
        metadata_rank += 1;
        let rank = metadata_rank;
        let row = rows.entry(candidate.media_row_id).or_insert(FusedRow {
            media_row_id: candidate.media_row_id,
            score: 0.0,
            content_rank: None,
            metadata_rank: None,
            matches: Vec::new(),
        });
        row.metadata_rank = Some(rank);
        row.score += METADATA_WEIGHT / (RRF_K + rank as f32);
        row.matches.push(SearchMatch {
            embedding_unit_id: candidate.embedding_unit_id,
            kind: EmbeddingKind::Metadata,
            representation: candidate.representation.clone(),
            rank,
            start_ms: candidate.start_ms,
            end_ms: candidate.end_ms,
        });
    }
    let mut values = rows.into_values().collect::<Vec<_>>();
    values.sort_by(|left, right| {
        right
            .score
            .total_cmp(&left.score)
            .then_with(|| left.media_row_id.cmp(&right.media_row_id))
    });
    values
}

#[cfg(test)]
mod tests {
    use std::{
        path::Path,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use super::*;
    use async_trait::async_trait;
    use chrono::Utc;

    use crate::{
        catalog::DiscoveredMedia,
        config::{DEFAULT_EMBEDDING_DIMENSIONS as EMBEDDING_DIMENSIONS, MODEL_ID, PROMPT_VERSION},
        database::Database,
        domain::IndexStatus,
        embed::Embedding,
        error::RecallError,
    };

    struct FakeQueryProvider {
        calls: AtomicUsize,
        query: Vec<f32>,
    }

    #[async_trait]
    impl EmbeddingProvider for FakeQueryProvider {
        async fn embed_query(&self, _query: &str) -> Result<Embedding> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Embedding {
                values: self.query.clone(),
                model: MODEL_ID.into(),
                dimensions: EMBEDDING_DIMENSIONS,
                prompt_version: PROMPT_VERSION,
            })
        }

        async fn embed_metadata(&self, _title: &str, _document: &str) -> Result<Embedding> {
            Err(RecallError::Internal("not used in search test".into()))
        }

        async fn embed_media(
            &self,
            _path: &Path,
            _mime_type: &str,
            _title: &str,
        ) -> Result<Embedding> {
            Err(RecallError::Internal("not used in search test".into()))
        }
    }

    fn row(media_row_id: i64) -> RankedRow {
        RankedRow {
            media_row_id,
            embedding_unit_id: uuid::Uuid::from_u128(media_row_id as u128 + 1),
            representation: "visual".into(),
            start_ms: None,
            end_ms: None,
            _distance: 0.0,
        }
    }

    #[test]
    fn overlap_beats_single_list_candidates() {
        let fused = fuse_rankings(&[row(1), row(2)], &[row(2), row(3)]);
        assert_eq!(fused[0].media_row_id, 2);
        assert_eq!(fused[0].content_rank, Some(2));
        assert_eq!(fused[0].metadata_rank, Some(1));
    }

    #[test]
    fn multiple_chunk_hits_contribute_only_one_file_rank() {
        let content = vec![row(1), row(1), row(2)];
        let fused = fuse_rankings(&content, &[]);
        assert_eq!(fused.len(), 2);
        assert_eq!(fused[0].media_row_id, 1);
        assert_eq!(fused[0].content_rank, Some(1));
        assert_eq!(fused[0].matches.len(), 1);
        assert_eq!(fused[1].content_rank, Some(2));
    }

    #[test]
    fn ties_are_deterministic() {
        let fused = fuse_rankings(&[row(9), row(2)], &[]);
        assert_eq!(fused[0].media_row_id, 9);
    }

    #[tokio::test]
    async fn search_embeds_once_and_returns_fused_catalog_order() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("library");
        std::fs::create_dir(&root).unwrap();
        let catalog = CatalogRepository::new(Arc::new(
            Database::open(directory.path().join("search.sqlite3")).unwrap(),
        ));
        let source = catalog.add_source(&root).unwrap();
        let now = Utc::now();
        let candidate = |name: &str| DiscoveredMedia {
            relative_path: name.into(),
            filename: name.into(),
            mime_type: "image/jpeg".into(),
            media_type: MediaType::Image,
            source_format: "jpeg".into(),
            file_size: 10,
            modified_at: now,
            content_hash: format!("hash-{name}"),
            fingerprint_unchanged: false,
        };
        let first = catalog
            .upsert_discovered(source.id, &candidate("content-first.jpg"))
            .unwrap();
        let second = catalog
            .upsert_discovered(source.id, &candidate("metadata-first.jpg"))
            .unwrap();
        let mut axis_zero = vec![0.0; EMBEDDING_DIMENSIONS];
        axis_zero[0] = 1.0;
        let mut axis_one = vec![0.0; EMBEDDING_DIMENSIONS];
        axis_one[1] = 1.0;

        catalog
            .store_embedding(first.row_id, EmbeddingKind::Content, &axis_zero)
            .unwrap();
        catalog
            .store_embedding(first.row_id, EmbeddingKind::Metadata, &axis_one)
            .unwrap();
        catalog
            .store_embedding(second.row_id, EmbeddingKind::Content, &axis_one)
            .unwrap();
        catalog
            .store_embedding(second.row_id, EmbeddingKind::Metadata, &axis_zero)
            .unwrap();
        catalog
            .set_status(first.id, IndexStatus::Ready, None)
            .unwrap();
        catalog
            .set_status(second.id, IndexStatus::Ready, None)
            .unwrap();

        let provider = FakeQueryProvider {
            calls: AtomicUsize::new(0),
            query: axis_zero,
        };
        let response = search_catalog(
            &catalog,
            &provider,
            SearchInput {
                query: "bright beach".into(),
                media_type: None,
                limit: Some(10),
                group_id: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        assert_eq!(response.results.len(), 2);
        assert_eq!(response.results[0].item.id, first.id);
        assert_eq!(response.results[1].item.id, second.id);
        assert!(!response.incomplete);
    }
}
