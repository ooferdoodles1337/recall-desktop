use serde::Serialize;

pub type Result<T> = std::result::Result<T, RecallError>;

#[derive(Debug, thiserror::Error)]
pub enum RecallError {
    #[error("Database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("Filesystem error: {0}")]
    Filesystem(#[from] std::io::Error),
    #[error("Clipboard error: {0}")]
    Clipboard(String),
    #[error("Network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("Unsupported media: {0}")]
    UnsupportedMedia(String),
    #[error("Metadata error: {0}")]
    Metadata(String),
    #[error("Thumbnail error: {0}")]
    Thumbnail(String),
    #[error("Embedding provider error: {0}")]
    Embedding(String),
    #[error("Authentication failed: {0}")]
    Authentication(String),
    #[error("Provider quota exceeded: {0}")]
    Quota(String),
    #[error("Operation canceled")]
    OperationCanceled,
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Internal error: {0}")]
    Internal(String),
}

impl RecallError {
    fn details(&self) -> (&'static str, &'static str, bool) {
        match self {
            Self::Database(_) => ("database_error", "Catalog unavailable", true),
            Self::Filesystem(_) => ("filesystem_error", "File access failed", true),
            Self::Clipboard(_) => ("clipboard_error", "Clipboard unavailable", true),
            Self::Network(_) => ("network_error", "Network request failed", true),
            Self::UnsupportedMedia(_) => ("unsupported_media", "Unsupported media", false),
            Self::Metadata(_) => ("metadata_error", "Metadata could not be read", true),
            Self::Thumbnail(_) => ("thumbnail_error", "Thumbnail could not be created", true),
            Self::Embedding(_) => ("embedding_error", "Semantic processing failed", true),
            Self::Authentication(_) => ("authentication_error", "Gemini access is invalid", false),
            Self::Quota(_) => ("quota_error", "Gemini quota is unavailable", true),
            Self::OperationCanceled => ("operation_canceled", "Operation canceled", false),
            Self::InvalidInput(_) => ("invalid_input", "Check the supplied value", false),
            Self::NotFound(_) => ("not_found", "Item not found", false),
            Self::Internal(_) => ("internal_error", "Recall encountered an error", true),
        }
    }

    pub fn public_message(&self) -> String {
        match self {
            Self::Database(_) => "The local catalog could not be updated. Please retry.".into(),
            Self::Filesystem(_) => {
                "Recall could not access this file or folder. Check its permissions and retry."
                    .into()
            }
            Self::Clipboard(_) => "The clipboard is busy or unavailable. Retry the copy.".into(),
            Self::Network(_) => {
                "Gemini could not be reached. Check the connection and retry.".into()
            }
            Self::UnsupportedMedia(message)
            | Self::Metadata(message)
            | Self::Thumbnail(message) => message.clone(),
            Self::Embedding(_) => {
                "Gemini could not create a search vector for this item. Retry later.".into()
            }
            Self::Authentication(_) => {
                "The saved Gemini API key was rejected. Replace it in Settings.".into()
            }
            Self::Quota(_) => {
                "Gemini rate or quota limits were reached. Wait and retry indexing.".into()
            }
            Self::OperationCanceled => "The operation was canceled.".into(),
            Self::InvalidInput(message) => message.clone(),
            Self::NotFound(_) => "The requested item is no longer available.".into(),
            Self::Internal(_) => "Recall encountered an unexpected error. Please retry.".into(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FrontendError<'a> {
    code: &'static str,
    title: &'static str,
    message: String,
    retryable: bool,
    #[serde(skip)]
    _marker: std::marker::PhantomData<&'a ()>,
}

impl Serialize for RecallError {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let (code, title, retryable) = self.details();
        FrontendError {
            code,
            title,
            message: self.public_message(),
            retryable,
            _marker: std::marker::PhantomData,
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_classification_is_stable() {
        assert!(RecallError::Quota("details".into()).details().2);
        assert!(
            RecallError::Network(reqwest::Client::new().get("not a URL").build().unwrap_err())
                .details()
                .2
        );
        assert!(!RecallError::Authentication("details".into()).details().2);
        assert!(!RecallError::InvalidInput("details".into()).details().2);
    }

    #[test]
    fn provider_details_are_not_exposed_to_frontend() {
        let error = RecallError::Authentication("secret provider response".into());
        assert!(!error.public_message().contains("secret provider response"));
    }
}
