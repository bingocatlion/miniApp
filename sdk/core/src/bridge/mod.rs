//! Shared Rust intake for mini-program host bridge calls.

mod envelope;

use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::{
    mini_updates::launch::{ticket_mismatch, LaunchPolicy},
    MpSdk,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rejection {
    TooLarge,
    InvalidJson,
    InvalidField(&'static str),
    ParameterCase,
    TicketMismatch,
    BridgeTooOld,
    Unavailable,
}

/// Failure at the host bridge intake. Diagnostics carry no raw envelope values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BridgeError {
    rejection: Rejection,
    request_id: Option<Uuid>,
}

impl BridgeError {
    /// Associates a local failure with a validated correlation ID, when available.
    fn new(rejection: Rejection, request_id: Option<Uuid>) -> Self {
        Self {
            rejection,
            request_id,
        }
    }

    /// Records the same redacted security event as an existing ticket lookup.
    fn rejected_ticket(request_id: Option<Uuid>) -> Self {
        ticket_mismatch();
        Self::new(Rejection::TicketMismatch, request_id)
    }

    /// Stable bridge and platform error code.
    pub fn error_code(&self) -> i32 {
        match self.rejection {
            Rejection::TooLarge
            | Rejection::InvalidJson
            | Rejection::InvalidField(_)
            | Rejection::ParameterCase => 1001,
            Rejection::TicketMismatch => 1302,
            Rejection::BridgeTooOld => 9014,
            Rejection::Unavailable => 1000,
        }
    }

    /// Formats the dimina fail body using a qualified event from the host's trusted catalog.
    pub fn to_failure_body(&self, qualified_event: &'static str) -> Value {
        let (key, phrase, details) = match self.rejection {
            Rejection::TooLarge => (
                "error.params.invalid",
                "payload too large",
                json!({"reason":"payload_too_large"}),
            ),
            Rejection::InvalidJson => (
                "error.params.invalid",
                "invalid json",
                json!({"reason":"invalid_json"}),
            ),
            Rejection::InvalidField(field) => (
                "error.params.invalid",
                "invalid params",
                json!({"fields":[field]}),
            ),
            Rejection::ParameterCase => (
                "error.params.invalid",
                "invalid parameter case",
                json!({"reason":"parameter_case"}),
            ),
            Rejection::TicketMismatch => (
                "error.tenant.access_denied",
                "ticket mismatch",
                json!({"reason":"ticket_mismatch"}),
            ),
            Rejection::BridgeTooOld => ("sdk.bridge_too_old", "bridge too old", Value::Null),
            Rejection::Unavailable => ("error.general", "bridge unavailable", Value::Null),
        };
        json!({
            "errCode": self.error_code(),
            "errMsg": format!("{qualified_event}:fail {phrase}"),
            "code": self.error_code(),
            "error_key": key,
            "request_id": self.request_id,
            "retryable": false,
            "details": details,
        })
    }
}

/// Validated inputs for a host bridge handler.
pub struct AuthorizedBridgeCall {
    /// Version of the calling JavaScript shell.
    pub version: u64,
    /// UUIDv7 supplied with the request.
    pub request_id: Uuid,
    /// Policy of the exact authorized launch ticket.
    pub policy: LaunchPolicy,
    /// Event arguments with the reserved envelope removed.
    pub parameters: Map<String, Value>,
}

impl MpSdk {
    /// Checks the request envelope, launch ticket and optional trusted container app ID.
    pub fn authorize_bridge_call(
        &self,
        data_json: &str,
        platform_app_id: Option<&str>,
    ) -> Result<AuthorizedBridgeCall, BridgeError> {
        let envelope = envelope::parse(data_json)?;
        let request_id = Some(envelope.request_id);
        let policy = self
            .launch_policy(&envelope.ticket, &envelope.app_id)
            .map_err(|error| {
                let rejection = if error.error_code() == 1302 {
                    Rejection::TicketMismatch
                } else {
                    Rejection::Unavailable
                };
                BridgeError::new(rejection, request_id)
            })?;
        if platform_app_id.is_some_and(|app_id| app_id != policy.namespace.app_id()) {
            return Err(BridgeError::rejected_ticket(request_id));
        }
        tracing::debug!("authorized host bridge request");
        Ok(AuthorizedBridgeCall {
            policy,
            version: envelope.version,
            request_id: envelope.request_id,
            parameters: envelope.parameters,
        })
    }
}
