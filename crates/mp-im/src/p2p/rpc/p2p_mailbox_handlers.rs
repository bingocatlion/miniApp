//! P2P mailbox RPC handlers.
//!
//! Handlers keep protocol DTO conversion separate from mailbox storage so the
//! same API surface can use memory, SQL, Mongo, Scylla, or FoundationDB stores.

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    ApiMethodId, P2pMailboxAckDeleteRequest, P2pMailboxAckDeleteResponse,
    P2pMailboxClearExpiredRequest, P2pMailboxClearExpiredResponse, P2pMailboxGetStateRequest,
    P2pMailboxGetStateResponse, P2pMailboxItem as ProtoP2pMailboxItem, P2pMailboxPullCursor,
    P2pMailboxPullRequest, P2pMailboxPullResponse, P2pMailboxPutBatchRequest,
    P2pMailboxPutBatchResponse, P2pMailboxState as ProtoP2pMailboxState, P2pPayloadTypeValue,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use im_protocol::wire2::control::error_code;
use prost::Message;
use tracing::{debug, info};

use crate::p2p::mailbox::{
    P2pMailboxError, P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxService, P2pMailboxState,
    P2pMailboxStore, DEFAULT_MAILBOX_QUOTA_BYTES,
};
use crate::routing::MethodMeta;

const DEFAULT_MAILBOX_PULL_LIMIT: usize = 100;
const MAX_MAILBOX_PULL_LIMIT: usize = 500;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn block_on_mailbox<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, P2pMailboxError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))?;

        runtime.block_on(future).map_err(map_mailbox_error)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "p2p mailbox runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn map_mailbox_error(error: P2pMailboxError) -> ProtocolError {
    match error {
        P2pMailboxError::InvalidItem(message) => ProtocolError::RpcError { code: 400, message },
        P2pMailboxError::QuotaExceeded(message) => ProtocolError::RpcError { code: 429, message },
        P2pMailboxError::SenderDenied => ProtocolError::RpcError {
            code: error_code::PERMISSION_DENIED,
            message: error.to_string(),
        },
        P2pMailboxError::SenderAuthorityUnavailable => ProtocolError::RpcError {
            code: error_code::UNAVAILABLE,
            message: error.to_string(),
        },
        P2pMailboxError::Storage(message) => ProtocolError::InternalError(message),
    }
}

fn decode_request<T>(params: &[u8]) -> ProtocolResult<T>
where
    T: Message + Default,
{
    T::decode(params).map_err(|e| ProtocolError::DecodingError(e.to_string()))
}

/// Resolves the mailbox app within the authenticated platform scope.
fn context_app_id(
    context: &RpcContext,
    requested_app_id: i64,
    default_app_id: fn() -> i64,
) -> ProtocolResult<i64> {
    let app_id = if requested_app_id > 0 {
        requested_app_id
    } else {
        context
            .app_id()
            .filter(|value| *value > 0)
            .unwrap_or_else(default_app_id)
    };
    crate::routing::enforce_platform_app(context, app_id)?;
    if app_id <= 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "app_id must be positive".to_string(),
        });
    }
    Ok(app_id)
}

/// Requires the supplied mailbox identity to match the authenticated device.
fn authorize_mailbox_device(
    context: &RpcContext,
    account_id: i64,
    device_id: i64,
) -> ProtocolResult<()> {
    if context.user_id() != Some(account_id) || context.device_id() != device_id {
        return Err(ProtocolError::RpcError {
            code: error_code::PERMISSION_DENIED,
            message: "mailbox device does not match authenticated context".to_string(),
        });
    }
    Ok(())
}

/// Measures ciphertext on the server before the mailbox quota check.
fn proto_to_domain(item: ProtoP2pMailboxItem) -> ProtocolResult<P2pMailboxItem> {
    if item.size_bytes < 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "size_bytes must be non-negative".to_string(),
        });
    }
    let size_bytes = item.encrypted_payload.len() as u64;
    Ok(P2pMailboxItem {
        app_id: item.app_id,
        item_id: item.item_id,
        sender_account_id: item.sender_account_id,
        sender_device_id: item.sender_device_id,
        target_account_id: item.target_account_id,
        target_device_id: item.target_device_id,
        payload_type: item.payload_type,
        encrypted_payload: item.encrypted_payload,
        encrypted_file_refs: item.encrypted_file_refs,
        size_bytes,
        route: item.route,
        delivery_state: item.delivery_state,
        trace_id: item.trace_id,
        created_at: item.created_at,
        expires_at: item.expires_at,
    })
}

fn domain_to_proto(item: P2pMailboxItem) -> ProtoP2pMailboxItem {
    ProtoP2pMailboxItem {
        item_id: item.item_id,
        app_id: item.app_id,
        sender_account_id: item.sender_account_id,
        sender_device_id: item.sender_device_id,
        target_account_id: item.target_account_id,
        target_device_id: item.target_device_id,
        payload_type: item.payload_type,
        encrypted_payload: item.encrypted_payload,
        encrypted_file_refs: item.encrypted_file_refs,
        created_at: item.created_at,
        expires_at: item.expires_at,
        size_bytes: item.size_bytes.min(i64::MAX as u64) as i64,
        route: item.route,
        delivery_state: item.delivery_state,
        trace_id: item.trace_id,
    }
}

fn state_to_proto(state: P2pMailboxState) -> ProtoP2pMailboxState {
    ProtoP2pMailboxState {
        app_id: state.app_id,
        account_id: state.target_account_id,
        device_id: state.target_device_id,
        pending_count: state.item_count as i64,
        total_size_bytes: state.total_size_bytes.min(i64::MAX as u64) as i64,
        quota_bytes: DEFAULT_MAILBOX_QUOTA_BYTES as i64,
        oldest_created_at: 0,
    }
}

/// RPC handler for the `p2p.mailbox.*` API group.
pub struct P2pMailboxMethodHandler<S>
where
    S: P2pMailboxStore,
{
    method_id: i32,
    service: Arc<P2pMailboxService<S>>,
    default_app_id: fn() -> i64,
}

impl<S> P2pMailboxMethodHandler<S>
where
    S: P2pMailboxStore,
{
    pub fn new(method_id: i32, service: Arc<P2pMailboxService<S>>) -> Self {
        Self {
            method_id,
            service,
            default_app_id: || 1,
        }
    }

    fn handle_put_batch(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pMailboxPutBatchRequest>(params)?;
        let tenant = context
            .tenant_id()
            .map(uuid::Uuid::parse_str)
            .transpose()
            .map_err(|_| map_mailbox_error(P2pMailboxError::SenderDenied))?;
        let mut items = Vec::with_capacity(request.items.len());
        let mut accepted_item_ids = Vec::with_capacity(request.items.len());

        for proto_item in request.items {
            let mut item = proto_to_domain(proto_item)?;
            item.app_id = context_app_id(context, item.app_id, self.default_app_id)?;
            if item.payload_type == P2pPayloadTypeValue::P2pPayloadCallState as i32 {
                return Err(ProtocolError::RpcError {
                    code: error_code::PERMISSION_DENIED,
                    message: "CALL_STATE_REQUIRES_CALL_RPC".into(),
                });
            }
            if tenant.is_some() {
                authorize_mailbox_device(context, item.sender_account_id, item.sender_device_id)?;
                if item.payload_type == P2pPayloadTypeValue::P2pPayloadCallSignal as i32 {
                    return Err(ProtocolError::RpcError {
                        code: error_code::PERMISSION_DENIED,
                        message: "CALL_SIGNAL_REQUIRES_CALL_RPC".into(),
                    });
                }
            }
            if item.item_id.trim().is_empty() {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "item_id must not be empty".to_string(),
                });
            }
            accepted_item_ids.push(item.item_id.clone());
            items.push(item);
        }

        debug!(
            item_count = items.len(),
            request_id = context.request_id(),
            "p2p mailbox put batch"
        );
        if let Some(tenant) = tenant {
            block_on_mailbox(self.service.put_platform_batch(tenant, items))?;
        } else {
            block_on_mailbox(self.service.put_batch(items))?;
        }
        Ok(P2pMailboxPutBatchResponse {
            success: true,
            accepted_item_ids,
            rejected_item_ids: Vec::new(),
            error_code: String::new(),
        }
        .encode_to_vec())
    }

    fn handle_get_state(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pMailboxGetStateRequest>(params)?;
        let app_id = context_app_id(context, request.app_id, self.default_app_id)?;
        authorize_mailbox_device(context, request.account_id, request.device_id)?;
        let state = block_on_mailbox(self.service.get_state(
            app_id,
            request.account_id,
            request.device_id,
        ))?;
        Ok(P2pMailboxGetStateResponse {
            state: Some(state_to_proto(state)),
        }
        .encode_to_vec())
    }

    fn handle_pull(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pMailboxPullRequest>(params)?;
        let app_id = context_app_id(context, request.app_id, self.default_app_id)?;
        authorize_mailbox_device(context, request.account_id, request.device_id)?;
        let limit = if request.limit <= 0 {
            DEFAULT_MAILBOX_PULL_LIMIT
        } else {
            (request.limit as usize).min(MAX_MAILBOX_PULL_LIMIT)
        };
        let items = block_on_mailbox(self.service.pull(P2pMailboxPullQuery {
            app_id,
            target_account_id: request.account_id,
            target_device_id: request.device_id,
            limit,
            now_ms: now_ms(),
            include_call_state: request.include_call_state,
        }))?;
        let updated_at = now_ms();
        Ok(P2pMailboxPullResponse {
            items: items.into_iter().map(domain_to_proto).collect(),
            next_cursor: Some(P2pMailboxPullCursor {
                app_id,
                account_id: request.account_id,
                device_id: request.device_id,
                cursor: updated_at.to_string(),
                updated_at,
            }),
        }
        .encode_to_vec())
    }

    fn handle_ack_delete(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pMailboxAckDeleteRequest>(params)?;
        let app_id = context_app_id(context, request.app_id, self.default_app_id)?;
        authorize_mailbox_device(context, request.account_id, request.device_id)?;
        let mut requested_ids = request.item_ids;
        let mut seen = HashSet::with_capacity(requested_ids.len());
        requested_ids.retain(|id| seen.insert(id.clone()));
        let deleted_item_ids = block_on_mailbox(self.service.ack_delete_items(
            app_id,
            request.account_id,
            request.device_id,
            requested_ids.clone(),
        ))?;
        let deleted = deleted_item_ids.iter().collect::<HashSet<_>>();
        let missing_item_ids = requested_ids
            .into_iter()
            .filter(|item_id| !deleted.contains(item_id))
            .collect();
        Ok(P2pMailboxAckDeleteResponse {
            deleted_item_ids,
            missing_item_ids,
        }
        .encode_to_vec())
    }

    fn handle_clear_expired(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pMailboxClearExpiredRequest>(params)?;
        let app_id = context_app_id(context, request.app_id, self.default_app_id)?;
        let server_now = now_ms();
        let before_time = if request.before_time > 0 {
            if context.tenant_id().is_some() {
                request.before_time.min(server_now)
            } else {
                request.before_time
            }
        } else {
            server_now
        };
        let deleted = block_on_mailbox(self.service.clear_expired_for_app(app_id, before_time))?;
        info!(
            app_id,
            deleted,
            request_id = context.request_id(),
            "p2p mailbox clear expired"
        );
        Ok(P2pMailboxClearExpiredResponse {
            deleted_count: deleted as i64,
            deleted_bytes: 0,
        }
        .encode_to_vec())
    }
}

impl<S> RpcHandler for P2pMailboxMethodHandler<S>
where
    S: P2pMailboxStore,
{
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        match self.method_id {
            x if x == ApiMethodId::ApiP2pMailboxputbatch as i32 => {
                self.handle_put_batch(context, params)
            }
            x if x == ApiMethodId::ApiP2pMailboxgetstate as i32 => {
                self.handle_get_state(context, params)
            }
            x if x == ApiMethodId::ApiP2pMailboxpull as i32 => self.handle_pull(context, params),
            x if x == ApiMethodId::ApiP2pMailboxackdelete as i32 => {
                self.handle_ack_delete(context, params)
            }
            x if x == ApiMethodId::ApiP2pMailboxclearexpired as i32 => {
                self.handle_clear_expired(context, params)
            }
            other => Err(ProtocolError::InvalidConstructorId(other)),
        }
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Register P2P mailbox handlers into the gateway registry.
pub fn register_p2p_mailbox_handlers<S>(
    mut register: impl FnMut(MethodMeta, Box<dyn RpcHandler>),
    default_app_id: fn() -> i64,
    service: Arc<P2pMailboxService<S>>,
) where
    S: P2pMailboxStore,
{
    let methods = [
        (
            ApiMethodId::ApiP2pMailboxputbatch as i32,
            "p2p.mailboxPutBatch",
            true,
        ),
        (
            ApiMethodId::ApiP2pMailboxgetstate as i32,
            "p2p.mailboxGetState",
            false,
        ),
        (
            ApiMethodId::ApiP2pMailboxpull as i32,
            "p2p.mailboxPull",
            false,
        ),
        (
            ApiMethodId::ApiP2pMailboxackdelete as i32,
            "p2p.mailboxAckDelete",
            true,
        ),
        (
            ApiMethodId::ApiP2pMailboxclearexpired as i32,
            "p2p.mailboxClearExpired",
            true,
        ),
    ];

    for (method_id, name, mutating) in methods {
        register(
            MethodMeta {
                method_id,
                name: name.to_string(),
                mutating,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(P2pMailboxMethodHandler {
                method_id,
                service: Arc::clone(&service),
                default_app_id,
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::p2p::mailbox::MemoryP2pMailboxStore;

    /// The registry uses the host fallback only where it is allowed by the authenticated scope.
    #[test]
    fn mailbox_state_uses_the_host_app_and_preserves_platform_scope() {
        let method = ApiMethodId::ApiP2pMailboxgetstate as i32;
        let mut handler = None;
        register_p2p_mailbox_handlers(
            |meta, registered| {
                if meta.method_id == method {
                    handler = Some(registered);
                }
            },
            || 672,
            Arc::new(P2pMailboxService::new(MemoryP2pMailboxStore::default())),
        );
        let handler = handler.expect("mailbox getState handler");
        let request = P2pMailboxGetStateRequest {
            app_id: 0,
            account_id: 10,
            device_id: 1001,
        }
        .encode_to_vec();
        let context = |app_id, tenant_id| {
            RpcContext::builder()
                .connection_id("mailbox-scope-fixture".into())
                .session_id(1)
                .request_id(1)
                .user_id(Some(10))
                .device_id(1001)
                .method_id(method)
                .app_id(app_id)
                .tenant_id(tenant_id)
                .build()
        };
        let unscoped = handler.handle(&context(None, None), &request).unwrap();
        let state = P2pMailboxGetStateResponse::decode(unscoped.as_slice())
            .unwrap()
            .state
            .unwrap();
        assert_eq!(state.app_id, 672);
        let tenant = Some("00000000-0000-4000-8000-000000000001".into());
        let error = handler
            .handle(&context(None, tenant), &request)
            .unwrap_err();
        assert!(matches!(
            error,
            ProtocolError::RpcError {
                code: error_code::PERMISSION_DENIED,
                ..
            }
        ));
    }
}
