//! Read access to the authenticated wire2 device inbox.

use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{ApiMethodId, MessagesGetInboxRequest, MessagesGetInboxResponse};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;

use crate::db::DbPool;
use crate::repository::diesel_impl::envelope_inbox::read_device_inbox;
use crate::repository::RepositoryError;

use super::auth_handlers::auth_session_scope_from_context;

/// Serves an inbox page after the main connection has received its sync baseline.
pub(super) struct MessagesGetInboxHandler {
    pool: DbPool,
}

impl MessagesGetInboxHandler {
    /// Uses the existing IM serving pool for tenant-scoped reads.
    pub(super) fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

impl RpcHandler for MessagesGetInboxHandler {
    /// Reads an ordered page after the caller's local device position.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        if !context.message_envelope_v2() {
            return Err(rpc_error(501, "messages.getInbox not implemented"));
        }
        if context.delivered_inbox_qts().is_none() {
            return Err(rpc_error(428, "SYNC_BASELINE_REQUIRED"));
        }

        let scope = auth_session_scope_from_context(context)?;
        let request = MessagesGetInboxRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let mut conn = self.pool.get().map_err(|_| inbox_unavailable())?;
        let page = read_device_inbox(&mut conn, &scope, request.after_qts, request.limit)
            .map_err(inbox_read_error)?;

        Ok(MessagesGetInboxResponse {
            entries: page.entries,
            covered_qts: page.covered_qts,
            head_qts: page.head_qts,
            has_more: page.has_more,
            key_counts: None,
        }
        .encode_to_vec())
    }

    /// Returns the envelope catalog method number.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetInbox as i32
    }

    /// Bounds synchronous inbox work by the existing RPC deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Maps repository failures to the inbox contract without exposing database details.
fn inbox_read_error(error: RepositoryError) -> ProtocolError {
    match error {
        RepositoryError::Validation(reason)
            if matches!(
                reason.as_str(),
                "PERSISTENT_TIMESTAMP_INVALID" | "LIMIT_INVALID" | "SYNC_POSITION_AHEAD"
            ) =>
        {
            rpc_error(400, reason)
        }
        RepositoryError::Validation(_) | RepositoryError::NotFound(_) => {
            rpc_error(401, "IM_ENVELOPE_SYNC_SCOPE_INVALID")
        }
        _ => inbox_unavailable(),
    }
}

/// Report a temporary inbox storage failure.
fn inbox_unavailable() -> ProtocolError {
    tracing::debug!("IM envelope inbox storage unavailable");
    rpc_error(503, "IM_ENVELOPE_SYNC_UNAVAILABLE")
}

/// Construct the domain error carried by the existing RPC envelope.
fn rpc_error(code: i32, message: impl Into<String>) -> ProtocolError {
    ProtocolError::RpcError {
        code,
        message: message.into(),
    }
}
