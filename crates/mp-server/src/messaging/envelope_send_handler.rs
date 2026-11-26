//! Negotiated messages.send for PLAIN private conversations.

use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{ApiMethodId, MessagesSendRequest, MessagesSendResponse};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;

use super::auth_handlers::auth_session_scope_from_context;
use super::message_ops_handlers::block_on_billing;
use crate::db::DbPool;
use crate::repository::diesel_impl::envelope_send::{
    send_plain_dm, PlainDmBatch, PlainSendOutcome,
};
use crate::repository::RepositoryError;
use crate::services::billing_checker::{quota_error_to_protocol_error, BillingChecker};
use crate::updates::manager::UpdatesManager;

pub(super) struct MessagesSendHandler {
    pool: DbPool,
    updates: Arc<UpdatesManager>,
    billing: Arc<dyn BillingChecker>,
}

impl MessagesSendHandler {
    /// Uses the same IM pool and post-commit push pipeline as the serving runtime.
    pub(super) fn new(
        pool: DbPool,
        updates: Arc<UpdatesManager>,
        billing: Arc<dyn BillingChecker>,
    ) -> Self {
        Self {
            pool,
            updates,
            billing,
        }
    }
}

impl RpcHandler for MessagesSendHandler {
    /// Accepts a PLAIN DM batch and publishes online notifications after commit.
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
        let batch = PlainDmBatch::prepare(&scope, request).map_err(repository_error)?;
        block_on_billing(self.billing.check_message_quota(scope.app_id)).map_err(|error| {
            quota_error_to_protocol_error(
                error
                    .with_scope(scope.app_id.to_string())
                    .with_resource("message_send"),
            )
        })?;
        let mut conn = self
            .pool
            .get()
            .map_err(|_| rpc_error(503, "IM_SEND_UNAVAILABLE"))?;
        let outcome = send_plain_dm(&mut conn, &scope, &batch).map_err(repository_error)?;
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
            if self.updates.publish_pts_push(&update).is_err() {
                tracing::warn!(
                    app_id = update.app_id,
                    pts = update.pts,
                    "committed PLAIN DM push unavailable"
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
fn repository_error(error: RepositoryError) -> ProtocolError {
    match error {
        RepositoryError::Validation(reason) if reason == "SYNC_BASELINE_REQUIRED" => {
            rpc_error(428, &reason)
        }
        RepositoryError::Validation(reason) if reason == "CONTENT_KIND_FORBIDDEN" => {
            rpc_error(403, &reason)
        }
        RepositoryError::Validation(reason) if reason == "MESSAGE_NOT_FOUND" => {
            rpc_error(404, &reason)
        }
        RepositoryError::Validation(reason)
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
                    | "E2EE_CONVERSATION_NOT_ENCRYPTED"
                    | "E2EE_PLAINTEXT_FORBIDDEN"
            ) =>
        {
            rpc_error(400, &reason)
        }
        RepositoryError::Validation(_) => rpc_error(401, "IM_ENVELOPE_SYNC_SCOPE_INVALID"),
        _ => {
            tracing::debug!("PLAIN DM transaction failed");
            rpc_error(503, "IM_SEND_UNAVAILABLE")
        }
    }
}

/// Returns the existing RPC error envelope with a fixed public reason.
fn rpc_error(code: i32, message: &str) -> ProtocolError {
    ProtocolError::RpcError {
        code,
        message: message.into(),
    }
}
