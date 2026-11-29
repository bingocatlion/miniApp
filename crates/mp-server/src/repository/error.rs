//! Repository 错误类型

use crate::errors::ErrorCode;
use thiserror::Error;

/// Repository 层错误
#[derive(Debug, Error)]
pub enum RepositoryError {
    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Already exists: {0}")]
    AlreadyExists(String),

    #[error("Connection error: {0}")]
    Connection(String),

    #[error("Query error: {0}")]
    Query(String),

    #[error("Configuration error: {0}")]
    Configuration(String),

    #[error("Serialization error: {0}")]
    Serialization(String),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

impl From<RepositoryError> for ErrorCode {
    fn from(err: RepositoryError) -> Self {
        match err {
            RepositoryError::NotFound(_) => ErrorCode::ResourceNotFound,
            RepositoryError::AlreadyExists(_) => ErrorCode::UserExists,
            RepositoryError::Connection(_) => ErrorCode::General,
            RepositoryError::Query(_) => ErrorCode::General,
            RepositoryError::Configuration(_) => ErrorCode::General,
            RepositoryError::Serialization(_) => ErrorCode::General,
            RepositoryError::Validation(_) => ErrorCode::InvalidParams,
            RepositoryError::Internal(_) => ErrorCode::General,
        }
    }
}

#[cfg(feature = "diesel-backend")]
impl From<diesel::result::Error> for RepositoryError {
    fn from(err: diesel::result::Error) -> Self {
        match err {
            diesel::result::Error::NotFound => {
                RepositoryError::NotFound("Record not found".to_string())
            }
            diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::UniqueViolation,
                info,
            ) => RepositoryError::AlreadyExists(info.message().to_string()),
            _ => RepositoryError::Query(err.to_string()),
        }
    }
}

#[cfg(feature = "diesel-backend")]
impl From<diesel::r2d2::PoolError> for RepositoryError {
    fn from(err: diesel::r2d2::PoolError) -> Self {
        RepositoryError::Connection(err.to_string())
    }
}

#[cfg(feature = "scylla-backend")]
impl From<scylla::errors::ExecutionError> for RepositoryError {
    fn from(err: scylla::errors::ExecutionError) -> Self {
        RepositoryError::Query(err.to_string())
    }
}

impl From<serde_json::Error> for RepositoryError {
    fn from(err: serde_json::Error) -> Self {
        RepositoryError::Serialization(err.to_string())
    }
}

#[cfg(feature = "im")]
impl From<mp_im::push::endpoint_contract::EndpointStoreError> for RepositoryError {
    /// Preserves the host's repository error categories for shared endpoint operations.
    fn from(error: mp_im::push::endpoint_contract::EndpointStoreError) -> Self {
        use mp_im::push::endpoint_contract::EndpointStoreError;
        match error {
            EndpointStoreError::NotFound(reason) => Self::NotFound(reason),
            EndpointStoreError::AlreadyExists(reason) => Self::AlreadyExists(reason),
            EndpointStoreError::Connection(reason) => Self::Connection(reason),
            EndpointStoreError::Query(reason) => Self::Query(reason),
            EndpointStoreError::Configuration(reason) => Self::Configuration(reason),
            EndpointStoreError::Serialization(reason) => Self::Serialization(reason),
            EndpointStoreError::Validation(reason) => Self::Validation(reason),
            EndpointStoreError::Internal(reason) => Self::Internal(reason),
        }
    }
}

#[cfg(all(feature = "im", feature = "diesel-backend"))]
impl From<mp_im::envelope::EnvelopeStorageError> for RepositoryError {
    /// Preserves the platform repository error contract for shared IM operations.
    fn from(error: mp_im::envelope::EnvelopeStorageError) -> Self {
        use mp_im::envelope::EnvelopeStorageError;

        match error {
            EnvelopeStorageError::Validation(reason) => Self::Validation(reason),
            EnvelopeStorageError::Serialization(reason) => Self::Serialization(reason),
            EnvelopeStorageError::Internal(reason) => Self::Internal(reason),
            EnvelopeStorageError::Database(error) => error.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_repository_error_display() {
        let err = RepositoryError::NotFound("User not found".to_string());
        assert_eq!(err.to_string(), "Not found: User not found");

        let err = RepositoryError::AlreadyExists("Email already exists".to_string());
        assert_eq!(err.to_string(), "Already exists: Email already exists");

        let err = RepositoryError::Connection("Connection refused".to_string());
        assert_eq!(err.to_string(), "Connection error: Connection refused");

        let err = RepositoryError::Query("Syntax error".to_string());
        assert_eq!(err.to_string(), "Query error: Syntax error");

        let err = RepositoryError::Configuration("Missing config".to_string());
        assert_eq!(err.to_string(), "Configuration error: Missing config");

        let err = RepositoryError::Serialization("Invalid JSON".to_string());
        assert_eq!(err.to_string(), "Serialization error: Invalid JSON");

        let err = RepositoryError::Validation("Invalid email".to_string());
        assert_eq!(err.to_string(), "Validation error: Invalid email");

        let err = RepositoryError::Internal("Unexpected error".to_string());
        assert_eq!(err.to_string(), "Internal error: Unexpected error");
    }

    #[test]
    fn test_repository_error_to_error_code() {
        assert_eq!(
            ErrorCode::from(RepositoryError::NotFound("test".to_string())),
            ErrorCode::ResourceNotFound
        );

        assert_eq!(
            ErrorCode::from(RepositoryError::AlreadyExists("test".to_string())),
            ErrorCode::UserExists
        );

        assert_eq!(
            ErrorCode::from(RepositoryError::Connection("test".to_string())),
            ErrorCode::General
        );

        assert_eq!(
            ErrorCode::from(RepositoryError::Query("test".to_string())),
            ErrorCode::General
        );

        assert_eq!(
            ErrorCode::from(RepositoryError::Configuration("test".to_string())),
            ErrorCode::General
        );

        assert_eq!(
            ErrorCode::from(RepositoryError::Serialization("test".to_string())),
            ErrorCode::General
        );

        assert_eq!(
            ErrorCode::from(RepositoryError::Validation("test".to_string())),
            ErrorCode::InvalidParams
        );

        assert_eq!(
            ErrorCode::from(RepositoryError::Internal("test".to_string())),
            ErrorCode::General
        );
    }

    #[test]
    fn test_from_serde_json_error() {
        let json_err = serde_json::from_str::<serde_json::Value>("invalid json").unwrap_err();
        let repo_err = RepositoryError::from(json_err);

        match repo_err {
            RepositoryError::Serialization(msg) => {
                assert!(msg.contains("expected"));
            }
            _ => panic!("Expected Serialization error"),
        }
    }
}
