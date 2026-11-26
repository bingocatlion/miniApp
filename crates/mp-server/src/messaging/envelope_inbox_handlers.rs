//! Access to the authenticated wire2 device inbox.

use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    ApiMethodId, MessagesAckInboxRequest, MessagesAckInboxResponse, MessagesGetInboxRequest,
    MessagesGetInboxResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;

use crate::db::DbPool;
use crate::repository::diesel_impl::envelope_difference::EnvelopeQueue;
use crate::repository::diesel_impl::envelope_inbox::{
    ack_device_inbox, read_device_inbox_for_sync, DeviceInboxRead,
};
use crate::repository::{AuthSessionScope, RepositoryError};

use super::auth_handlers::auth_session_scope_from_context;
use super::envelope_difference_response::sync_position_ahead_error;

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
        let (scope, _) = synchronized_inbox_scope(context, "messages.getInbox")?;
        let request = MessagesGetInboxRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let mut conn = self.pool.get().map_err(|_| inbox_unavailable())?;
        let page =
            match read_device_inbox_for_sync(&mut conn, &scope, request.after_qts, request.limit)
                .map_err(inbox_repository_error)?
            {
                DeviceInboxRead::Page(page) => page,
                DeviceInboxRead::Ahead { client, server } => {
                    return Err(sync_position_ahead_error(
                        EnvelopeQueue::Qts,
                        client,
                        server,
                    ));
                }
            };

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

/// Confirms only the device inbox position already delivered on this connection.
pub(super) struct MessagesAckInboxHandler {
    pool: DbPool,
}

impl MessagesAckInboxHandler {
    /// Uses the existing IM serving pool for tenant-scoped acknowledgement.
    pub(super) fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

impl RpcHandler for MessagesAckInboxHandler {
    /// Confirms through the requested position and returns the number of removed entries.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let (scope, delivered) = synchronized_inbox_scope(context, "messages.ackInbox")?;
        let request = MessagesAckInboxRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let mut conn = self.pool.get().map_err(|_| inbox_unavailable())?;
        let acked = ack_device_inbox(&mut conn, &scope, request.max_qts, Some(delivered))
            .map_err(inbox_repository_error)?;

        Ok(MessagesAckInboxResponse {
            acked,
            key_counts: None,
        }
        .encode_to_vec())
    }

    /// Returns the envelope catalog method number.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesAckInbox as i32
    }

    /// Bounds synchronous acknowledgement by the existing RPC deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Requires an authenticated, synchronized v2 connection and reads its own delivered position.
fn synchronized_inbox_scope(
    context: &RpcContext,
    method: &str,
) -> ProtocolResult<(AuthSessionScope, i64)> {
    if !context.message_envelope_v2() {
        return Err(rpc_error(501, format!("{method} not implemented")));
    }
    let delivered = context
        .delivered_inbox_qts()
        .ok_or_else(|| rpc_error(428, "SYNC_BASELINE_REQUIRED"))?;
    Ok((auth_session_scope_from_context(context)?, delivered))
}

/// Maps repository failures to the inbox contract without exposing database details.
fn inbox_repository_error(error: RepositoryError) -> ProtocolError {
    match error {
        RepositoryError::Validation(reason)
            if matches!(
                reason.as_str(),
                "PERSISTENT_TIMESTAMP_INVALID" | "LIMIT_INVALID" | "QTS_ACK_BEYOND_DELIVERED"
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
