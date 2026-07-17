use std::{fmt, path::PathBuf, str::FromStr, sync::Arc};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    catalog::CatalogRepository,
    config::MODEL_ID,
    domain::EmbeddingKind,
    embed::CredentialService,
    error::{RecallError, Result},
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AsyncMetadataEmbeddingInput {
    pub embedding_unit_row_id: i64,
    pub key: String,
    pub kind: EmbeddingKind,
    pub input_hash: String,
    pub title: String,
    pub document: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreparedEmbeddingRequest {
    pub key: String,
    pub request: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderBatchSubmission {
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderBatchState {
    Pending,
    Running,
    Succeeded,
    Failed,
    Canceled,
    Expired,
}

#[derive(Debug, Clone)]
pub struct ProviderBatchResult {
    pub key: String,
    pub values: Option<Vec<f32>>,
    pub error: Option<String>,
    pub usage: Option<crate::catalog::ApiTokenUsage>,
}

#[derive(Debug, Clone)]
pub struct ProviderBatchStatus {
    pub state: ProviderBatchState,
    pub results: Vec<ProviderBatchResult>,
    pub output_file_name: Option<String>,
    pub error: Option<String>,
}

pub struct EmbeddingBatchCoordinator {
    catalog: Arc<CatalogRepository>,
    credentials: Arc<CredentialService>,
    #[allow(dead_code)] // Used by the opt-in JSONL Batch API experiment path.
    work_directory: PathBuf,
}

impl EmbeddingBatchCoordinator {
    pub fn new(
        catalog: Arc<CatalogRepository>,
        credentials: Arc<CredentialService>,
        work_directory: PathBuf,
    ) -> Result<Self> {
        std::fs::create_dir_all(&work_directory)?;
        Ok(Self {
            catalog,
            credentials,
            work_directory,
        })
    }

    pub fn recover_interrupted_submissions(&self) -> Result<usize> {
        let jobs = self.catalog.recoverable_embedding_batches()?;
        let mut uncertain = 0;
        for job in jobs {
            if job.state == EmbeddingBatchState::Submitting {
                self.catalog.transition_embedding_batch(
                    job.id,
                    EmbeddingBatchState::Uncertain,
                    Some("Recall closed before the provider acknowledged batch submission"),
                )?;
                uncertain += 1;
            }
        }
        Ok(uncertain)
    }

    pub fn list_jobs(&self) -> Result<Vec<EmbeddingBatchJob>> {
        self.catalog.list_embedding_batches()
    }

    pub async fn reconcile_once(&self) -> Result<usize> {
        let jobs = self.catalog.recoverable_embedding_batches()?;
        if jobs.is_empty() || !self.credentials.configured().await {
            return Ok(0);
        }
        let provider = self.credentials.provider().await?;
        let mut updated = 0;
        for job in jobs {
            let provider_name = if let Some(name) = job.provider_job_name.clone() {
                name
            } else if job.state == EmbeddingBatchState::Uncertain {
                let Some(submission) = provider
                    .find_async_embedding_batch(&job.display_name)
                    .await?
                else {
                    continue;
                };
                let Some(provider_name) = submission.name else {
                    continue;
                };
                self.catalog
                    .mark_embedding_batch_submitted(job.id, &provider_name, None)?;
                updated += 1;
                provider_name
            } else {
                continue;
            };
            if !matches!(
                job.state,
                EmbeddingBatchState::Submitted
                    | EmbeddingBatchState::Running
                    | EmbeddingBatchState::Uncertain
            ) {
                continue;
            }
            let status = provider.get_async_embedding_batch(&provider_name).await?;
            match status.state {
                ProviderBatchState::Pending => {}
                ProviderBatchState::Running => {
                    self.catalog.transition_embedding_batch(
                        job.id,
                        EmbeddingBatchState::Running,
                        None,
                    )?;
                    updated += 1;
                }
                ProviderBatchState::Succeeded => {
                    self.catalog.transition_embedding_batch(
                        job.id,
                        EmbeddingBatchState::Succeeded,
                        None,
                    )?;
                    let results = if let Some(output_file_name) = status.output_file_name.as_deref()
                    {
                        provider
                            .download_async_embedding_results(output_file_name)
                            .await?
                    } else {
                        status.results
                    };
                    self.import_inline_results(job.id, &results)?;
                    if let Some(input_file_name) = job.input_file_name.as_deref() {
                        provider.delete_uploaded_file(input_file_name).await;
                    }
                    if let Some(output_file_name) = status.output_file_name.as_deref() {
                        provider.delete_uploaded_file(output_file_name).await;
                    }
                    updated += 1;
                }
                ProviderBatchState::Failed
                | ProviderBatchState::Canceled
                | ProviderBatchState::Expired => {
                    let next = match status.state {
                        ProviderBatchState::Failed => EmbeddingBatchState::Failed,
                        ProviderBatchState::Canceled => EmbeddingBatchState::Canceled,
                        ProviderBatchState::Expired => EmbeddingBatchState::Expired,
                        _ => unreachable!(),
                    };
                    self.catalog.transition_embedding_batch(
                        job.id,
                        next,
                        status.error.as_deref(),
                    )?;
                    self.catalog.fail_embedding_batch_items(
                        job.id,
                        status
                            .error
                            .as_deref()
                            .unwrap_or("Gemini batch did not complete"),
                    )?;
                    updated += 1;
                }
            }
        }
        Ok(updated)
    }

    fn import_inline_results(&self, job_id: Uuid, results: &[ProviderBatchResult]) -> Result<()> {
        self.catalog
            .transition_embedding_batch(job_id, EmbeddingBatchState::Importing, None)?;
        let by_key = results
            .iter()
            .map(|result| (result.key.as_str(), result))
            .collect::<std::collections::HashMap<_, _>>();
        for item in self.catalog.embedding_batch_items(job_id)? {
            let Some(unit_row_id) = item.embedding_unit_row_id else {
                self.catalog
                    .mark_embedding_batch_item(job_id, item.ordinal, "stale", None)?;
                continue;
            };
            if !self
                .catalog
                .embedding_unit_accepts_result(unit_row_id, &item.input_hash)?
            {
                self.catalog
                    .mark_embedding_batch_item(job_id, item.ordinal, "stale", None)?;
                continue;
            }
            let Some(result) = by_key.get(item.request_key.as_str()) else {
                self.catalog.mark_embedding_batch_item(
                    job_id,
                    item.ordinal,
                    "failed",
                    Some("provider returned no result for request key"),
                )?;
                continue;
            };
            if let Some(usage) = result.usage.as_ref() {
                if let Err(error) = self.catalog.record_api_usage(
                    &format!("batch:{job_id}:{}", item.request_key),
                    "async_batch",
                    "batch",
                    1,
                    usage,
                ) {
                    tracing::warn!(error = %error, "could not record Gemini batch API usage");
                }
            }
            if let Some(error) = result.error.as_deref() {
                self.catalog
                    .mark_embedding_unit_failed(unit_row_id, error)?;
                self.catalog.mark_embedding_batch_item(
                    job_id,
                    item.ordinal,
                    "failed",
                    Some(error),
                )?;
                continue;
            }
            let values = result.values.as_deref().ok_or_else(|| {
                RecallError::Embedding("batch result has neither embedding nor error".into())
            })?;
            super::validate_embedding(values, self.catalog.embedding_dimensions())?;
            self.catalog
                .store_unit_embedding(unit_row_id, item.kind, &item.input_hash, values)?;
            self.catalog.refresh_media_status_for_unit(unit_row_id)?;
            self.catalog
                .mark_embedding_batch_item(job_id, item.ordinal, "imported", None)?;
        }
        self.catalog
            .transition_embedding_batch(job_id, EmbeddingBatchState::Completed, None)?;
        Ok(())
    }

    pub async fn submit_metadata_inline(
        &self,
        inputs: &[AsyncMetadataEmbeddingInput],
        strategy_version: u32,
        dimensions: usize,
    ) -> Result<EmbeddingBatchJob> {
        let prepared = prepare_metadata_requests(inputs, dimensions);
        let fingerprint = fingerprint_requests(&prepared)?;
        let items = inputs
            .iter()
            .map(|input| EmbeddingBatchItemInput {
                embedding_unit_row_id: input.embedding_unit_row_id,
                request_key: input.key.clone(),
                kind: input.kind,
                input_hash: input.input_hash.clone(),
            })
            .collect::<Vec<_>>();
        let mut job = self.catalog.create_embedding_batch(
            EmbeddingBatchMode::Inline,
            &fingerprint,
            strategy_version,
            &items,
        )?;
        if job.state != EmbeddingBatchState::Preparing {
            return Ok(job);
        }
        let provider = self.credentials.provider().await?;
        job = self.catalog.transition_embedding_batch(
            job.id,
            EmbeddingBatchState::Submitting,
            None,
        )?;
        match provider
            .submit_async_embedding_batch(&job.display_name, &prepared)
            .await
        {
            Ok(submission) => {
                if let Some(provider_name) = submission.name {
                    self.catalog
                        .mark_embedding_batch_submitted(job.id, &provider_name, None)
                } else {
                    self.catalog.transition_embedding_batch(
                        job.id,
                        EmbeddingBatchState::Uncertain,
                        Some(
                            "Gemini accepted the batch; waiting for its batch resource to become discoverable",
                        ),
                    )
                }
            }
            Err(error) => {
                let _ = self.catalog.transition_embedding_batch(
                    job.id,
                    EmbeddingBatchState::Uncertain,
                    Some(&error.to_string()),
                );
                Err(error)
            }
        }
    }

    #[allow(dead_code)]
    pub fn prepare_metadata_jsonl(
        &self,
        inputs: &[AsyncMetadataEmbeddingInput],
        dimensions: usize,
        name: &str,
    ) -> Result<PathBuf> {
        let requests = prepare_metadata_requests(inputs, dimensions);
        let path = self.work_directory.join(format!("{name}.jsonl"));
        let temporary = self.work_directory.join(format!("{name}.jsonl.tmp"));
        let mut writer = std::io::BufWriter::new(std::fs::File::create(&temporary)?);
        for request in &requests {
            write_jsonl_line(&mut writer, &request.key, &request.request)?;
        }
        std::io::Write::flush(&mut writer)?;
        drop(writer);
        std::fs::rename(&temporary, &path)?;
        Ok(path)
    }

    pub async fn submit_metadata_jsonl(
        &self,
        inputs: &[AsyncMetadataEmbeddingInput],
        strategy_version: u32,
        dimensions: usize,
    ) -> Result<EmbeddingBatchJob> {
        let prepared = prepare_metadata_requests(inputs, dimensions);
        let fingerprint = fingerprint_requests(&prepared)?;
        let items = inputs
            .iter()
            .map(|input| EmbeddingBatchItemInput {
                embedding_unit_row_id: input.embedding_unit_row_id,
                request_key: input.key.clone(),
                kind: input.kind,
                input_hash: input.input_hash.clone(),
            })
            .collect::<Vec<_>>();
        let mut job = self.catalog.create_embedding_batch(
            EmbeddingBatchMode::Jsonl,
            &fingerprint,
            strategy_version,
            &items,
        )?;
        if job.state != EmbeddingBatchState::Preparing {
            return Ok(job);
        }
        let path = self.prepare_metadata_jsonl(inputs, dimensions, &job.id.to_string())?;
        let provider = self.credentials.provider().await?;
        job = self.catalog.transition_embedding_batch(
            job.id,
            EmbeddingBatchState::Submitting,
            None,
        )?;
        let uploaded = match provider.upload_batch_jsonl(&path, &job.display_name).await {
            Ok(uploaded) => uploaded,
            Err(error) => {
                self.catalog.transition_embedding_batch(
                    job.id,
                    EmbeddingBatchState::Failed,
                    Some(&error.to_string()),
                )?;
                self.catalog
                    .fail_embedding_batch_items(job.id, &error.public_message())?;
                return Err(error);
            }
        };
        let _ = tokio::fs::remove_file(&path).await;
        match provider
            .submit_async_embedding_file_batch(&job.display_name, &uploaded.name)
            .await
        {
            Ok(submission) => {
                if let Some(provider_name) = submission.name {
                    self.catalog.mark_embedding_batch_submitted(
                        job.id,
                        &provider_name,
                        Some(&uploaded.name),
                    )
                } else {
                    self.catalog.transition_embedding_batch(
                        job.id,
                        EmbeddingBatchState::Uncertain,
                        Some("Gemini accepted the JSONL batch; waiting for its resource"),
                    )
                }
            }
            Err(error) => {
                let _ = self.catalog.transition_embedding_batch(
                    job.id,
                    EmbeddingBatchState::Uncertain,
                    Some(&error.to_string()),
                );
                Err(error)
            }
        }
    }
}

pub fn prepare_metadata_requests(
    inputs: &[AsyncMetadataEmbeddingInput],
    dimensions: usize,
) -> Vec<PreparedEmbeddingRequest> {
    inputs
        .iter()
        .map(|input| PreparedEmbeddingRequest {
            key: input.key.clone(),
            request: serde_json::json!({
                "model": format!("models/{MODEL_ID}"),
                "content": {"parts": [{
                    "text": format!("title: {} | text: {}", input.title, input.document)
                }]},
                "embedContentConfig": {
                    "outputDimensionality": dimensions,
                    "audioTrackExtraction": false
                }
            }),
        })
        .collect()
}

pub fn fingerprint_requests(requests: &[PreparedEmbeddingRequest]) -> Result<String> {
    let bytes = serde_json::to_vec(requests)
        .map_err(|error| RecallError::Internal(format!("could not fingerprint batch: {error}")))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddingBatchMode {
    Inline,
    Jsonl,
}

impl EmbeddingBatchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inline => "inline",
            Self::Jsonl => "jsonl",
        }
    }
}

impl FromStr for EmbeddingBatchMode {
    type Err = RecallError;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "inline" => Ok(Self::Inline),
            "jsonl" => Ok(Self::Jsonl),
            _ => Err(RecallError::Internal(format!(
                "unknown embedding batch mode: {value}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddingBatchState {
    Preparing,
    Submitting,
    Submitted,
    Running,
    Succeeded,
    Failed,
    Canceled,
    Expired,
    Importing,
    Completed,
    Uncertain,
}

impl EmbeddingBatchState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Submitting => "submitting",
            Self::Submitted => "submitted",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Expired => "expired",
            Self::Importing => "importing",
            Self::Completed => "completed",
            Self::Uncertain => "uncertain",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Failed | Self::Canceled | Self::Expired | Self::Completed
        )
    }

    pub fn can_transition_to(self, next: Self) -> bool {
        if self == next {
            return true;
        }
        match self {
            Self::Preparing => matches!(next, Self::Submitting | Self::Failed | Self::Canceled),
            Self::Submitting => matches!(next, Self::Submitted | Self::Uncertain | Self::Failed),
            Self::Uncertain => matches!(next, Self::Submitted | Self::Failed | Self::Canceled),
            Self::Submitted | Self::Running => matches!(
                next,
                Self::Running | Self::Succeeded | Self::Failed | Self::Canceled | Self::Expired
            ),
            Self::Succeeded => matches!(next, Self::Importing | Self::Failed),
            Self::Importing => matches!(next, Self::Completed | Self::Failed),
            Self::Failed | Self::Canceled | Self::Expired | Self::Completed => false,
        }
    }
}

impl FromStr for EmbeddingBatchState {
    type Err = RecallError;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "preparing" => Ok(Self::Preparing),
            "submitting" => Ok(Self::Submitting),
            "submitted" => Ok(Self::Submitted),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "canceled" => Ok(Self::Canceled),
            "expired" => Ok(Self::Expired),
            "importing" => Ok(Self::Importing),
            "completed" => Ok(Self::Completed),
            "uncertain" => Ok(Self::Uncertain),
            _ => Err(RecallError::Internal(format!(
                "unknown embedding batch state: {value}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingBatchItemInput {
    pub embedding_unit_row_id: i64,
    pub request_key: String,
    pub kind: EmbeddingKind,
    pub input_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingBatchItem {
    pub ordinal: usize,
    pub embedding_unit_row_id: Option<i64>,
    pub request_key: String,
    pub kind: EmbeddingKind,
    pub input_hash: String,
    pub status: String,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingBatchJob {
    pub id: Uuid,
    pub provider_job_name: Option<String>,
    pub display_name: String,
    pub mode: EmbeddingBatchMode,
    pub state: EmbeddingBatchState,
    pub model: String,
    pub dimensions: usize,
    pub prompt_version: u32,
    pub strategy_version: u32,
    pub request_count: usize,
    pub request_fingerprint: String,
    pub input_file_name: Option<String>,
    pub output_file_name: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Serialize)]
#[allow(dead_code)]
pub struct JsonlEmbeddingRequest<'a, T: Serialize> {
    pub key: &'a str,
    pub request: &'a T,
}

#[allow(dead_code)]
pub fn write_jsonl_line<T: Serialize>(
    writer: &mut impl std::io::Write,
    key: &str,
    request: &T,
) -> Result<()> {
    serde_json::to_writer(&mut *writer, &JsonlEmbeddingRequest { key, request }).map_err(
        |error| RecallError::Internal(format!("could not serialize batch JSONL: {error}")),
    )?;
    writer.write_all(b"\n")?;
    Ok(())
}

impl fmt::Display for EmbeddingBatchState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonl_keeps_stable_key_and_one_request_per_line() {
        let mut output = Vec::new();
        write_jsonl_line(
            &mut output,
            "unit-42",
            &serde_json::json!({"content": {"parts": [{"text": "hello"}]}}),
        )
        .unwrap();
        let line: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(line["key"], "unit-42");
        assert_eq!(line["request"]["content"]["parts"][0]["text"], "hello");
        assert_eq!(output.iter().filter(|byte| **byte == b'\n').count(), 1);
    }

    #[test]
    fn only_finished_failure_or_import_states_are_terminal() {
        assert!(EmbeddingBatchState::Completed.is_terminal());
        assert!(EmbeddingBatchState::Failed.is_terminal());
        assert!(!EmbeddingBatchState::Uncertain.is_terminal());
        assert!(!EmbeddingBatchState::Succeeded.is_terminal());
        assert!(EmbeddingBatchState::Submitting.can_transition_to(EmbeddingBatchState::Uncertain));
        assert!(EmbeddingBatchState::Succeeded.can_transition_to(EmbeddingBatchState::Importing));
        assert!(!EmbeddingBatchState::Completed.can_transition_to(EmbeddingBatchState::Running));
    }
}
