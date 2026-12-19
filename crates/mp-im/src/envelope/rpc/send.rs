//! Negotiated messages.send for PLAIN private and basic-group conversations.

use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{ApiMethodId, MessagesSendRequest, MessagesSendResponse};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;

use crate::envelope::send::{send_plain, PlainBatch, PlainSendOutcome};
use crate::envelope::EnvelopeStorageError;
use crate::protocol::auth_scope::auth_session_scope_from_context;
use crate::updates::types::{UpdateMessage, UpdatesStorageError};

use super::{rpc_error, PgPool};

/// Stores a negotiated plain message batch and publishes committed PTS updates.
pub(super) struct MessagesSendHandler<Q, P> {
    pool: PgPool,
    check_quota: Q,
    publish: P,
    durable_dispatch: bool,
}

impl<Q, P> MessagesSendHandler<Q, P> {
    /// Receives the host quota policy and post-commit delivery adapter.
    pub(super) fn new(pool: PgPool, check_quota: Q, publish: P, durable_dispatch: bool) -> Self {
        Self {
            pool,
            check_quota,
            publish,
            durable_dispatch,
        }
    }
}

impl<Q, P> RpcHandler for MessagesSendHandler<Q, P>
where
    Q: Fn(i64) -> ProtocolResult<()> + Send + Sync,
    P: Fn(&UpdateMessage) -> Result<(), UpdatesStorageError> + Send + Sync,
{
    /// Accepts a PLAIN batch and publishes online notifications after commit.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        if !context.message_envelope_v2() {
            return Err(rpc_error(501, "messages.send not implemented"));
        }
        let scope = auth_session_scope_from_context(context)?;
        if !context.envelope_sync_gate_open() {
            return Err(rpc_error(428, "SYNC_BASELINE_REQUIRED"));
        }
        let request = MessagesSendRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let batch = PlainBatch::prepare(&scope, request).map_err(repository_error)?;
        (self.check_quota)(scope.app_id)?;
        let mut conn = self
            .pool
            .get()
            .map_err(|_| rpc_error(503, "IM_SEND_UNAVAILABLE"))?;
        let outcome = send_plain(&mut conn, &scope, &batch, self.durable_dispatch)
            .map_err(repository_error)?;
        drop(conn);
        let (results, updates) = match outcome {
            PlainSendOutcome::Sent { results, updates } => (results, updates),
            PlainSendOutcome::Conflict {
                random_id,
                conv_seq,
            } => {
                return Err(ProtocolError::RpcErrorWithDetails {
                    code: 409,
                    message: "REQUEST_CONFLICT".into(),
                    details: serde_json::json!({
                        "random_id": random_id.to_string(),
                        "conv_seq": conv_seq.to_string(),
                    })
                    .to_string(),
                });
            }
        };
        for update in updates {
            if (self.publish)(&update).is_err() {
                tracing::warn!(
                    app_id = update.app_id,
                    pts = update.pts,
                    "committed PLAIN push unavailable"
                );
            }
        }
        Ok(MessagesSendResponse { results }.encode_to_vec())
    }

    /// Returns the v2 send method number from the protocol catalog.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSend as i32
    }

    /// Uses the same bounded synchronous deadline as the envelope inbox.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Maps business failures without exposing database errors.
fn repository_error(error: EnvelopeStorageError) -> ProtocolError {
    match error {
        EnvelopeStorageError::Validation(reason) if reason == "SYNC_BASELINE_REQUIRED" => {
            rpc_error(428, &reason)
        }
        EnvelopeStorageError::Validation(reason) if reason == "MESSAGE_ALREADY_RETRACTED" => {
            rpc_error(409, &reason)
        }
        EnvelopeStorageError::Validation(reason)
            if matches!(
                reason.as_str(),
                "CONTENT_KIND_FORBIDDEN"
                    | "GROUP_SEND_FORBIDDEN"
                    | "FORWARD_FORBIDDEN"
                    | "EDIT_FORBIDDEN"
                    | "RETRACT_FORBIDDEN"
            ) =>
        {
            rpc_error(403, &reason)
        }
        EnvelopeStorageError::Validation(reason)
            if matches!(
                reason.as_str(),
                "MESSAGE_NOT_FOUND"
                    | "GROUP_NOT_AVAILABLE"
                    | "ATTACHMENT_NOT_AVAILABLE"
                    | "FORWARD_SOURCE_UNAVAILABLE"
            ) =>
        {
            rpc_error(404, &reason)
        }
        EnvelopeStorageError::Validation(reason)
            if matches!(
                reason.as_str(),
                "ENVELOPE_INVALID"
                    | "CONVERSATION_INVALID"
                    | "RANDOM_ID_INVALID"
                    | "CONVERSATION_NOT_ALLOWED"
                    | "MESSAGE_EMPTY"
                    | "MESSAGE_TOO_LARGE"
                    | "MENTIONS_INVALID"
                    | "RELATION_INVALID"
                    | "FORWARD_INVALID"
                    | "EDIT_TARGET_INVALID"
                    | "EDIT_CONTENT_INVALID"
                    | "EDIT_BATCH_UNSUPPORTED"
                    | "RETRACT_TARGET_INVALID"
                    | "RETRACT_CONTENT_INVALID"
                    | "RETRACT_BATCH_UNSUPPORTED"
                    | "REACTION_TARGET_INVALID"
                    | "REACTION_CONTENT_INVALID"
                    | "REACTION_BATCH_UNSUPPORTED"
                    | "E2EE_CONVERSATION_NOT_ENCRYPTED"
                    | "E2EE_PLAINTEXT_FORBIDDEN"
            ) =>
        {
            rpc_error(400, &reason)
        }
        EnvelopeStorageError::Validation(_) => rpc_error(401, "IM_ENVELOPE_SYNC_SCOPE_INVALID"),
        _ => {
            tracing::debug!("PLAIN send transaction failed");
            rpc_error(503, "IM_SEND_UNAVAILABLE")
        }
    }
}
