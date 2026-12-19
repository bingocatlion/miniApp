//! Negotiated message envelope RPC handlers.

use crate::updates::types::{UpdateMessage, UpdatesStorageError};
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::PgConnection;
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult};

use super::difference::EnvelopeQueue;

mod dialog_pin;
mod dialog_unread;
mod inbox;
pub mod read;
pub mod read_receipt;
mod search;
mod send;
pub mod sync;

/// Connection pool for tenant-scoped IM PostgreSQL operations.
pub type PgPool = Pool<ConnectionManager<PgConnection>>;

/// Creates the PostgreSQL send, inbox, and acknowledge handlers for a Wire2 registry.
pub fn message_handlers(
    pool: PgPool,
    check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
    publish: impl Fn(&UpdateMessage) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
) -> [Box<dyn RpcHandler>; 3] {
    message_handlers_with_durable_dispatch(pool, check_quota, publish, false)
}

/// Optionally stores first-push intents in the same transaction as canonical messages.
pub(crate) fn message_handlers_with_durable_dispatch(
    pool: PgPool,
    check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
    publish: impl Fn(&UpdateMessage) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
    durable: bool,
) -> [Box<dyn RpcHandler>; 3] {
    let [get_inbox, ack_inbox] = inbox_handlers(pool.clone());
    [
        Box::new(send::MessagesSendHandler::new(
            pool,
            check_quota,
            publish,
            durable,
        )),
        get_inbox,
        ack_inbox,
    ]
}

/// Creates the two negotiated inbox handlers for gateways with read and ack enabled.
pub fn inbox_handlers(pool: PgPool) -> [Box<dyn RpcHandler>; 2] {
    [
        Box::new(inbox::MessagesGetInboxHandler::new(pool.clone())),
        Box::new(inbox::MessagesAckInboxHandler::new(pool)),
    ]
}

/// Creates the negotiated dialog snapshot, peer dialog and canonical history RPCs.
pub fn read_handlers(pool: PgPool) -> [Box<dyn RpcHandler>; 3] {
    [
        dialog_snapshot_handler(pool.clone()),
        Box::new(read::GetPeerDialogs(pool.clone())),
        Box::new(read::GetHistory(pool)),
    ]
}

/// Creates the canonical dialog snapshot handler for a negotiated v2 connection.
pub fn dialog_snapshot_handler(pool: PgPool) -> Box<dyn RpcHandler> {
    Box::new(read::GetDialogs(pool))
}

/// Creates the authenticated conversation search RPC for an independent listener.
pub fn message_search_handler(pool: PgPool) -> Box<dyn RpcHandler> {
    Box::new(search::SearchMessages(pool))
}

/// Creates the canonical private read receipt RPC with a committed account update publisher.
pub fn read_receipt_handler(
    pool: PgPool,
    publish: impl Fn(&UpdateMessage) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
) -> Box<dyn RpcHandler> {
    Box::new(read_receipt::ReadHistory { pool, publish })
}

/// Creates the canonical private pin RPC with the committed account state publisher.
pub fn dialog_pin_handler(
    pool: PgPool,
    publish: impl Fn(&UpdateMessage) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
) -> Box<dyn RpcHandler> {
    Box::new(dialog_pin::TogglePin {
        pool,
        publish: std::sync::Arc::new(publish),
    })
}

/// Creates the manual unread RPC with the account-only state publisher.
pub fn dialog_unread_handler(
    pool: PgPool,
    publish: impl Fn(&UpdateMessage) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
) -> Box<dyn RpcHandler> {
    Box::new(dialog_unread::MarkUnread {
        pool,
        publish: std::sync::Arc::new(publish),
    })
}

/// Creates the negotiated v2 baseline and difference RPCs for a standalone registry.
pub fn sync_handlers(
    pool: PgPool,
    config: crate::updates::config::UpdatesConfig,
) -> [Box<dyn RpcHandler>; 2] {
    [
        Box::new(sync::GetState(pool.clone())),
        Box::new(sync::GetDifference { pool, config }),
    ]
}

/// Encodes a bounded public reason in the existing Wire2 RPC error.
fn rpc_error(code: i32, message: impl Into<String>) -> ProtocolError {
    ProtocolError::RpcError {
        code,
        message: message.into(),
    }
}

/// Reports an authoritative queue head in the shared Wire2 position-error format.
pub fn sync_position_ahead_error(queue: EnvelopeQueue, client: i64, server: i64) -> ProtocolError {
    let queue = match queue {
        EnvelopeQueue::Pts => "pts",
        EnvelopeQueue::Seq => "seq",
        EnvelopeQueue::Qts => "qts",
    };
    ProtocolError::RpcErrorWithDetails {
        code: 400,
        message: "SYNC_POSITION_AHEAD".to_owned(),
        details: serde_json::json!({
            "queue": queue,
            "client": client.to_string(),
            "server": server.to_string(),
        })
        .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::ApiMethodId;
    use im_protocol::RpcContext;

    /// Checks the sync methods and rejects requests without the negotiated capability.
    #[test]
    fn registers_negotiated_sync_methods_without_a_host() {
        let pool =
            Pool::builder().min_idle(Some(0)).build_unchecked(
                ConnectionManager::<PgConnection>::new("postgres://127.0.0.1:1/unused"),
            );
        for (handler, method) in sync_handlers(pool, Default::default()).into_iter().zip([
            ApiMethodId::ApiUpdatesGetstate,
            ApiMethodId::ApiUpdatesGetdifference,
        ]) {
            assert_eq!(handler.method_id(), method as i32);
            let context = RpcContext::builder()
                .connection_id("legacy-fixture".to_string())
                .session_id(1)
                .device_id(1)
                .user_id(Some(1))
                .request_id(1)
                .method_id(method as i32)
                .build();
            assert!(matches!(
                handler.handle(&context, &[]),
                Err(ProtocolError::RpcError { code: 501, .. })
            ));
        }
    }

    /// Uses the real handler assembly and verifies that legacy sessions cannot enter v2 storage.
    #[test]
    fn registers_negotiated_message_methods_without_a_host() {
        let pool =
            Pool::builder().min_idle(Some(0)).build_unchecked(
                ConnectionManager::<PgConnection>::new("postgres://127.0.0.1:1/unused"),
            );
        let handlers = message_handlers(pool, |_| unreachable!(), |_| unreachable!());
        for (handler, method) in handlers.into_iter().zip([
            ApiMethodId::ApiMessagesSend,
            ApiMethodId::ApiMessagesGetInbox,
            ApiMethodId::ApiMessagesAckInbox,
        ]) {
            assert_eq!(handler.method_id(), method as i32);
            let context = RpcContext::builder()
                .connection_id("legacy-fixture".to_string())
                .session_id(1)
                .device_id(1)
                .user_id(Some(1))
                .request_id(1)
                .method_id(method as i32)
                .build();
            assert!(matches!(
                handler.handle(&context, &[]),
                Err(ProtocolError::RpcError { code: 501, .. })
            ));
        }
    }
}
