//! Canonical SDK error data for native and browser bindings.

use std::fmt;

use serde::Serialize;
use serde_json::Value;

use crate::{platform_error::code_metadata, LocalErrorInfo, RetryClass, SdkError};

/// A service rejection or a failure classified by the SDK.
#[derive(Clone, PartialEq, Serialize)]
pub struct SdkErrorRecord {
    /// Numeric code, including service codes newer than this client.
    pub code: i32,
    /// Stable localization key supplied by the service or SDK dictionary.
    pub error_key: String,
    /// Text for presentation to the user.
    pub message: String,
    /// Service correlation identifier, if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Structured details supplied by the service or SDK operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    /// Retryable flag. The caller still applies the operation's replay policy.
    pub retryable: bool,
    /// Catalog recovery class.
    pub retry_class: RetryClass,
}

impl SdkErrorRecord {
    /// Creates a canonical record for a classified failure without server-provided data.
    /// The success code is mapped to the generic failure code.
    pub fn from_code(code: i32) -> Self {
        let code = if code == 0 { 1000 } else { code };
        let (error_key, message, retryable, retry_class) = match LocalErrorInfo::for_code(code) {
            Some(info) => (
                info.error_key,
                info.message("en-US"),
                info.retryable,
                info.retry_class,
            ),
            None => {
                let (key, retryable, retry_class) =
                    code_metadata(code).unwrap_or(("error.general", false, RetryClass::R0));
                (key, "platform SDK operation failed", retryable, retry_class)
            }
        };
        Self {
            code,
            error_key: error_key.into(),
            message: message.into(),
            request_id: None,
            details: None,
            retryable,
            retry_class,
        }
    }

    /// Serializes the record for hosts that receive a JSON failure body.
    pub fn to_json(&self) -> String {
        serde_json::json!(self).to_string()
    }
}

impl From<SdkError> for SdkErrorRecord {
    /// Keeps upstream records intact and classifies local errors without exposing diagnostic text.
    fn from(error: SdkError) -> Self {
        match error {
            SdkError::Platform(record) => *record,
            SdkError::Api { code, .. } => Self::from_code(code),
            SdkError::InvalidInput(_) | SdkError::Validation(_) => Self::from_code(1001),
            SdkError::NotFound(_) => Self::from_code(1002),
            SdkError::PermissionDenied(_) => Self::from_code(1103),
            other => Self::from_code(other.local_error().map_or(1000, |info| info.code)),
        }
    }
}

impl From<crate::errors::SdkError> for SdkErrorRecord {
    /// Uses the same catalog and record as the platform host after classifying a protocol error.
    fn from(error: crate::errors::SdkError) -> Self {
        SdkError::from(error).into()
    }
}

impl fmt::Display for SdkErrorRecord {
    /// Writes a safe summary for logs and error chains.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "platform request rejected (code {})", self.code)
    }
}

impl fmt::Debug for SdkErrorRecord {
    /// Reports classification without exposing the response's text or details.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SdkErrorRecord")
            .field("code", &self.code)
            .field("retry_class", &self.retry_class)
            .finish_non_exhaustive()
    }
}

impl std::error::Error for SdkErrorRecord {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both source error families share the same safe public transport classification.
    #[test]
    fn normalizes_host_and_protocol_transport_errors_to_the_same_record() {
        use crate::errors::SdkError as ProtocolError;

        for (host, protocol, code, key) in [
            (
                SdkError::NetworkError("private host URL".into()),
                ProtocolError::ConnectionError("private protocol URL".into()),
                9001,
                "sdk.network_unreachable",
            ),
            (
                SdkError::Timeout,
                ProtocolError::RpcTimeout,
                9002,
                "sdk.timeout",
            ),
            (
                SdkError::StorageError("private filesystem path".into()),
                ProtocolError::DatabaseError("private database path".into()),
                9020,
                "sdk.storage_error",
            ),
        ] {
            let record = SdkErrorRecord::from(host);
            assert_eq!(record, SdkErrorRecord::from(protocol));
            assert_eq!(record.code, code);
            assert_eq!(record.error_key, key);
            assert!(!serde_json::to_string(&record).unwrap().contains("private"));
        }
    }
}
