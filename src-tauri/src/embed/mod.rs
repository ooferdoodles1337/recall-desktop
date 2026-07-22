use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, RwLock, Semaphore};
use tokio_util::io::ReaderStream;

use crate::{
    catalog::{ApiTokenUsage, CatalogRepository},
    config::{
        GEMINI_API_ROOT, GEMINI_ASYNC_BATCH_EMBED_ENDPOINT, GEMINI_BATCH_EMBED_ENDPOINT,
        GEMINI_ENDPOINT, GEMINI_FILES_ENDPOINT, IMAGE_EMBED_BATCH_WINDOW_MS,
        MAX_BACKGROUND_REQUESTS, MAX_BATCHABLE_IMAGE_BYTES, MAX_CONCURRENT_REQUESTS,
        MAX_IMAGE_EMBED_BATCH_SIZE, MAX_INLINE_MEDIA_BYTES, MAX_METADATA_EMBED_BATCH_SIZE,
        METADATA_EMBED_BATCH_WINDOW_MS, MODEL_ID, PROMPT_VERSION,
    },
    error::{RecallError, Result},
};

pub mod batch;

#[derive(Debug, Clone)]
pub struct Embedding {
    pub values: Vec<f32>,
    pub model: String,
    pub dimensions: usize,
    pub prompt_version: u32,
}

#[derive(Debug, Clone)]
pub struct MetadataEmbeddingRequest {
    pub title: String,
    pub document: String,
}

#[derive(Debug, Clone)]
pub struct MediaEmbeddingRequest {
    pub path: PathBuf,
    pub mime_type: String,
    pub title: String,
}

impl Embedding {
    pub fn ensure_current(&self, expected_dimensions: usize) -> Result<()> {
        if self.model != MODEL_ID
            || self.dimensions != expected_dimensions
            || self.prompt_version != PROMPT_VERSION
        {
            return Err(RecallError::Embedding(
                "embedding provider returned an incompatible vector version".into(),
            ));
        }
        validate_embedding(&self.values, expected_dimensions)
    }
}

#[async_trait]
pub trait EmbeddingProvider: Send + Sync {
    async fn embed_query(&self, query: &str) -> Result<Embedding>;
    async fn embed_metadata(&self, title: &str, document: &str) -> Result<Embedding>;
    async fn embed_metadata_batch(
        &self,
        requests: &[MetadataEmbeddingRequest],
    ) -> Result<Vec<Embedding>> {
        let mut embeddings = Vec::with_capacity(requests.len());
        for request in requests {
            embeddings.push(
                self.embed_metadata(&request.title, &request.document)
                    .await?,
            );
        }
        Ok(embeddings)
    }
    async fn embed_media(&self, path: &Path, mime_type: &str, title: &str) -> Result<Embedding>;
    async fn embed_media_batch(
        &self,
        requests: &[MediaEmbeddingRequest],
    ) -> Result<Vec<Embedding>> {
        let mut embeddings = Vec::with_capacity(requests.len());
        for request in requests {
            embeddings.push(
                self.embed_media(&request.path, &request.mime_type, &request.title)
                    .await?,
            );
        }
        Ok(embeddings)
    }
}

struct MetadataBatchJob {
    request: MetadataEmbeddingRequest,
    response: oneshot::Sender<Result<Embedding>>,
}

struct MediaBatchJob {
    request: MediaEmbeddingRequest,
    response: oneshot::Sender<Result<Embedding>>,
}

/// Coalesces metadata produced by concurrent asset workers into true
/// `batchEmbedContents` calls while leaving latency-sensitive queries and
/// potentially large media requests on their normal paths.
pub struct BatchingEmbeddingProvider {
    inner: Arc<dyn EmbeddingProvider>,
    metadata: mpsc::Sender<MetadataBatchJob>,
    media: mpsc::Sender<MediaBatchJob>,
}

impl BatchingEmbeddingProvider {
    pub fn new(inner: Arc<dyn EmbeddingProvider>) -> Self {
        let (metadata, receiver) = mpsc::channel(MAX_METADATA_EMBED_BATCH_SIZE * 4);
        tokio::spawn(run_metadata_batcher(inner.clone(), receiver));
        let (media, media_receiver) = mpsc::channel(MAX_IMAGE_EMBED_BATCH_SIZE * 4);
        tokio::spawn(run_media_batcher(inner.clone(), media_receiver));
        Self {
            inner,
            metadata,
            media,
        }
    }
}

async fn run_media_batcher(
    provider: Arc<dyn EmbeddingProvider>,
    mut receiver: mpsc::Receiver<MediaBatchJob>,
) {
    while let Some(first) = receiver.recv().await {
        let mut jobs = vec![first];
        let deadline =
            tokio::time::Instant::now() + Duration::from_millis(IMAGE_EMBED_BATCH_WINDOW_MS);
        while jobs.len() < MAX_IMAGE_EMBED_BATCH_SIZE {
            match tokio::time::timeout_at(deadline, receiver.recv()).await {
                Ok(Some(job)) => jobs.push(job),
                Ok(None) | Err(_) => break,
            }
        }
        let provider = provider.clone();
        tokio::spawn(async move { complete_media_batch(provider, jobs).await });
    }
}

async fn complete_media_batch(provider: Arc<dyn EmbeddingProvider>, jobs: Vec<MediaBatchJob>) {
    let requests = jobs
        .iter()
        .map(|job| job.request.clone())
        .collect::<Vec<_>>();
    let batch_size = requests.len();
    let started = std::time::Instant::now();
    match provider.embed_media_batch(&requests).await {
        Ok(embeddings) if embeddings.len() == jobs.len() => {
            for (job, embedding) in jobs.into_iter().zip(embeddings) {
                let _ = job.response.send(Ok(embedding));
            }
            tracing::info!(
                batch_size,
                elapsed_ms = started.elapsed().as_millis(),
                "image embedding micro-batch completed"
            );
        }
        Ok(embeddings) => {
            let message = format!(
                "image embedding batch returned {} results for {batch_size} requests",
                embeddings.len()
            );
            for job in jobs {
                let _ = job
                    .response
                    .send(Err(RecallError::Embedding(message.clone())));
            }
        }
        Err(error) => {
            for job in jobs {
                let _ = job.response.send(Err(fanout_embedding_error(&error)));
            }
        }
    }
}

async fn run_metadata_batcher(
    provider: Arc<dyn EmbeddingProvider>,
    mut receiver: mpsc::Receiver<MetadataBatchJob>,
) {
    while let Some(first) = receiver.recv().await {
        let mut jobs = vec![first];
        let deadline =
            tokio::time::Instant::now() + Duration::from_millis(METADATA_EMBED_BATCH_WINDOW_MS);
        while jobs.len() < MAX_METADATA_EMBED_BATCH_SIZE {
            match tokio::time::timeout_at(deadline, receiver.recv()).await {
                Ok(Some(job)) => jobs.push(job),
                Ok(None) | Err(_) => break,
            }
        }
        let provider = provider.clone();
        tokio::spawn(async move { complete_metadata_batch(provider, jobs).await });
    }
}

async fn complete_metadata_batch(
    provider: Arc<dyn EmbeddingProvider>,
    jobs: Vec<MetadataBatchJob>,
) {
    let requests = jobs
        .iter()
        .map(|job| job.request.clone())
        .collect::<Vec<_>>();
    let batch_size = requests.len();
    let started = std::time::Instant::now();
    match provider.embed_metadata_batch(&requests).await {
        Ok(embeddings) if embeddings.len() == jobs.len() => {
            for (job, embedding) in jobs.into_iter().zip(embeddings) {
                let _ = job.response.send(Ok(embedding));
            }
            tracing::info!(
                batch_size,
                elapsed_ms = started.elapsed().as_millis(),
                "metadata embedding micro-batch completed"
            );
        }
        Ok(embeddings) => {
            let message = format!(
                "embedding batch returned {} results for {batch_size} requests",
                embeddings.len()
            );
            for job in jobs {
                let _ = job
                    .response
                    .send(Err(RecallError::Embedding(message.clone())));
            }
        }
        Err(error) => {
            tracing::warn!(
                batch_size,
                elapsed_ms = started.elapsed().as_millis(),
                error = %error,
                "metadata embedding micro-batch failed"
            );
            for job in jobs {
                let _ = job.response.send(Err(fanout_embedding_error(&error)));
            }
        }
    }
}
fn fanout_embedding_error(error: &RecallError) -> RecallError {
    match error {
        RecallError::Authentication(message) => RecallError::Authentication(message.clone()),
        RecallError::Quota(message) => RecallError::Quota(message.clone()),
        RecallError::OperationCanceled => RecallError::OperationCanceled,
        RecallError::InvalidInput(message) => RecallError::InvalidInput(message.clone()),
        _ => RecallError::Embedding(error.to_string()),
    }
}

#[async_trait]
impl EmbeddingProvider for BatchingEmbeddingProvider {
    async fn embed_query(&self, query: &str) -> Result<Embedding> {
        self.inner.embed_query(query).await
    }

    async fn embed_metadata(&self, title: &str, document: &str) -> Result<Embedding> {
        let (response, receive) = oneshot::channel();
        self.metadata
            .send(MetadataBatchJob {
                request: MetadataEmbeddingRequest {
                    title: title.to_string(),
                    document: document.to_string(),
                },
                response,
            })
            .await
            .map_err(|_| RecallError::Internal("metadata embedding batcher closed".into()))?;
        receive.await.map_err(|_| {
            RecallError::Internal("metadata embedding batcher dropped result".into())
        })?
    }

    async fn embed_metadata_batch(
        &self,
        requests: &[MetadataEmbeddingRequest],
    ) -> Result<Vec<Embedding>> {
        self.inner.embed_metadata_batch(requests).await
    }

    async fn embed_media(&self, path: &Path, mime_type: &str, title: &str) -> Result<Embedding> {
        let batchable = matches!(mime_type, "image/jpeg" | "image/png")
            && tokio::fs::metadata(path).await?.len() <= MAX_BATCHABLE_IMAGE_BYTES;
        if !batchable {
            return self.inner.embed_media(path, mime_type, title).await;
        }
        let (response, receive) = oneshot::channel();
        self.media
            .send(MediaBatchJob {
                request: MediaEmbeddingRequest {
                    path: path.to_path_buf(),
                    mime_type: mime_type.to_string(),
                    title: title.to_string(),
                },
                response,
            })
            .await
            .map_err(|_| RecallError::Internal("image embedding batcher closed".into()))?;
        receive
            .await
            .map_err(|_| RecallError::Internal("image embedding batcher dropped result".into()))?
    }

    async fn embed_media_batch(
        &self,
        requests: &[MediaEmbeddingRequest],
    ) -> Result<Vec<Embedding>> {
        self.inner.embed_media_batch(requests).await
    }
}

const CREDENTIAL_SERVICE_NAME: &str = "com.recall.desktop";
const GEMINI_CREDENTIAL_ACCOUNT: &str = "gemini-api-key";
const LEGACY_VAULT_ACCOUNT: &str = "stronghold-vault";
const LEGACY_VAULT_FILE: &str = "credentials.hold";
const ENVIRONMENT_API_KEY: &str = "RECALL_GEMINI_API_KEY";

pub struct CredentialService {
    stored_api_key: RwLock<Option<String>>,
    environment_api_key: Option<String>,
    client: reqwest::Client,
    concurrency: Arc<Semaphore>,
    background_concurrency: Arc<Semaphore>,
    embedding_dimensions: Arc<AtomicUsize>,
    usage_catalog: Arc<CatalogRepository>,
    legacy_vault_path: PathBuf,
}

impl CredentialService {
    pub fn new(
        app_data_directory: &Path,
        embedding_dimensions: Arc<AtomicUsize>,
        usage_catalog: Arc<CatalogRepository>,
    ) -> Result<Self> {
        let initialization_started = std::time::Instant::now();
        tracing::info!("credential service initialization started");
        let environment_api_key = environment_api_key();
        let keyring_started = std::time::Instant::now();
        let stored_api_key = load_os_api_key()?;
        tracing::info!(
            elapsed_ms = keyring_started.elapsed().as_millis(),
            credential_configured = stored_api_key.is_some(),
            "OS credential-store read completed"
        );
        let configured = environment_api_key.is_some() || stored_api_key.is_some();
        let credential_source = if environment_api_key.is_some() {
            "environment"
        } else if stored_api_key.is_some() {
            "os_credential_store"
        } else {
            "missing"
        };
        let legacy_vault_path = app_data_directory.join(LEGACY_VAULT_FILE);
        if configured {
            cleanup_legacy_credentials(&legacy_vault_path);
        }
        tracing::info!(
            elapsed_ms = initialization_started.elapsed().as_millis(),
            credential_configured = configured,
            credential_source,
            "credential service initialization completed"
        );
        Ok(Self {
            stored_api_key: RwLock::new(stored_api_key),
            environment_api_key,
            client: gemini_client()?,
            concurrency: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            background_concurrency: Arc::new(Semaphore::new(MAX_BACKGROUND_REQUESTS)),
            embedding_dimensions,
            usage_catalog,
            legacy_vault_path,
        })
    }

    pub async fn save(&self, api_key: String) -> Result<()> {
        let started = std::time::Instant::now();
        let value = api_key.trim();
        if value.is_empty() {
            return Err(RecallError::InvalidInput(
                "Gemini API key cannot be empty".into(),
            ));
        }
        let value = value.to_string();
        tracing::info!("OS credential-store persistence started");
        save_os_api_key(&value)?;
        *self.stored_api_key.write().await = Some(value);
        cleanup_legacy_credentials(&self.legacy_vault_path);
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis(),
            environment_override = self.environment_api_key.is_some(),
            "OS credential-store persistence completed"
        );
        Ok(())
    }

    pub async fn remove(&self) -> Result<()> {
        let started = std::time::Instant::now();
        tracing::info!("OS credential removal started");
        remove_os_api_key()?;
        *self.stored_api_key.write().await = None;
        cleanup_legacy_credentials(&self.legacy_vault_path);
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis(),
            environment_override = self.environment_api_key.is_some(),
            "OS credential removal completed"
        );
        Ok(())
    }

    pub async fn configured(&self) -> bool {
        self.environment_api_key.is_some() || self.stored_api_key.read().await.is_some()
    }

    pub async fn validate(&self, api_key: &str) -> Result<()> {
        let api_key = api_key.trim();
        if api_key.is_empty() {
            return Err(RecallError::InvalidInput(
                "Gemini API key cannot be empty".into(),
            ));
        }
        self.provider_for_key(api_key.to_string())
            .embed_query("Recall connection test")
            .await?;
        Ok(())
    }

    pub async fn provider(&self) -> Result<GeminiEmbeddingProvider> {
        let stored_api_key = self.stored_api_key.read().await;
        let api_key = resolve_api_key(
            self.environment_api_key.as_deref(),
            stored_api_key.as_deref(),
        )
        .ok_or_else(|| RecallError::Authentication("Configure a Gemini API key first".into()))?;
        Ok(self.provider_for_key(api_key))
    }

    fn provider_for_key(&self, api_key: String) -> GeminiEmbeddingProvider {
        GeminiEmbeddingProvider {
            api_key,
            client: self.client.clone(),
            concurrency: self.concurrency.clone(),
            background_concurrency: self.background_concurrency.clone(),
            dimensions: self.embedding_dimensions.load(Ordering::SeqCst),
            usage_catalog: Some(self.usage_catalog.clone()),
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn credential_entry(account: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(CREDENTIAL_SERVICE_NAME, account).map_err(|error| {
        RecallError::Internal(format!("could not access system credential store: {error}"))
    })
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn load_os_api_key() -> Result<Option<String>> {
    match credential_entry(GEMINI_CREDENTIAL_ACCOUNT)?.get_secret() {
        Ok(secret) => String::from_utf8(secret)
            .map_err(|_| {
                RecallError::Internal("system credential store contains invalid UTF-8".into())
            })
            .and_then(|value| normalize_api_key(&value).map(Some)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(RecallError::Internal(format!(
            "could not read Gemini credential from system store: {error}"
        ))),
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn load_os_api_key() -> Result<Option<String>> {
    Ok(None)
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn save_os_api_key(api_key: &str) -> Result<()> {
    credential_entry(GEMINI_CREDENTIAL_ACCOUNT)?
        .set_secret(api_key.as_bytes())
        .map_err(|error| {
            RecallError::Internal(format!(
                "could not save Gemini credential to system store: {error}"
            ))
        })
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn save_os_api_key(_api_key: &str) -> Result<()> {
    Err(RecallError::Internal(
        "persistent credential storage is currently supported on Windows and macOS; use RECALL_GEMINI_API_KEY on this platform".into(),
    ))
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn remove_os_api_key() -> Result<()> {
    match credential_entry(GEMINI_CREDENTIAL_ACCOUNT)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(RecallError::Internal(format!(
            "could not remove Gemini credential from system store: {error}"
        ))),
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn remove_os_api_key() -> Result<()> {
    Ok(())
}

fn environment_api_key() -> Option<String> {
    std::env::var(ENVIRONMENT_API_KEY)
        .ok()
        .and_then(|value| normalize_api_key(&value).ok())
}

fn normalize_api_key(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(RecallError::InvalidInput(
            "Gemini API key cannot be empty".into(),
        ));
    }
    Ok(value.to_string())
}

fn resolve_api_key(environment: Option<&str>, stored: Option<&str>) -> Option<String> {
    environment.or(stored).map(str::to_owned)
}

fn cleanup_legacy_credentials(legacy_vault_path: &Path) {
    if let Err(error) = std::fs::remove_file(legacy_vault_path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(error = %error, "could not remove legacy Stronghold vault file");
        }
    } else {
        tracing::info!("legacy Stronghold vault file removed");
    }
    cleanup_legacy_vault_key();
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn cleanup_legacy_vault_key() {
    let entry = match credential_entry(LEGACY_VAULT_ACCOUNT) {
        Ok(entry) => entry,
        Err(error) => {
            tracing::warn!(error = %error, "could not access legacy Stronghold vault key");
            return;
        }
    };
    match entry.delete_credential() {
        Ok(()) => tracing::info!("legacy Stronghold vault key removed"),
        Err(keyring::Error::NoEntry) => {}
        Err(error) => {
            tracing::warn!(error = %error, "could not remove legacy Stronghold vault key");
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn cleanup_legacy_vault_key() {}

pub struct GeminiEmbeddingProvider {
    api_key: String,
    client: reqwest::Client,
    concurrency: Arc<Semaphore>,
    background_concurrency: Arc<Semaphore>,
    dimensions: usize,
    usage_catalog: Option<Arc<CatalogRepository>>,
}

impl GeminiEmbeddingProvider {
    async fn submit_async_embedding_file_batch(
        &self,
        display_name: &str,
        file_name: &str,
    ) -> Result<batch::ProviderBatchSubmission> {
        let body = serde_json::json!({
            "batch": {
                "model": format!("models/{MODEL_ID}"),
                "displayName": display_name,
                "inputConfig": {"fileName": file_name}
            }
        });
        self.submit_async_embedding_payload(body).await
    }

    async fn submit_async_embedding_batch(
        &self,
        display_name: &str,
        requests: &[batch::PreparedEmbeddingRequest],
    ) -> Result<batch::ProviderBatchSubmission> {
        let inlined_requests = requests
            .iter()
            .map(|request| {
                serde_json::json!({
                    "request": request.request,
                    "metadata": {"key": request.key}
                })
            })
            .collect::<Vec<_>>();
        let body = serde_json::json!({
            "batch": {
                "model": format!("models/{MODEL_ID}"),
                "displayName": display_name,
                "inputConfig": {"requests": {"requests": inlined_requests}}
            }
        });
        self.submit_async_embedding_payload(body).await
    }

    async fn submit_async_embedding_payload(
        &self,
        body: serde_json::Value,
    ) -> Result<batch::ProviderBatchSubmission> {
        let response = self
            .client
            .post(GEMINI_ASYNC_BATCH_EMBED_ENDPOINT)
            .header("x-goog-api-key", &self.api_key)
            .json(&body)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let message = response.text().await.unwrap_or_default();
            return Err(provider_error(status, &message));
        }
        let payload: serde_json::Value = response.json().await?;
        let name = ["/response/name", "/metadata/name", "/name"]
            .into_iter()
            .filter_map(|pointer| payload.pointer(pointer).and_then(|value| value.as_str()))
            .find(|name| name.starts_with("batches/"))
            .map(str::to_string);
        Ok(batch::ProviderBatchSubmission { name })
    }

    async fn upload_batch_jsonl(&self, path: &Path, title: &str) -> Result<UploadedFile> {
        self.upload_file(path, "application/jsonl", title).await
    }

    async fn download_async_embedding_results(
        &self,
        file_name: &str,
    ) -> Result<Vec<batch::ProviderBatchResult>> {
        if !file_name.starts_with("files/") {
            return Err(RecallError::InvalidInput(
                "invalid Gemini batch output file name".into(),
            ));
        }
        let response = self
            .client
            .get(format!(
                "https://generativelanguage.googleapis.com/download/v1beta/{file_name}:download?alt=media"
            ))
            .header("x-goog-api-key", &self.api_key)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let message = response.text().await.unwrap_or_default();
            return Err(provider_error(status, &message));
        }
        parse_embedding_results_jsonl(&response.bytes().await?)
    }

    async fn get_async_embedding_batch(&self, name: &str) -> Result<batch::ProviderBatchStatus> {
        if !name.starts_with("batches/") {
            return Err(RecallError::InvalidInput(
                "invalid Gemini embedding batch resource name".into(),
            ));
        }
        let response = self
            .client
            .get(format!("{GEMINI_API_ROOT}/{name}"))
            .header("x-goog-api-key", &self.api_key)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let message = response.text().await.unwrap_or_default();
            return Err(provider_error(status, &message));
        }
        parse_async_embedding_batch_status(response.json().await?)
    }

    async fn find_async_embedding_batch(
        &self,
        display_name: &str,
    ) -> Result<Option<batch::ProviderBatchSubmission>> {
        let mut page_token: Option<String> = None;
        loop {
            let mut request = self
                .client
                .get(format!("{GEMINI_API_ROOT}/batches"))
                .header("x-goog-api-key", &self.api_key)
                .query(&[("pageSize", "100")]);
            if let Some(token) = page_token.as_deref() {
                request = request.query(&[("pageToken", token)]);
            }
            let response = request.send().await?;
            let status = response.status();
            if !status.is_success() {
                let message = response.text().await.unwrap_or_default();
                return Err(provider_error(status, &message));
            }
            let payload: serde_json::Value = response.json().await?;
            if let Some(name) = payload
                .get("batches")
                .and_then(|value| value.as_array())
                .and_then(|batches| {
                    batches.iter().find(|job| {
                        job.get("displayName").and_then(|value| value.as_str())
                            == Some(display_name)
                    })
                })
                .and_then(|job| job.get("name").and_then(|value| value.as_str()))
                .filter(|name| name.starts_with("batches/"))
            {
                return Ok(Some(batch::ProviderBatchSubmission {
                    name: Some(name.to_string()),
                }));
            }
            page_token = payload
                .get("nextPageToken")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            if page_token.is_none() {
                return Ok(None);
            }
        }
    }

    async fn request(&self, request_kind: &'static str, parts: Vec<Part>) -> Result<Embedding> {
        self.request_many(request_kind, vec![parts])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| RecallError::Embedding("Gemini returned no embedding".into()))
    }

    async fn request_many(
        &self,
        request_kind: &'static str,
        parts_by_request: Vec<Vec<Part>>,
    ) -> Result<Vec<Embedding>> {
        if parts_by_request.is_empty() {
            return Ok(Vec::new());
        }
        let request_id = uuid::Uuid::new_v4();
        let request_started = std::time::Instant::now();
        let request_count = parts_by_request.len();
        let part_count = parts_by_request.iter().map(Vec::len).sum::<usize>();
        let inline_payload_bytes = parts_by_request
            .iter()
            .flatten()
            .filter_map(|part| part.inline_data.as_ref())
            .map(|inline| inline.data.len())
            .sum::<usize>();
        let has_file_reference = parts_by_request
            .iter()
            .flatten()
            .any(|part| part.file_data.is_some());
        let queue_started = std::time::Instant::now();
        let _background_permit = if request_kind == "query" {
            None
        } else {
            Some(self.background_concurrency.acquire().await.map_err(|_| {
                RecallError::Internal("background embedding request limiter closed".into())
            })?)
        };
        let _permit = self
            .concurrency
            .acquire()
            .await
            .map_err(|_| RecallError::Internal("embedding request limiter closed".into()))?;
        let queue_ms = queue_started.elapsed().as_millis();
        tracing::debug!(
            request_id = %request_id,
            request_kind,
            queue_ms,
            request_count,
            part_count,
            inline_payload_bytes,
            has_file_reference,
            dimensions = self.dimensions,
            "Gemini embedding request admitted"
        );
        let mut requests = parts_by_request
            .into_iter()
            .map(|parts| EmbedRequest {
                model: format!("models/{MODEL_ID}"),
                content: Content { parts },
                embed_content_config: EmbedContentConfig {
                    output_dimensionality: self.dimensions,
                    audio_track_extraction: false,
                },
            })
            .collect::<Vec<_>>();
        let (endpoint, request) = if requests.len() == 1 {
            (
                GEMINI_ENDPOINT,
                EmbedRequestPayload::Single(requests.pop().expect("one embedding request")),
            )
        } else {
            (
                GEMINI_BATCH_EMBED_ENDPOINT,
                EmbedRequestPayload::Batch(BatchEmbedRequest { requests }),
            )
        };

        let mut delay = Duration::from_millis(500);
        for attempt in 0..4 {
            let attempt_number = attempt + 1;
            let attempt_started = std::time::Instant::now();
            tracing::debug!(
                request_id = %request_id,
                request_kind,
                attempt = attempt_number,
                "Gemini HTTP attempt started"
            );
            let response = match self
                .client
                .post(endpoint)
                .header("x-goog-api-key", &self.api_key)
                .json(&request)
                .send()
                .await
            {
                Ok(response) => response,
                Err(error) => {
                    tracing::warn!(
                        request_id = %request_id,
                        request_kind,
                        attempt = attempt_number,
                        attempt_elapsed_ms = attempt_started.elapsed().as_millis(),
                        total_elapsed_ms = request_started.elapsed().as_millis(),
                        timeout = error.is_timeout(),
                        connect = error.is_connect(),
                        error = %error,
                        "Gemini HTTP attempt failed"
                    );
                    return Err(error.into());
                }
            };
            let status = response.status();
            let attempt_elapsed_ms = attempt_started.elapsed().as_millis();
            if status.is_success() {
                let payload: EmbedResponse = response.json().await?;
                let usage = payload.usage_metadata.clone();
                let mut values = payload.embeddings;
                if values.is_empty() {
                    values.extend(payload.embedding);
                }
                let validation = validate_embedding_batch(&values, request_count, self.dimensions);
                if let Err(error) = validation {
                    if attempt < 3 {
                        let jitter = Duration::from_millis(u64::from(rand::random::<u8>()));
                        let retry_delay = delay + jitter;
                        tracing::warn!(
                            request_id = %request_id,
                            request_kind,
                            attempt = attempt_number,
                            request_count,
                            retry_delay_ms = retry_delay.as_millis(),
                            error = %error,
                            "Gemini returned invalid embeddings; retrying"
                        );
                        tokio::time::sleep(retry_delay).await;
                        delay *= 2;
                        continue;
                    }
                    return Err(error);
                }
                tracing::info!(
                    request_id = %request_id,
                    request_kind,
                    attempt = attempt_number,
                    status = status.as_u16(),
                    queue_ms,
                    attempt_elapsed_ms,
                    total_elapsed_ms = request_started.elapsed().as_millis(),
                    request_count,
                    dimensions = self.dimensions,
                    "Gemini embedding request completed"
                );
                if let (Some(catalog), Some(usage)) = (&self.usage_catalog, usage) {
                    let tokens = usage.into_token_usage();
                    if let Err(error) = catalog.record_api_usage(
                        &request_id.to_string(),
                        request_kind,
                        "standard",
                        request_count,
                        &tokens,
                    ) {
                        tracing::warn!(error = %error, "could not record Gemini API usage");
                    }
                }
                return Ok(values
                    .into_iter()
                    .map(|values| Embedding {
                        values: values.values,
                        model: MODEL_ID.to_string(),
                        dimensions: self.dimensions,
                        prompt_version: PROMPT_VERSION,
                    })
                    .collect());
            }

            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .map(Duration::from_secs);
            let message = response.text().await.unwrap_or_default();
            match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    tracing::warn!(
                        request_id = %request_id,
                        request_kind,
                        attempt = attempt_number,
                        status = status.as_u16(),
                        attempt_elapsed_ms,
                        response_body_bytes = message.len(),
                        "Gemini embedding request rejected"
                    );
                    return Err(RecallError::Authentication(provider_message(
                        status, &message,
                    )));
                }
                StatusCode::TOO_MANY_REQUESTS if attempt == 3 => {
                    tracing::warn!(
                        request_id = %request_id,
                        request_kind,
                        attempt = attempt_number,
                        status = status.as_u16(),
                        total_elapsed_ms = request_started.elapsed().as_millis(),
                        response_body_bytes = message.len(),
                        "Gemini embedding request exhausted quota retries"
                    );
                    return Err(RecallError::Quota(provider_message(status, &message)));
                }
                StatusCode::TOO_MANY_REQUESTS
                | StatusCode::INTERNAL_SERVER_ERROR
                | StatusCode::BAD_GATEWAY
                | StatusCode::SERVICE_UNAVAILABLE
                | StatusCode::GATEWAY_TIMEOUT
                    if attempt < 3 =>
                {
                    let jitter = Duration::from_millis(u64::from(rand::random::<u8>()));
                    let retry_delay = retry_after.unwrap_or(delay + jitter);
                    tracing::warn!(
                        request_id = %request_id,
                        request_kind,
                        attempt = attempt_number,
                        status = status.as_u16(),
                        attempt_elapsed_ms,
                        retry_delay_ms = retry_delay.as_millis(),
                        retry_after_header = retry_after.is_some(),
                        response_body_bytes = message.len(),
                        "Gemini embedding request will retry"
                    );
                    tokio::time::sleep(retry_delay).await;
                    delay *= 2;
                }
                _ => {
                    tracing::warn!(
                        request_id = %request_id,
                        request_kind,
                        attempt = attempt_number,
                        status = status.as_u16(),
                        attempt_elapsed_ms,
                        response_body_bytes = message.len(),
                        "Gemini embedding request failed without retry"
                    );
                    return Err(RecallError::Embedding(provider_message(status, &message)));
                }
            }
        }
        Err(RecallError::Embedding(
            "Gemini request exhausted retries".into(),
        ))
    }

    async fn upload_file(&self, path: &Path, mime_type: &str, title: &str) -> Result<UploadedFile> {
        let upload_id = uuid::Uuid::new_v4();
        let upload_started = std::time::Instant::now();
        let size = tokio::fs::metadata(path).await?.len();
        tracing::info!(
            upload_id = %upload_id,
            size_bytes = size,
            mime_type,
            "Gemini file upload started"
        );
        let session_started = std::time::Instant::now();
        let start = self
            .client
            .post(GEMINI_FILES_ENDPOINT)
            .header("x-goog-api-key", &self.api_key)
            .header("x-goog-upload-protocol", "resumable")
            .header("x-goog-upload-command", "start")
            .header("x-goog-upload-header-content-length", size)
            .header("x-goog-upload-header-content-type", mime_type)
            .json(&UploadMetadata {
                file: UploadFileMetadata {
                    display_name: title,
                },
            })
            .send()
            .await?;
        let status = start.status();
        if !status.is_success() {
            let message = start.text().await.unwrap_or_default();
            tracing::warn!(
                upload_id = %upload_id,
                status = status.as_u16(),
                elapsed_ms = session_started.elapsed().as_millis(),
                response_body_bytes = message.len(),
                "Gemini file upload session creation failed"
            );
            return Err(provider_error(status, &message));
        }
        let upload_url = start
            .headers()
            .get("x-goog-upload-url")
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| RecallError::Embedding("Gemini returned no upload URL".into()))?
            .to_string();

        let file = tokio::fs::File::open(path).await?;
        let transfer_started = std::time::Instant::now();
        let response = self
            .client
            .post(upload_url)
            .header(reqwest::header::CONTENT_LENGTH, size)
            .header("x-goog-upload-offset", "0")
            .header("x-goog-upload-command", "upload, finalize")
            .body(reqwest::Body::wrap_stream(ReaderStream::new(file)))
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let message = response.text().await.unwrap_or_default();
            tracing::warn!(
                upload_id = %upload_id,
                status = status.as_u16(),
                elapsed_ms = transfer_started.elapsed().as_millis(),
                response_body_bytes = message.len(),
                "Gemini file upload transfer failed"
            );
            return Err(provider_error(status, &message));
        }
        let transfer_ms = transfer_started.elapsed().as_millis();
        let mut uploaded = response.json::<UploadedFileEnvelope>().await?.file;
        let activation_started = std::time::Instant::now();
        for poll in 0..30 {
            match uploaded.state.as_deref() {
                None | Some("ACTIVE") => {
                    tracing::info!(
                        upload_id = %upload_id,
                        elapsed_ms = upload_started.elapsed().as_millis(),
                        transfer_ms,
                        activation_ms = activation_started.elapsed().as_millis(),
                        processing_polls = poll,
                        "Gemini file upload became active"
                    );
                    return Ok(uploaded);
                }
                Some("FAILED") => {
                    tracing::warn!(
                        upload_id = %upload_id,
                        elapsed_ms = upload_started.elapsed().as_millis(),
                        processing_polls = poll,
                        "Gemini file processing failed"
                    );
                    return Err(RecallError::Embedding(
                        "Gemini could not process the uploaded media".into(),
                    ));
                }
                _ => {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    uploaded = self.get_uploaded_file(&uploaded.name).await?;
                }
            }
        }
        Err(RecallError::Embedding(
            "Gemini media processing timed out".into(),
        ))
    }

    async fn get_uploaded_file(&self, name: &str) -> Result<UploadedFile> {
        let response = self
            .client
            .get(format!("{GEMINI_API_ROOT}/{name}"))
            .header("x-goog-api-key", &self.api_key)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let message = response.text().await.unwrap_or_default();
            return Err(provider_error(status, &message));
        }
        Ok(response.json().await?)
    }

    async fn delete_uploaded_file(&self, name: &str) {
        let started = std::time::Instant::now();
        if let Err(error) = self
            .client
            .delete(format!("{GEMINI_API_ROOT}/{name}"))
            .header("x-goog-api-key", &self.api_key)
            .send()
            .await
        {
            tracing::warn!(error = %error, "could not delete temporary Gemini media file");
        } else {
            tracing::debug!(
                elapsed_ms = started.elapsed().as_millis(),
                "temporary Gemini media file deleted"
            );
        }
    }
}

fn parse_async_embedding_batch_status(
    payload: serde_json::Value,
) -> Result<batch::ProviderBatchStatus> {
    let state = payload
        .get("state")
        .and_then(|value| value.as_str())
        .ok_or_else(|| RecallError::Embedding("Gemini batch response has no state".into()))?;
    let state = match state {
        "BATCH_STATE_PENDING" | "JOB_STATE_PENDING" | "JOB_STATE_QUEUED" => {
            batch::ProviderBatchState::Pending
        }
        "BATCH_STATE_RUNNING" | "JOB_STATE_RUNNING" => batch::ProviderBatchState::Running,
        "BATCH_STATE_SUCCEEDED" | "JOB_STATE_SUCCEEDED" => batch::ProviderBatchState::Succeeded,
        "BATCH_STATE_FAILED" | "JOB_STATE_FAILED" => batch::ProviderBatchState::Failed,
        "BATCH_STATE_CANCELLED" | "JOB_STATE_CANCELLED" => batch::ProviderBatchState::Canceled,
        "BATCH_STATE_EXPIRED" | "JOB_STATE_EXPIRED" => batch::ProviderBatchState::Expired,
        other => {
            return Err(RecallError::Embedding(format!(
                "Gemini returned unknown batch state {other}"
            )))
        }
    };
    let responses = payload
        .pointer("/output/inlinedResponses/inlinedResponses")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let mut results = Vec::with_capacity(responses.len());
    for response in responses {
        let key = response
            .pointer("/metadata/key")
            .and_then(|value| value.as_str())
            .ok_or_else(|| RecallError::Embedding("batch result has no request key".into()))?;
        let values = response
            .pointer("/response/embedding/values")
            .and_then(|value| value.as_array())
            .map(|values| {
                values
                    .iter()
                    .map(|value| {
                        value.as_f64().map(|value| value as f32).ok_or_else(|| {
                            RecallError::Embedding("batch vector contains a non-number".into())
                        })
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?;
        let error = response
            .pointer("/error/message")
            .and_then(|value| value.as_str())
            .map(str::to_string);
        let usage = response
            .pointer("/response/usageMetadata")
            .cloned()
            .and_then(|value| serde_json::from_value::<EmbeddingUsageMetadata>(value).ok())
            .map(EmbeddingUsageMetadata::into_token_usage);
        results.push(batch::ProviderBatchResult {
            key: key.to_string(),
            values,
            error,
            usage,
        });
    }
    let error = payload
        .pointer("/error/message")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    Ok(batch::ProviderBatchStatus {
        state,
        results,
        output_file_name: payload
            .pointer("/output/responsesFile")
            .or_else(|| payload.pointer("/dest/fileName"))
            .and_then(|value| value.as_str())
            .map(str::to_string),
        error,
    })
}

fn parse_embedding_results_jsonl(bytes: &[u8]) -> Result<Vec<batch::ProviderBatchResult>> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| RecallError::Embedding(format!("batch output is not UTF-8: {error}")))?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let value: serde_json::Value = serde_json::from_str(line).map_err(|error| {
                RecallError::Embedding(format!("invalid batch output JSONL: {error}"))
            })?;
            let key = value
                .get("key")
                .and_then(|value| value.as_str())
                .ok_or_else(|| RecallError::Embedding("batch output line has no key".into()))?;
            let values = value
                .pointer("/response/embedding/values")
                .and_then(|value| value.as_array())
                .map(|values| {
                    values
                        .iter()
                        .map(|value| {
                            value.as_f64().map(|value| value as f32).ok_or_else(|| {
                                RecallError::Embedding("batch vector contains a non-number".into())
                            })
                        })
                        .collect::<Result<Vec<_>>>()
                })
                .transpose()?;
            let error = value
                .pointer("/error/message")
                .or_else(|| value.pointer("/response/error/message"))
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let usage = value
                .pointer("/response/usageMetadata")
                .cloned()
                .and_then(|value| serde_json::from_value::<EmbeddingUsageMetadata>(value).ok())
                .map(EmbeddingUsageMetadata::into_token_usage);
            Ok(batch::ProviderBatchResult {
                key: key.to_string(),
                values,
                error,
                usage,
            })
        })
        .collect()
}

fn gemini_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .build()?)
}

#[async_trait]
impl EmbeddingProvider for GeminiEmbeddingProvider {
    async fn embed_query(&self, query: &str) -> Result<Embedding> {
        let query = query.trim();
        if query.is_empty() {
            return Err(RecallError::InvalidInput(
                "Search query cannot be empty".into(),
            ));
        }
        tracing::debug!(
            query_chars = query.chars().count(),
            "query embedding requested"
        );
        self.request(
            "query",
            vec![Part::text(format!("task: search result | query: {query}"))],
        )
        .await
    }

    async fn embed_metadata(&self, title: &str, document: &str) -> Result<Embedding> {
        tracing::debug!(
            title_chars = title.chars().count(),
            document_chars = document.chars().count(),
            "metadata embedding requested"
        );
        self.request(
            "metadata",
            vec![Part::text(format!("title: {title} | text: {document}"))],
        )
        .await
    }

    async fn embed_metadata_batch(
        &self,
        requests: &[MetadataEmbeddingRequest],
    ) -> Result<Vec<Embedding>> {
        self.request_many(
            "metadata_batch",
            requests
                .iter()
                .map(|request| {
                    vec![Part::text(format!(
                        "title: {} | text: {}",
                        request.title, request.document
                    ))]
                })
                .collect(),
        )
        .await
    }

    async fn embed_media(&self, path: &Path, mime_type: &str, title: &str) -> Result<Embedding> {
        let instruction = Part::text(format!(
            "title: {title} | text: Visual media from a personal library."
        ));
        let media_size = tokio::fs::metadata(path).await?.len();
        if media_size <= MAX_INLINE_MEDIA_BYTES {
            let bytes = tokio::fs::read(path).await?;
            return self
                .request(
                    "media_inline",
                    vec![
                        instruction,
                        Part::inline(mime_type.to_string(), STANDARD.encode(bytes)),
                    ],
                )
                .await;
        }

        let uploaded = self.upload_file(path, mime_type, title).await?;
        let result = self
            .request(
                "media_file",
                vec![
                    instruction,
                    Part::file(mime_type.to_string(), uploaded.uri.clone()),
                ],
            )
            .await;
        self.delete_uploaded_file(&uploaded.name).await;
        result
    }

    async fn embed_media_batch(
        &self,
        requests: &[MediaEmbeddingRequest],
    ) -> Result<Vec<Embedding>> {
        let mut batch = Vec::with_capacity(requests.len());
        for request in requests {
            let bytes = tokio::fs::read(&request.path).await?;
            batch.push(vec![
                Part::text(format!(
                    "title: {} | text: Visual media from a personal library.",
                    request.title
                )),
                Part::inline(request.mime_type.clone(), STANDARD.encode(bytes)),
            ]);
        }
        self.request_many("media_batch", batch).await
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EmbedRequest {
    model: String,
    content: Content,
    embed_content_config: EmbedContentConfig,
}

#[derive(Serialize)]
struct BatchEmbedRequest {
    requests: Vec<EmbedRequest>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum EmbedRequestPayload {
    Single(EmbedRequest),
    Batch(BatchEmbedRequest),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EmbedContentConfig {
    output_dimensionality: usize,
    audio_track_extraction: bool,
}

#[derive(Serialize)]
struct Content {
    parts: Vec<Part>,
}

#[derive(Serialize)]
struct Part {
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inline_data: Option<InlineData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_data: Option<FileData>,
}

impl Part {
    fn text(value: String) -> Self {
        Self {
            text: Some(value),
            inline_data: None,
            file_data: None,
        }
    }

    fn inline(mime_type: String, data: String) -> Self {
        Self {
            text: None,
            inline_data: Some(InlineData { mime_type, data }),
            file_data: None,
        }
    }

    fn file(mime_type: String, file_uri: String) -> Self {
        Self {
            text: None,
            inline_data: None,
            file_data: Some(FileData {
                mime_type,
                file_uri,
            }),
        }
    }
}

#[derive(Serialize)]
struct InlineData {
    mime_type: String,
    data: String,
}

#[derive(Serialize)]
struct FileData {
    mime_type: String,
    file_uri: String,
}

#[derive(Serialize)]
struct UploadMetadata<'a> {
    file: UploadFileMetadata<'a>,
}

#[derive(Serialize)]
struct UploadFileMetadata<'a> {
    display_name: &'a str,
}

#[derive(Deserialize)]
struct UploadedFileEnvelope {
    file: UploadedFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadedFile {
    name: String,
    uri: String,
    #[serde(default)]
    state: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmbedResponse {
    #[serde(default)]
    embeddings: Vec<EmbeddingValues>,
    #[serde(default)]
    embedding: Option<EmbeddingValues>,
    #[serde(default)]
    usage_metadata: Option<EmbeddingUsageMetadata>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmbeddingUsageMetadata {
    #[serde(default)]
    prompt_token_count: u64,
    #[serde(default)]
    prompt_token_details: Vec<ModalityTokenCount>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModalityTokenCount {
    modality: String,
    token_count: u64,
}

impl EmbeddingUsageMetadata {
    fn into_token_usage(self) -> ApiTokenUsage {
        let mut usage = ApiTokenUsage::default();
        for detail in self.prompt_token_details {
            match detail.modality.as_str() {
                "TEXT" => usage.text_tokens += detail.token_count,
                "IMAGE" => usage.image_tokens += detail.token_count,
                "AUDIO" => usage.audio_tokens += detail.token_count,
                "VIDEO" => usage.video_tokens += detail.token_count,
                _ => usage.other_tokens += detail.token_count,
            }
        }
        let detailed = usage.text_tokens
            + usage.image_tokens
            + usage.audio_tokens
            + usage.video_tokens
            + usage.other_tokens;
        if self.prompt_token_count > detailed {
            usage.other_tokens += self.prompt_token_count - detailed;
        }
        usage
    }
}

#[derive(Deserialize)]
struct EmbeddingValues {
    values: Vec<f32>,
}

fn validate_embedding(values: &[f32], expected_dimensions: usize) -> Result<()> {
    if values.len() != expected_dimensions {
        return Err(RecallError::Embedding(format!(
            "Gemini returned {} dimensions; expected {expected_dimensions}",
            values.len()
        )));
    }
    if values.iter().any(|value| !value.is_finite()) {
        return Err(RecallError::Embedding(
            "Gemini returned a non-finite vector value".into(),
        ));
    }
    Ok(())
}

fn validate_embedding_batch(
    embeddings: &[EmbeddingValues],
    expected_count: usize,
    expected_dimensions: usize,
) -> Result<()> {
    if embeddings.len() != expected_count {
        return Err(RecallError::Embedding(format!(
            "Gemini returned {} embeddings; expected {expected_count}",
            embeddings.len()
        )));
    }
    for embedding in embeddings {
        validate_embedding(&embedding.values, expected_dimensions)?;
    }
    Ok(())
}

fn provider_message(status: StatusCode, body: &str) -> String {
    let summary = body.chars().take(500).collect::<String>();
    format!("Gemini request failed ({status}): {summary}")
}

fn provider_error(status: StatusCode, body: &str) -> RecallError {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            RecallError::Authentication(provider_message(status, body))
        }
        StatusCode::TOO_MANY_REQUESTS => RecallError::Quota(provider_message(status, body)),
        _ => RecallError::Embedding(provider_message(status, body)),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{atomic::AtomicUsize, Mutex};

    use super::*;
    use crate::config::DEFAULT_EMBEDDING_DIMENSIONS;

    #[test]
    fn credential_values_are_trimmed_and_blank_values_are_rejected() {
        assert_eq!(
            normalize_api_key("  fixture-key\r\n").unwrap(),
            "fixture-key"
        );
        assert!(normalize_api_key(" \t\r\n").is_err());
    }

    #[test]
    fn environment_credential_takes_precedence_over_stored_credential() {
        assert_eq!(
            resolve_api_key(Some("environment"), Some("stored")).as_deref(),
            Some("environment")
        );
        assert_eq!(
            resolve_api_key(None, Some("stored")).as_deref(),
            Some("stored")
        );
        assert_eq!(resolve_api_key(None, None), None);
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    #[ignore = "writes and removes a temporary OS credential"]
    fn live_os_credential_store_round_trip() {
        let account = format!("diagnostic-{}", uuid::Uuid::new_v4());
        let entry = credential_entry(&account).unwrap();
        let started = std::time::Instant::now();
        let result = (|| {
            entry.set_secret(b"temporary-diagnostic-value")?;
            assert_eq!(entry.get_secret()?, b"temporary-diagnostic-value");
            Ok::<_, keyring::Error>(())
        })();
        let _ = entry.delete_credential();
        result.unwrap();
        println!(
            "OS credential round trip: {} ms",
            started.elapsed().as_millis()
        );
    }

    #[test]
    fn validates_dimensions_and_finite_values() {
        assert!(validate_embedding(
            &vec![0.0; DEFAULT_EMBEDDING_DIMENSIONS],
            DEFAULT_EMBEDDING_DIMENSIONS
        )
        .is_ok());
        assert!(validate_embedding(&[0.0; 10], DEFAULT_EMBEDDING_DIMENSIONS).is_err());
        let mut invalid = vec![0.0; DEFAULT_EMBEDDING_DIMENSIONS];
        invalid[5] = f32::NAN;
        assert!(validate_embedding(&invalid, DEFAULT_EMBEDDING_DIMENSIONS).is_err());
    }

    #[test]
    fn request_uses_current_embed_content_config_shape() {
        let request = EmbedRequest {
            model: format!("models/{MODEL_ID}"),
            content: Content {
                parts: vec![Part::text("fixture".into())],
            },
            embed_content_config: EmbedContentConfig {
                output_dimensionality: 1_536,
                audio_track_extraction: false,
            },
        };
        let json = serde_json::to_value(request).unwrap();
        assert_eq!(json["embedContentConfig"]["outputDimensionality"], 1_536);
        assert_eq!(json["embedContentConfig"]["audioTrackExtraction"], false);
        assert!(json.get("output_dimensionality").is_none());
    }

    #[test]
    fn batch_request_keeps_inputs_as_separate_embed_requests() {
        let request = EmbedRequestPayload::Batch(BatchEmbedRequest {
            requests: vec!["first", "second"]
                .into_iter()
                .map(|text| EmbedRequest {
                    model: format!("models/{MODEL_ID}"),
                    content: Content {
                        parts: vec![Part::text(text.into())],
                    },
                    embed_content_config: EmbedContentConfig {
                        output_dimensionality: 768,
                        audio_track_extraction: false,
                    },
                })
                .collect(),
        });

        let json = serde_json::to_value(request).unwrap();
        assert_eq!(json["requests"].as_array().unwrap().len(), 2);
        assert_eq!(json["requests"][0]["content"]["parts"][0]["text"], "first");
        assert_eq!(json["requests"][1]["content"]["parts"][0]["text"], "second");
    }

    #[test]
    fn async_batch_status_preserves_request_keys_and_item_errors() {
        let status = parse_async_embedding_batch_status(serde_json::json!({
            "state": "BATCH_STATE_SUCCEEDED",
            "output": {"inlinedResponses": {"inlinedResponses": [
                {
                    "metadata": {"key": "unit-1"},
                    "response": {"embedding": {"values": [1.0, 2.0]}}
                },
                {
                    "metadata": {"key": "unit-2"},
                    "error": {"message": "unsupported input"}
                }
            ]}}
        }))
        .unwrap();
        assert_eq!(status.state, batch::ProviderBatchState::Succeeded);
        assert_eq!(status.results[0].key, "unit-1");
        assert_eq!(status.results[0].values.as_deref(), Some(&[1.0, 2.0][..]));
        assert_eq!(status.results[1].key, "unit-2");
        assert_eq!(
            status.results[1].error.as_deref(),
            Some("unsupported input")
        );
    }

    #[test]
    fn async_batch_status_and_jsonl_parser_support_file_outputs() {
        let status = parse_async_embedding_batch_status(serde_json::json!({
            "state": "BATCH_STATE_SUCCEEDED",
            "output": {"responsesFile": "files/result-42"}
        }))
        .unwrap();
        assert_eq!(status.output_file_name.as_deref(), Some("files/result-42"));
        assert!(status.results.is_empty());

        let results = parse_embedding_results_jsonl(
            br#"{"key":"unit-1","response":{"embedding":{"values":[1.0,2.0]}}}
{"key":"unit-2","error":{"message":"bad input"}}
"#,
        )
        .unwrap();
        assert_eq!(results[0].key, "unit-1");
        assert_eq!(results[0].values.as_deref(), Some(&[1.0, 2.0][..]));
        assert_eq!(results[1].error.as_deref(), Some("bad input"));
    }

    struct RecordingBatchProvider {
        batch_calls: AtomicUsize,
        batch_sizes: Mutex<Vec<usize>>,
        media_batch_calls: AtomicUsize,
        media_batch_sizes: Mutex<Vec<usize>>,
    }

    #[async_trait]
    impl EmbeddingProvider for RecordingBatchProvider {
        async fn embed_query(&self, _query: &str) -> Result<Embedding> {
            unreachable!()
        }

        async fn embed_metadata(&self, _title: &str, _document: &str) -> Result<Embedding> {
            unreachable!("the batching wrapper should call embed_metadata_batch")
        }

        async fn embed_metadata_batch(
            &self,
            requests: &[MetadataEmbeddingRequest],
        ) -> Result<Vec<Embedding>> {
            self.batch_calls.fetch_add(1, Ordering::SeqCst);
            self.batch_sizes.lock().unwrap().push(requests.len());
            Ok(requests
                .iter()
                .map(|_| Embedding {
                    values: vec![0.0; DEFAULT_EMBEDDING_DIMENSIONS],
                    model: MODEL_ID.into(),
                    dimensions: DEFAULT_EMBEDDING_DIMENSIONS,
                    prompt_version: PROMPT_VERSION,
                })
                .collect())
        }

        async fn embed_media(
            &self,
            _path: &Path,
            _mime_type: &str,
            _title: &str,
        ) -> Result<Embedding> {
            unreachable!()
        }

        async fn embed_media_batch(
            &self,
            requests: &[MediaEmbeddingRequest],
        ) -> Result<Vec<Embedding>> {
            self.media_batch_calls.fetch_add(1, Ordering::SeqCst);
            self.media_batch_sizes.lock().unwrap().push(requests.len());
            Ok(requests
                .iter()
                .map(|_| Embedding {
                    values: vec![0.0; DEFAULT_EMBEDDING_DIMENSIONS],
                    model: MODEL_ID.into(),
                    dimensions: DEFAULT_EMBEDDING_DIMENSIONS,
                    prompt_version: PROMPT_VERSION,
                })
                .collect())
        }
    }

    #[tokio::test]
    async fn concurrent_metadata_is_coalesced_into_one_provider_batch() {
        let direct = Arc::new(RecordingBatchProvider {
            batch_calls: AtomicUsize::new(0),
            batch_sizes: Mutex::new(Vec::new()),
            media_batch_calls: AtomicUsize::new(0),
            media_batch_sizes: Mutex::new(Vec::new()),
        });
        let provider = Arc::new(BatchingEmbeddingProvider::new(direct.clone()));
        let mut tasks = tokio::task::JoinSet::new();
        for index in 0..4 {
            let provider = provider.clone();
            tasks.spawn(async move {
                provider
                    .embed_metadata(&format!("title {index}"), "document")
                    .await
            });
        }
        while let Some(result) = tasks.join_next().await {
            result.unwrap().unwrap();
        }

        assert_eq!(direct.batch_calls.load(Ordering::SeqCst), 1);
        assert_eq!(*direct.batch_sizes.lock().unwrap(), vec![4]);
    }

    #[tokio::test]
    async fn concurrent_small_images_are_coalesced_without_aggregation() {
        let directory = tempfile::tempdir().unwrap();
        let direct = Arc::new(RecordingBatchProvider {
            batch_calls: AtomicUsize::new(0),
            batch_sizes: Mutex::new(Vec::new()),
            media_batch_calls: AtomicUsize::new(0),
            media_batch_sizes: Mutex::new(Vec::new()),
        });
        let provider = Arc::new(BatchingEmbeddingProvider::new(direct.clone()));
        let mut tasks = tokio::task::JoinSet::new();
        for index in 0..4 {
            let path = directory.path().join(format!("image-{index}.png"));
            image::RgbImage::new(8, 8).save(&path).unwrap();
            let provider = provider.clone();
            tasks.spawn(async move {
                provider
                    .embed_media(&path, "image/png", &format!("image {index}"))
                    .await
            });
        }
        while let Some(result) = tasks.join_next().await {
            result.unwrap().unwrap();
        }

        assert_eq!(direct.media_batch_calls.load(Ordering::SeqCst), 1);
        assert_eq!(*direct.media_batch_sizes.lock().unwrap(), vec![4]);
    }

    struct ConcurrentMediaBatchProvider {
        active: AtomicUsize,
        peak: AtomicUsize,
        calls: AtomicUsize,
    }

    #[async_trait]
    impl EmbeddingProvider for ConcurrentMediaBatchProvider {
        async fn embed_query(&self, _query: &str) -> Result<Embedding> {
            unreachable!()
        }

        async fn embed_metadata(&self, _title: &str, _document: &str) -> Result<Embedding> {
            unreachable!()
        }

        async fn embed_media(
            &self,
            _path: &Path,
            _mime_type: &str,
            _title: &str,
        ) -> Result<Embedding> {
            unreachable!()
        }

        async fn embed_media_batch(
            &self,
            requests: &[MediaEmbeddingRequest],
        ) -> Result<Vec<Embedding>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(50)).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            Ok(requests
                .iter()
                .map(|_| Embedding {
                    values: vec![0.0; DEFAULT_EMBEDDING_DIMENSIONS],
                    model: MODEL_ID.into(),
                    dimensions: DEFAULT_EMBEDDING_DIMENSIONS,
                    prompt_version: PROMPT_VERSION,
                })
                .collect())
        }
    }

    #[tokio::test]
    async fn full_image_micro_batches_are_dispatched_concurrently() {
        let directory = tempfile::tempdir().unwrap();
        let direct = Arc::new(ConcurrentMediaBatchProvider {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
        });
        let provider = Arc::new(BatchingEmbeddingProvider::new(direct.clone()));
        let mut tasks = tokio::task::JoinSet::new();
        for index in 0..(MAX_IMAGE_EMBED_BATCH_SIZE * 2) {
            let path = directory.path().join(format!("image-{index}.png"));
            image::RgbImage::new(8, 8).save(&path).unwrap();
            let provider = provider.clone();
            tasks.spawn(async move {
                provider
                    .embed_media(&path, "image/png", &format!("image {index}"))
                    .await
            });
        }
        while let Some(result) = tasks.join_next().await {
            result.unwrap().unwrap();
        }

        assert_eq!(direct.calls.load(Ordering::SeqCst), 2);
        assert_eq!(direct.peak.load(Ordering::SeqCst), 2);
    }
    struct DelayedBatchProvider {
        delay: Duration,
        single_calls: AtomicUsize,
        batch_calls: AtomicUsize,
    }

    impl DelayedBatchProvider {
        fn embedding() -> Embedding {
            Embedding {
                values: vec![0.0; DEFAULT_EMBEDDING_DIMENSIONS],
                model: MODEL_ID.into(),
                dimensions: DEFAULT_EMBEDDING_DIMENSIONS,
                prompt_version: PROMPT_VERSION,
            }
        }
    }

    #[async_trait]
    impl EmbeddingProvider for DelayedBatchProvider {
        async fn embed_query(&self, _query: &str) -> Result<Embedding> {
            unreachable!()
        }

        async fn embed_metadata(&self, _title: &str, _document: &str) -> Result<Embedding> {
            self.single_calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            Ok(Self::embedding())
        }

        async fn embed_metadata_batch(
            &self,
            requests: &[MetadataEmbeddingRequest],
        ) -> Result<Vec<Embedding>> {
            self.batch_calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            Ok(requests.iter().map(|_| Self::embedding()).collect())
        }

        async fn embed_media(
            &self,
            _path: &Path,
            _mime_type: &str,
            _title: &str,
        ) -> Result<Embedding> {
            unreachable!()
        }
    }

    #[tokio::test]
    #[ignore = "synthetic throughput benchmark; writes JSON when RECALL_BENCHMARK_OUTPUT is set"]
    async fn benchmark_metadata_microbatch_throughput() {
        let item_count = 64;
        let delay = Duration::from_millis(10);
        let direct = Arc::new(DelayedBatchProvider {
            delay,
            single_calls: AtomicUsize::new(0),
            batch_calls: AtomicUsize::new(0),
        });

        let sequential_started = std::time::Instant::now();
        for index in 0..item_count {
            direct
                .embed_metadata(&format!("title {index}"), "document")
                .await
                .unwrap();
        }
        let sequential_ms = sequential_started.elapsed().as_secs_f64() * 1_000.0;

        let batched = Arc::new(BatchingEmbeddingProvider::new(direct.clone()));
        let batched_started = std::time::Instant::now();
        let mut tasks = tokio::task::JoinSet::new();
        for index in 0..item_count {
            let batched = batched.clone();
            tasks.spawn(async move {
                batched
                    .embed_metadata(&format!("title {index}"), "document")
                    .await
            });
        }
        while let Some(result) = tasks.join_next().await {
            result.unwrap().unwrap();
        }
        let batched_ms = batched_started.elapsed().as_secs_f64() * 1_000.0;
        let report = serde_json::json!({
            "benchmark": "metadata_microbatch",
            "items": item_count,
            "simulatedRequestLatencyMs": delay.as_millis(),
            "maxBatchSize": MAX_METADATA_EMBED_BATCH_SIZE,
            "batchWindowMs": METADATA_EMBED_BATCH_WINDOW_MS,
            "sequentialMs": sequential_ms,
            "batchedMs": batched_ms,
            "speedup": sequential_ms / batched_ms,
            "singleCalls": direct.single_calls.load(Ordering::SeqCst),
            "batchCalls": direct.batch_calls.load(Ordering::SeqCst),
        });
        println!("{report}");
        if let Ok(output) = std::env::var("RECALL_BENCHMARK_OUTPUT") {
            let output = PathBuf::from(output);
            if let Some(parent) = output.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        }
        assert!(batched_ms < sequential_ms);
        assert_eq!(
            direct.batch_calls.load(Ordering::SeqCst),
            item_count / MAX_METADATA_EMBED_BATCH_SIZE
        );
    }

    #[tokio::test]
    #[ignore = "requires an explicit RECALL_GEMINI_API_KEY and makes a real provider request"]
    async fn live_gemini_embedding_2_returns_configured_dimensions() {
        let api_key = std::env::var("RECALL_GEMINI_API_KEY")
            .expect("set RECALL_GEMINI_API_KEY for the opt-in live test");
        let provider = GeminiEmbeddingProvider {
            api_key,
            client: gemini_client().unwrap(),
            concurrency: Arc::new(Semaphore::new(1)),
            background_concurrency: Arc::new(Semaphore::new(1)),
            dimensions: DEFAULT_EMBEDDING_DIMENSIONS,
            usage_catalog: None,
        };
        let embedding = provider
            .embed_query("sunset over a quiet beach")
            .await
            .unwrap();
        assert_eq!(embedding.values.len(), DEFAULT_EMBEDDING_DIMENSIONS);
        assert!(embedding.values.iter().all(|value| value.is_finite()));
    }

    #[tokio::test]
    #[ignore = "requires RECALL_GEMINI_API_KEY, creates and polls a real Gemini Batch API job"]
    async fn live_gemini_async_embedding_batch_round_trip() {
        let api_key = std::env::var("RECALL_GEMINI_API_KEY")
            .expect("set RECALL_GEMINI_API_KEY for the opt-in live test");
        let provider = GeminiEmbeddingProvider {
            api_key,
            client: gemini_client().unwrap(),
            concurrency: Arc::new(Semaphore::new(1)),
            background_concurrency: Arc::new(Semaphore::new(1)),
            dimensions: DEFAULT_EMBEDDING_DIMENSIONS,
            usage_catalog: None,
        };
        let display_name = format!("recall-live-contract-{}", uuid::Uuid::new_v4());
        let requests = ["red fox in snow", "palm trees on a tropical beach"]
            .into_iter()
            .enumerate()
            .map(|(index, text)| batch::PreparedEmbeddingRequest {
                key: format!("fixture-{index}"),
                request: serde_json::json!({
                    "model": format!("models/{MODEL_ID}"),
                    "content": {"parts": [{"text": format!("title: fixture | text: {text}")}]},
                    "embedContentConfig": {
                        "outputDimensionality": DEFAULT_EMBEDDING_DIMENSIONS,
                        "audioTrackExtraction": false
                    }
                }),
            })
            .collect::<Vec<_>>();
        let submission = provider
            .submit_async_embedding_batch(&display_name, &requests)
            .await
            .unwrap();
        let mut provider_name = submission.name;
        for _ in 0..120 {
            if provider_name.is_none() {
                provider_name = provider
                    .find_async_embedding_batch(&display_name)
                    .await
                    .unwrap()
                    .and_then(|submission| submission.name);
            }
            if let Some(name) = provider_name.as_deref() {
                let status = provider.get_async_embedding_batch(name).await.unwrap();
                match status.state {
                    batch::ProviderBatchState::Succeeded => {
                        assert_eq!(status.results.len(), requests.len());
                        for result in status.results {
                            validate_embedding(
                                result.values.as_deref().expect("successful embedding"),
                                DEFAULT_EMBEDDING_DIMENSIONS,
                            )
                            .unwrap();
                        }
                        return;
                    }
                    batch::ProviderBatchState::Failed
                    | batch::ProviderBatchState::Canceled
                    | batch::ProviderBatchState::Expired => {
                        panic!("Gemini batch did not succeed: {:?}", status.error)
                    }
                    batch::ProviderBatchState::Pending | batch::ProviderBatchState::Running => {}
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        panic!("Gemini batch did not complete within ten minutes");
    }

    #[tokio::test]
    #[ignore = "requires RECALL_GEMINI_API_KEY and makes real cross-modal quality requests"]
    async fn live_gemini_image_retrieval_quality_smoke() {
        fn cosine(left: &[f32], right: &[f32]) -> f64 {
            let (mut dot, mut left_norm, mut right_norm) = (0.0, 0.0, 0.0);
            for (left, right) in left.iter().zip(right) {
                let left = f64::from(*left);
                let right = f64::from(*right);
                dot += left * right;
                left_norm += left * left;
                right_norm += right * right;
            }
            dot / (left_norm.sqrt() * right_norm.sqrt())
        }

        let api_key = std::env::var("RECALL_GEMINI_API_KEY")
            .expect("set RECALL_GEMINI_API_KEY for the opt-in live test");
        let provider = GeminiEmbeddingProvider {
            api_key,
            client: gemini_client().unwrap(),
            concurrency: Arc::new(Semaphore::new(2)),
            background_concurrency: Arc::new(Semaphore::new(2)),
            dimensions: DEFAULT_EMBEDDING_DIMENSIONS,
            usage_catalog: None,
        };
        let gallery = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("test-data")
            .join("sample-gallery");
        let fixtures = [
            ("01_red_fox_snow.jpg", "red fox standing in snow"),
            (
                "03_thailand_tropical_beach_palms.jpg",
                "tropical beach with palm trees",
            ),
            ("08_apollo_11_astronaut_moon.jpg", "astronaut on the moon"),
        ];
        let media_started = std::time::Instant::now();
        let media = provider
            .embed_media_batch(
                &fixtures
                    .iter()
                    .map(|(name, _)| MediaEmbeddingRequest {
                        path: gallery.join(name),
                        mime_type: "image/jpeg".into(),
                        title: "fixture".into(),
                    })
                    .collect::<Vec<_>>(),
            )
            .await
            .unwrap();
        let media_ms = media_started.elapsed().as_secs_f64() * 1_000.0;
        let query_started = std::time::Instant::now();
        let mut correct = 0usize;
        let mut rankings = Vec::new();
        for (expected, (_, query)) in fixtures.iter().enumerate() {
            let query_embedding = provider.embed_query(query).await.unwrap();
            let mut scores = media
                .iter()
                .enumerate()
                .map(|(index, embedding)| {
                    (index, cosine(&query_embedding.values, &embedding.values))
                })
                .collect::<Vec<_>>();
            scores.sort_by(|left, right| right.1.total_cmp(&left.1));
            correct += usize::from(scores[0].0 == expected);
            rankings.push(serde_json::json!({
                "query": query,
                "expectedIndex": expected,
                "rankedIndexes": scores.iter().map(|score| score.0).collect::<Vec<_>>(),
                "scores": scores.iter().map(|score| score.1).collect::<Vec<_>>()
            }));
        }
        let report = serde_json::json!({
            "benchmark": "live_image_retrieval_quality",
            "dimensions": DEFAULT_EMBEDDING_DIMENSIONS,
            "fixtureCount": fixtures.len(),
            "recallAt1": correct as f64 / fixtures.len() as f64,
            "mediaBatchMs": media_ms,
            "queryMs": query_started.elapsed().as_secs_f64() * 1_000.0,
            "rankings": rankings
        });
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        if let Ok(output) = std::env::var("RECALL_QUALITY_BENCHMARK_OUTPUT") {
            std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        }
        assert_eq!(correct, fixtures.len(), "{report}");
    }
}
