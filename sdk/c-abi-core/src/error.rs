//! Error codes and the JSON error bodies the C ABI hands back.
//!
//! Codes come from `docs/detailed-design/_conventions/error-codes.md` (server codes) and the
//! SDK-local 9000–9099 range defined in `mp-sdk-core.md` §9.

use serde_json::{json, Value};

/// Error codes used by the C ABI.
pub mod codes {
    /// Success.
    pub const OK: i32 = 0;
    /// Unclassified internal error (also used when a panic is caught at the FFI boundary).
    pub const GENERAL: i32 = 1000;
    /// Parameter validation failed (`details.fields[]` or `details.reason`).
    pub const INVALID_PARAMS: i32 = 1001;
    /// Launch ticket / appId mismatch (`details.reason = "ticket_mismatch"`).
    pub const TENANT_ACCESS_DENIED: i32 = 1302;
    /// Local timeout (e.g. a Port callback did not answer in time).
    pub const TIMEOUT: i32 = 9002;
    /// `create` not finished or the instance was shut down.
    pub const NOT_INITIALIZED: i32 = 9010;
    /// Feature not compiled / surface disabled / handler not implemented yet.
    pub const SURFACE_DISABLED: i32 = 9012;
    /// The host bridge version has no such event.
    pub const BRIDGE_EVENT_UNKNOWN: i32 = 9013;
    /// The caller's bridge version is below `min_bridge_version`.
    pub const BRIDGE_TOO_OLD: i32 = 9014;
    /// A binding layer tried to wait synchronously on a forbidden thread (BD-04).
    pub const BINDING_THREAD_VIOLATION: i32 = 9030;
}

/// Maps a code to its `error_key` (unknown codes map to `error.general`).
///
/// Input: an error code. Output: the stable i18n key.
pub fn error_key_for(code: i32) -> &'static str {
    #[cfg(feature = "real-kernel")]
    if let Some(info) = mp_sdk_core::LocalErrorInfo::for_code(code) {
        return info.error_key;
    }
    match code {
        codes::INVALID_PARAMS => "error.params.invalid",
        codes::TENANT_ACCESS_DENIED => "error.tenant.access_denied",
        codes::TIMEOUT => "sdk.timeout",
        codes::NOT_INITIALIZED => "sdk.not_initialized",
        codes::SURFACE_DISABLED => "sdk.surface_disabled",
        codes::BRIDGE_EVENT_UNKNOWN => "sdk.bridge_event_unknown",
        codes::BRIDGE_TOO_OLD => "sdk.bridge_too_old",
        codes::BINDING_THREAD_VIOLATION => "sdk.binding_thread",
        _ => "error.general",
    }
}

/// An error produced by the C ABI layer or a kernel.
///
/// `phrase` is a short English phrase without user input, tokens or paths; it becomes the tail of
/// the bridge `errMsg` (`"<Module>.<event>:fail <phrase>"`).
#[derive(Debug, Clone, PartialEq)]
pub struct FfiError {
    /// Error code (see [`codes`]).
    pub code: i32,
    /// Short English phrase, safe to log.
    pub phrase: String,
    /// Optional structured details (`fields`, `reason`, ...).
    pub details: Option<Value>,
    /// Whether retrying the same call may succeed.
    pub retryable: bool,
    #[cfg(feature = "real-kernel")]
    sdk_record: Option<Box<mp_sdk_core::SdkErrorRecord>>,
}

impl FfiError {
    /// Builds an error with a code and phrase and no details.
    pub fn new(code: i32, phrase: impl Into<String>) -> Self {
        Self {
            code,
            phrase: phrase.into(),
            details: None,
            retryable: false,
            #[cfg(feature = "real-kernel")]
            sdk_record: None,
        }
    }

    /// Attaches `details`.
    pub fn with_details(mut self, details: Value) -> Self {
        #[cfg(feature = "real-kernel")]
        if let Some(record) = &mut self.sdk_record {
            record.details = Some(details);
            return self;
        }
        self.details = Some(details);
        self
    }

    /// 1001 with `details.fields = [fields...]`.
    pub fn invalid_params(fields: &[&str]) -> Self {
        Self::new(codes::INVALID_PARAMS, "invalid params").with_details(json!({ "fields": fields }))
    }

    /// 1001 with `details.reason = reason` (e.g. `payload_too_large`, `invalid_json`).
    pub fn invalid_with_reason(reason: &str) -> Self {
        Self::new(codes::INVALID_PARAMS, reason.replace('_', " "))
            .with_details(json!({ "reason": reason }))
    }

    /// 1302 `ticket_mismatch`.
    pub fn ticket_mismatch() -> Self {
        Self::new(codes::TENANT_ACCESS_DENIED, "ticket mismatch")
            .with_details(json!({ "reason": "ticket_mismatch" }))
    }

    /// 9010 not initialized / shut down.
    pub fn not_initialized() -> Self {
        Self::new(codes::NOT_INITIALIZED, "sdk not initialized")
    }

    /// 9012 surface disabled with `details.reason`.
    pub fn surface_disabled(reason: &str) -> Self {
        Self::new(codes::SURFACE_DISABLED, "surface disabled")
            .with_details(json!({ "reason": reason }))
    }

    /// 9014 bridge too old.
    pub fn bridge_too_old() -> Self {
        Self::new(codes::BRIDGE_TOO_OLD, "bridge too old")
    }

    /// 9030 binding thread violation (`details.port` names the Port that was called).
    pub fn thread_violation(what: &str) -> Self {
        Self::new(codes::BINDING_THREAD_VIOLATION, "binding thread violation")
            .with_details(json!({ "port": what }))
    }

    /// 1000 internal error (used for caught panics and dropped completions).
    pub fn general(reason: &str) -> Self {
        Self::new(codes::GENERAL, "internal error").with_details(json!({ "reason": reason }))
    }

    /// Plain error body for non-bridge calls (`create`, `prepare_launch`, `shutdown`):
    /// `{code, error_key, message, retryable, details}`.
    pub fn to_json(&self) -> String {
        #[cfg(feature = "real-kernel")]
        if let Some(record) = &self.sdk_record {
            return record.to_json();
        }
        json!({
            "code": self.code,
            "error_key": error_key_for(self.code),
            "message": self.phrase,
            "retryable": self.retryable,
            "details": self.details,
        })
        .to_string()
    }

    /// Bridge fail body (`ext-bridge-protocol.md` §3):
    /// `{errCode, errMsg, code, error_key, request_id, retryable, details}`.
    ///
    /// `qualified_event` is the wire event name `<Module>.<event>`; `request_id` is `__mp.rid`
    /// when known.
    pub fn to_bridge_fail_json(&self, qualified_event: &str, request_id: Option<&str>) -> String {
        let (key, request_id, details) = self.bridge_fields(request_id);
        json!({
            "errCode": self.code,
            "errMsg": format!("{qualified_event}:fail {}", self.phrase),
            "code": self.code,
            "error_key": key,
            "request_id": request_id,
            "retryable": self.retryable,
            "details": details,
        })
        .to_string()
    }

    /// Selects canonical response metadata while preserving the bridge call's request identifier.
    fn bridge_fields<'a>(
        &'a self,
        request_id: Option<&'a str>,
    ) -> (&'a str, Option<&'a str>, Option<&'a Value>) {
        #[cfg(feature = "real-kernel")]
        if let Some(record) = &self.sdk_record {
            return (
                &record.error_key,
                request_id.or(record.request_id.as_deref()),
                record.details.as_ref(),
            );
        }
        (error_key_for(self.code), request_id, self.details.as_ref())
    }
}

#[cfg(feature = "real-kernel")]
impl From<mp_sdk_core::SdkErrorRecord> for FfiError {
    /// Keeps the real kernel's error record for response bodies and a short phrase for diagnostics.
    fn from(record: mp_sdk_core::SdkErrorRecord) -> Self {
        Self {
            code: record.code,
            phrase: "platform SDK operation failed".into(),
            details: None,
            retryable: record.retryable,
            sdk_record: Some(Box::new(record)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_params_lists_fields() {
        let v: Value = serde_json::from_str(&FfiError::invalid_params(&["base_url"]).to_json())
            .expect("valid json");
        assert_eq!(v["code"], 1001);
        assert_eq!(v["error_key"], "error.params.invalid");
        assert_eq!(v["details"]["fields"][0], "base_url");
    }

    #[test]
    fn bridge_fail_body_has_wx_and_platform_codes() {
        let body = FfiError::ticket_mismatch().to_bridge_fail_json("MPAuth.__hello", Some("rid1"));
        let v: Value = serde_json::from_str(&body).expect("valid json");
        assert_eq!(v["errCode"], 1302);
        assert_eq!(v["code"], 1302);
        assert_eq!(v["errMsg"], "MPAuth.__hello:fail ticket mismatch");
        assert_eq!(v["request_id"], "rid1");
        assert_eq!(v["details"]["reason"], "ticket_mismatch");
    }

    #[test]
    fn unknown_code_maps_to_general_key() {
        assert_eq!(error_key_for(4242), "error.general");
        assert_eq!(error_key_for(9030), "sdk.binding_thread");
    }

    #[test]
    fn reason_phrase_has_no_underscores() {
        let e = FfiError::invalid_with_reason("payload_too_large");
        assert_eq!(e.phrase, "payload too large");
        assert_eq!(e.details.expect("details")["reason"], "payload_too_large");
    }
}
