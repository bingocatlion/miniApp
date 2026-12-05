//! Error records shared by the platform HTTP clients.

use std::fmt;

use serde::{Deserialize, Deserializer};
use serde_json::{value::RawValue, Value};

/// Recovery policy from the platform error dictionary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum RetryClass {
    /// Return the error to the caller.
    R0,
    /// Refresh credentials, then replay once.
    R1,
    /// Back off and retry eligible requests with the same idempotency key.
    R2,
    /// Re-read current state before resubmitting.
    R3,
    /// Wait for approval.
    R4,
}

impl RetryClass {
    /// Returns the recovery category label used in platform bindings.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::R0 => "R0",
            Self::R1 => "R1",
            Self::R2 => "R2",
            Self::R3 => "R3",
            Self::R4 => "R4",
        }
    }

    /// Finds the recovery policy for a server or SDK-local code. Unknown codes use R0.
    pub fn for_code(code: i32) -> Self {
        if let Some(info) = crate::LocalErrorInfo::for_code(code) {
            return info.retry_class;
        }
        code_metadata(code).map_or(Self::R0, |(_, _, class)| class)
    }
}

/// A rejected platform request with its display and recovery metadata.
#[derive(Clone)]
pub struct PlatformError {
    /// Numeric platform code, even when it is newer than this SDK.
    pub code: i32,
    /// Localization key, copied from the envelope when present.
    pub error_key: String,
    /// Server-provided text for display.
    pub message: String,
    /// Server request identifier for support and correlation.
    pub request_id: Option<String>,
    /// Structured server-provided context.
    pub details: Option<Value>,
    /// The dictionary's retryable flag, subject to request-level replay rules.
    pub retryable: bool,
    /// The dictionary's recovery policy.
    pub retry_class: RetryClass,
}

impl fmt::Display for PlatformError {
    /// Writes a safe summary for logs and error chains.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "platform request rejected (code {})", self.code)
    }
}

impl fmt::Debug for PlatformError {
    /// Omits all server-provided strings and details from diagnostic output.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlatformError")
            .field("code", &self.code)
            .field("retry_class", &self.retry_class)
            .finish_non_exhaustive()
    }
}

impl std::error::Error for PlatformError {}

/// Looks up an SDK-known server code without copying metadata.
fn code_metadata(code: i32) -> Option<(&'static str, bool, RetryClass)> {
    let codes = crate::codes::CODES;
    let index = codes.binary_search_by_key(&code, |entry| entry.0).ok()?;
    let (_, key, retryable, class) = codes[index];
    Some((key, retryable, class))
}

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(default, deserialize_with = "explicit_code")]
    code: Option<i32>,
    error: Option<String>,
    error_key: Option<String>,
    error_description: Option<String>,
    message: Option<String>,
    request_id: Option<String>,
    details: Option<Value>,
    #[serde(borrow)]
    data: Option<&'a RawValue>,
}

/// Distinguishes an omitted code from a present but invalid code, including JSON null.
fn explicit_code<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i32>, D::Error> {
    i32::deserialize(deserializer).map(Some)
}

#[derive(Debug)]
pub(crate) enum EnvelopeError {
    Rejected(Box<PlatformError>),
    Invalid,
}

/// Reads the platform header before decoding the success DTO. OAuth fallback applies only to
/// eligible error responses and only when the numeric code is absent.
pub(crate) fn read_envelope(
    body: &[u8],
    oauth_fallback: bool,
) -> Result<Option<&RawValue>, EnvelopeError> {
    let response: Envelope<'_> =
        serde_json::from_slice(body).map_err(|_| EnvelopeError::Invalid)?;
    let code = match response.code {
        Some(0) => return Ok(response.data),
        Some(code) => code,
        None if oauth_fallback => response
            .error
            .as_deref()
            .and_then(crate::codes::oauth_code)
            .ok_or(EnvelopeError::Invalid)?,
        None => return Err(EnvelopeError::Invalid),
    };
    let (key, retryable, retry_class) =
        code_metadata(code).unwrap_or(("error.general", false, RetryClass::R0));
    Err(EnvelopeError::Rejected(Box::new(PlatformError {
        code,
        error_key: response.error_key.unwrap_or_else(|| key.into()),
        message: response
            .message
            .or(response.error_description.filter(|_| oauth_fallback))
            .unwrap_or_else(|| "platform request rejected".into()),
        request_id: response.request_id,
        details: response.details,
        retryable,
        retry_class,
    })))
}
