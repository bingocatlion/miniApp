//! Shared Rust intake for mini-program host bridge calls.

mod envelope;
mod events;
mod subscription;

pub use events::BRIDGE_EVENTS;
pub(crate) use subscription::ReadinessWatches;
pub use subscription::{BridgeEvent, BridgeSubscription};

use std::sync::Arc;

use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::{
    mini_updates::launch::{ticket_mismatch, LaunchPolicy},
    AppNamespace, MpSdk, SdkError,
};

/// Version 1 event metadata from the shared host bridge fixtures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BridgeEventSpec {
    /// Qualified wire event name.
    pub name: &'static str,
    /// Owning extension module.
    pub module: &'static str,
    /// Compile-time feature for the owning module.
    pub module_feature: Option<&'static str>,
    /// Additional compile-time feature required by the event.
    pub event_feature: Option<&'static str>,
    /// The module's approved capability plus any event-specific requirement.
    pub capabilities: &'static [&'static str],
    /// Whether the Rust bridge currently has a handler.
    pub implemented: bool,
    /// Whether this extension belongs only in native hosts.
    pub native_only: bool,
    /// Whether this event uses the extension stream callback.
    pub stream: bool,
}

/// Returns a trusted qualified name for safe inclusion in bridge errors.
pub fn qualified_bridge_event(event: &str) -> &'static str {
    BRIDGE_EVENTS
        .iter()
        .find(|entry| entry.name == event)
        .map(|entry| entry.name)
        .unwrap_or("MPBridge.unknown")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rejection {
    TooLarge,
    InvalidJson,
    InvalidField(&'static str),
    ParameterCase,
    TicketMismatch,
    BridgeTooOld,
    AccountNotBound,
    NotInitialized,
    SurfaceDisabled(&'static str),
    UnknownEvent,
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

    /// Preserves local authority errors without returning internal SDK messages.
    fn from_sdk(error: SdkError, request_id: Option<Uuid>) -> Self {
        let rejection = match error.error_code() {
            1302 => Rejection::TicketMismatch,
            9010 => Rejection::NotInitialized,
            9011 => Rejection::AccountNotBound,
            _ => Rejection::Unavailable,
        };
        Self::new(rejection, request_id)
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
            Rejection::AccountNotBound => 9011,
            Rejection::NotInitialized => 9010,
            Rejection::SurfaceDisabled(_) => 9012,
            Rejection::UnknownEvent => 9013,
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
            Rejection::AccountNotBound => {
                ("sdk.account_not_bound", "account not bound", Value::Null)
            }
            Rejection::NotInitialized => {
                ("sdk.not_initialized", "sdk not initialized", Value::Null)
            }
            Rejection::SurfaceDisabled(reason) => (
                "sdk.surface_disabled",
                "surface disabled",
                json!({"reason":reason}),
            ),
            Rejection::UnknownEvent => (
                "sdk.bridge_event_unknown",
                "unknown bridge event",
                Value::Null,
            ),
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
    ticket: [u8; 32],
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
    /// Routes the host bridge's readiness watch and unwatch after verifying launch authority.
    pub fn bridge_invoke(
        self: &Arc<Self>,
        module: &str,
        event: &str,
        data_json: &str,
        platform_app_id: Option<&str>,
    ) -> Result<Value, BridgeError> {
        let call = self.authorize_bridge_call(data_json, platform_app_id)?;
        let request_id = Some(call.request_id);
        let error = |reason| BridgeError::new(reason, request_id);
        if module != "MPUpdate" {
            return Err(error(Rejection::SurfaceDisabled("not_implemented")));
        }
        match event {
            "MPUpdate.watch" => {
                let (_, watches) = self
                    .bound_bridge_container(&call.policy.namespace, call.ticket)
                    .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
                Ok(json!({"sub": watches.watch()}))
            }
            "MPUpdate.unwatch" => {
                let sub = call
                    .parameters
                    .get("sub")
                    .and_then(Value::as_str)
                    .filter(|sub| !sub.is_empty())
                    .ok_or_else(|| error(Rejection::InvalidField("sub")))?;
                let (_, watches) = self
                    .bound_bridge_container(&call.policy.namespace, call.ticket)
                    .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
                watches.unwatch(sub);
                Ok(json!({}))
            }
            "MPUpdate.__hello" | "MPUpdate.getLaunchInfo" | "MPUpdate.track" | "MPUpdate.flush" => {
                Err(error(Rejection::SurfaceDisabled("not_implemented")))
            }
            _ => Err(error(Rejection::UnknownEvent)),
        }
    }

    /// Attaches the host's MPUpdate callback to the exact watch-authorized container.
    pub fn bridge_subscribe(
        self: &Arc<Self>,
        module: &str,
        ticket: &str,
        platform_app_id: Option<&str>,
    ) -> Result<BridgeSubscription, BridgeError> {
        let ticket = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, ticket)
            .ok_or_else(|| BridgeError::rejected_ticket(None))?;
        let namespace = self
            .tickets
            .namespace_for_digest(&ticket)
            .map_err(|cause| BridgeError::from_sdk(cause, None))?;
        verify_container(&namespace, platform_app_id, None)?;
        if module != "MPUpdate" {
            return Err(BridgeError::new(
                Rejection::SurfaceDisabled("not_implemented"),
                None,
            ));
        }
        let (session, watches) = self
            .bound_bridge_container(&namespace, ticket)
            .map_err(|cause| BridgeError::from_sdk(cause, None))?;
        let source = session
            .subscribe_readiness()
            .map_err(|cause| BridgeError::from_sdk(cause, None))?;
        watches
            .attach(source)
            .map_err(|reason| BridgeError::new(reason, None))
    }

    /// Checks the request envelope, launch ticket and optional trusted container app ID.
    pub fn authorize_bridge_call(
        &self,
        data_json: &str,
        platform_app_id: Option<&str>,
    ) -> Result<AuthorizedBridgeCall, BridgeError> {
        let envelope = envelope::parse(data_json)?;
        let request_id = Some(envelope.request_id);
        let ticket = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, &envelope.ticket)
            .ok_or_else(|| BridgeError::rejected_ticket(request_id))?;
        let policy = self
            .tickets
            .with_digest(
                &ticket,
                &envelope.app_id,
                crate::time::utc_now(),
                Clone::clone,
            )
            .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
        verify_container(&policy.namespace, platform_app_id, request_id)?;
        tracing::debug!("authorized host bridge request");
        Ok(AuthorizedBridgeCall {
            ticket,
            policy,
            version: envelope.version,
            request_id: envelope.request_id,
            parameters: envelope.parameters,
        })
    }
}

/// Cross-checks the trusted container identifier when the host can supply it.
fn verify_container(
    namespace: &AppNamespace,
    platform_app_id: Option<&str>,
    request_id: Option<Uuid>,
) -> Result<(), BridgeError> {
    if platform_app_id.is_some_and(|app_id| app_id != namespace.app_id()) {
        return Err(BridgeError::rejected_ticket(request_id));
    }
    Ok(())
}
