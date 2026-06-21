//! Embedding providers.
//!
//! `Embedder` is the seam: today it is backed by Gemini over HTTP, but the
//! trait lets us drop in a local model (e.g. an ONNX CLIP variant) later
//! without changing the indexer or search code.

use serde::Deserialize;

use crate::error::{AppError, Result};

pub trait Embedder {
    /// Embed a text query/document into a dense vector.
    async fn embed_text(&self, text: &str) -> Result<Vec<f32>>;
}

/// Gemini embeddings via the Generative Language REST API.
pub struct GeminiEmbedder {
    api_key: String,
    model: String,
    client: reqwest::Client,
}

impl GeminiEmbedder {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: "text-embedding-004".to_string(),
            client: reqwest::Client::new(),
        }
    }
}

#[derive(Deserialize)]
struct EmbedResponse {
    embedding: EmbedValues,
}

#[derive(Deserialize)]
struct EmbedValues {
    values: Vec<f32>,
}

impl Embedder for GeminiEmbedder {
    async fn embed_text(&self, text: &str) -> Result<Vec<f32>> {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:embedContent?key={}",
            self.model, self.api_key
        );
        let body = serde_json::json!({
            "model": format!("models/{}", self.model),
            "content": { "parts": [{ "text": text }] }
        });

        let resp = self.client.post(url).json(&body).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let msg = resp.text().await.unwrap_or_default();
            return Err(AppError::Other(format!(
                "gemini embed failed ({status}): {msg}"
            )));
        }

        let parsed: EmbedResponse = resp.json().await?;
        Ok(parsed.embedding.values)
    }
}
