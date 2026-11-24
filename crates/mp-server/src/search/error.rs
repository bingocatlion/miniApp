use thiserror::Error;

#[derive(Debug, Error)]
pub enum SearchError {
    #[error("Connection failed: {0}")]
    ConnectionError(String),

    #[error("Authentication failed: {0}")]
    AuthenticationError(String),

    #[error("Invalid schema: {0}")]
    InvalidSchemaError(String),

    #[error("invalid search filter")]
    InvalidFilter,

    #[error("Index not found: {0}")]
    IndexNotFoundError(String),

    #[error("Index already exists: {0}")]
    IndexAlreadyExistsError(String),

    #[error("Document not found: index={index}, id={id}")]
    DocumentNotFoundError { index: String, id: String },

    #[error("Engine API error: {code} - {message}")]
    EngineApiError { code: u16, message: String },

    #[error("Unsupported feature: {feature} (engine={engine})")]
    UnsupportedFeature { feature: String, engine: String },

    #[error("Embedding error: {provider} - {message}")]
    EmbeddingError { provider: String, message: String },

    #[error("Vector dimension mismatch: expected {expected}, got {actual}")]
    VectorDimensionMismatch { expected: usize, actual: usize },

    #[error("Unsupported language: {0}")]
    UnsupportedLanguage(String),

    #[error("Configuration error: {0}")]
    ConfigError(String),

    #[error("Serialization error: {0}")]
    SerializationError(String),

    #[error("Search document is {actual_bytes} bytes, exceeding the limit of {max_bytes} bytes")]
    DocumentTooLarge {
        actual_bytes: usize,
        max_bytes: usize,
    },

    #[error("Timeout: operation took longer than {timeout_ms}ms")]
    TimeoutError { timeout_ms: u64 },

    #[error("Unknown error: {0}")]
    Unknown(String),
}

pub type SearchResult<T> = Result<T, SearchError>;

impl From<&SearchError> for crate::errors::ErrorCode {
    /// Maps search failures at the API boundary while preserving invalid input.
    fn from(error: &SearchError) -> Self {
        match error {
            SearchError::InvalidFilter => Self::InvalidParams,
            _ => Self::SearchUnavailable,
        }
    }
}
