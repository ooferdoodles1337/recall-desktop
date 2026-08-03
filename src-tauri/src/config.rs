pub const MODEL_ID: &str = "gemini-embedding-2";
pub const DEFAULT_EMBEDDING_DIMENSIONS: usize = 768;
pub const EMBEDDING_DIMENSION_OPTIONS: [usize; 3] = [768, 1_536, 3_072];
pub const PROMPT_VERSION: u32 = 1;
// Keep enough assets in flight to fill provider micro-batches without allowing
// CPU-heavy analysis and FFmpeg work to fan out beyond the measured sweet spot.
pub const MAX_CONCURRENT_INDEX_ITEMS: usize = 16;
pub const MAX_CONCURRENT_MEDIA_PREPARATIONS: usize = 8;

pub fn media_preparation_concurrency() -> usize {
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(MAX_CONCURRENT_MEDIA_PREPARATIONS)
}

// Four production-shaped image batches scaled cleanly in the live benchmark.
// The extra global permit keeps latency-sensitive queries out of that budget.
pub const MAX_CONCURRENT_REQUESTS: usize = 5;
pub const MAX_BACKGROUND_REQUESTS: usize = 4;
pub const MAX_METADATA_EMBED_BATCH_SIZE: usize = 16;
pub const METADATA_EMBED_BATCH_WINDOW_MS: u64 = 10;
pub const MAX_IMAGE_EMBED_BATCH_SIZE: usize = 6;
pub const IMAGE_EMBED_BATCH_WINDOW_MS: u64 = 10;
// Six base64-encoded inputs at this size remain below the Batch API page's
// 20 MB inline guidance, with room for prompts and JSON framing.
pub const MAX_BATCHABLE_IMAGE_BYTES: u64 = 2 * 1024 * 1024;
pub const ASYNC_BATCH_MIN_ASSETS: usize = 1_000;
pub const ASYNC_BATCH_INTERACTIVE_PREFIX: usize = 32;
pub const ASYNC_METADATA_BATCH_REQUESTS: usize = 512;
pub const ASYNC_JSONL_MIN_REQUESTS: usize = 256;
pub const MAX_INLINE_MEDIA_BYTES: u64 = 18 * 1024 * 1024;
// Chunk-level retrieval needs a wider pool before candidates are collapsed to
// one result per asset; otherwise long files can crowd out distinct files.
pub const CANDIDATES_PER_INDEX: usize = 200;
pub const VECTOR_RERANK_MULTIPLIER: usize = 4;
pub const DEFAULT_RESULTS: usize = 30;
pub const CONTENT_WEIGHT: f32 = 0.70;
pub const METADATA_WEIGHT: f32 = 0.30;
pub const RRF_K: f32 = 60.0;

pub const GEMINI_ENDPOINT: &str =
    "https://generativelanguage.googleapis.com/v1beta/models/gemini-embedding-2:embedContent";
pub const GEMINI_BATCH_EMBED_ENDPOINT: &str =
    "https://generativelanguage.googleapis.com/v1beta/models/gemini-embedding-2:batchEmbedContents";
pub const GEMINI_ASYNC_BATCH_EMBED_ENDPOINT: &str =
    "https://generativelanguage.googleapis.com/v1beta/models/gemini-embedding-2:asyncBatchEmbedContent";
pub const GEMINI_FILES_ENDPOINT: &str =
    "https://generativelanguage.googleapis.com/upload/v1beta/files";
pub const GEMINI_API_ROOT: &str = "https://generativelanguage.googleapis.com/v1beta";

pub fn validate_embedding_dimensions(dimensions: usize) -> crate::error::Result<()> {
    if EMBEDDING_DIMENSION_OPTIONS.contains(&dimensions) {
        return Ok(());
    }
    Err(crate::error::RecallError::InvalidInput(format!(
        "embedding dimensions must be one of 768, 1536, or 3072; received {dimensions}"
    )))
}
