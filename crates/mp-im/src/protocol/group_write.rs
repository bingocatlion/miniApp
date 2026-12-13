//! Shared transaction and publication boundary for group mutations.

use crate::{
    envelope::{rpc::PgPool, sync::has_sync_baseline},
    groups::{GroupStateUpdate, GroupStorageError},
    protocol::auth_scope::{auth_session_scope_from_context, AuthSessionScope},
    updates::types::UpdatesStorageError,
};
use diesel::{Connection, PgConnection};
use im_protocol::{
    protocol::{input_user, InputUser},
    server::rpc::RpcCancellationToken,
    ProtocolError, ProtocolResult, RpcContext,
};
use std::sync::Arc;
use uuid::Uuid;

type Quota = dyn Fn(i64) -> ProtocolResult<()> + Send + Sync;
type Publisher = dyn Fn(&GroupStateUpdate) -> Result<(), UpdatesStorageError> + Send + Sync;

/// Admits only a negotiated, authenticated connection with its in-memory sync baseline.
pub(super) fn group_write_scope(
    context: &RpcContext,
    not_negotiated: &str,
) -> ProtocolResult<AuthSessionScope> {
    if !context.message_envelope_v2() {
        return Err(rpc_error(501, not_negotiated));
    }
    let scope = auth_session_scope_from_context(context)?;
    scope
        .validate()
        .map_err(|_| rpc_error(401, "AUTH_SESSION_SCOPE_INVALID"))?;
    if scope.tenant_id.is_nil() {
        return Err(rpc_error(401, "AUTH_SESSION_SCOPE_INVALID"));
    }
    if !context.envelope_sync_gate_open() {
        return Err(rpc_error(428, "SYNC_BASELINE_REQUIRED"));
    }
    Ok(scope)
}

/// Validates the caller's durable non-nil operation identifier.
pub(super) fn group_operation_id(input: Option<&str>, reason: &str) -> ProtocolResult<Uuid> {
    input
        .and_then(|id| Uuid::parse_str(id).ok())
        .filter(|id| !id.is_nil())
        .ok_or_else(|| rpc_error(400, reason))
}

/// Resolves a same-application member or the authenticated caller where self is supported.
pub(super) fn scoped_group_user(
    input: InputUser,
    scope: &AuthSessionScope,
    allow_self: bool,
) -> Option<i64> {
    match input.kind {
        Some(input_user::Kind::InputUser(user))
            if user.user_id > 0 && user.app_id.is_none_or(|app| app == scope.app_id) =>
        {
            Some(user.user_id)
        }
        Some(input_user::Kind::InputUserSelf(_)) if allow_self => Some(scope.user_id),
        _ => None,
    }
}

/// Holds the serving pool and host admission and publication hooks.
pub(super) struct GroupWriter {
    pool: PgPool,
    check_quota: Arc<Quota>,
    publish: Arc<Publisher>,
}

impl GroupWriter {
    /// Binds one mutation to the serving host's policy and account-state publisher.
    pub(super) fn new(
        pool: PgPool,
        check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
        publish: impl Fn(&GroupStateUpdate) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            pool,
            check_quota: Arc::new(check_quota),
            publish: Arc::new(publish),
        }
    }

    /// Commits receipt and state together, then publishes even if the caller timed out during commit.
    pub(super) async fn commit(
        &self,
        scope: AuthSessionScope,
        cancellation: RpcCancellationToken,
        unavailable: &'static str,
        map_error: fn(GroupStorageError) -> ProtocolError,
        write: impl FnOnce(
                &mut PgConnection,
                &AuthSessionScope,
            ) -> Result<(Vec<u8>, Vec<GroupStateUpdate>), GroupStorageError>
            + Send
            + 'static,
    ) -> ProtocolResult<Vec<u8>> {
        check_cancelled(&cancellation).map_err(map_error)?;
        (self.check_quota)(scope.app_id)?;
        let pool = self.pool.clone();
        let publish = Arc::clone(&self.publish);
        tokio::task::spawn_blocking(move || {
            check_cancelled(&cancellation).map_err(map_error)?;
            let mut conn = pool.get().map_err(|_| rpc_error(503, unavailable))?;
            check_cancelled(&cancellation).map_err(map_error)?;
            if !has_sync_baseline(&mut conn, &scope).map_err(|_| rpc_error(503, unavailable))? {
                return Err(rpc_error(428, "SYNC_BASELINE_REQUIRED"));
            }
            let (response, updates) = conn
                .transaction::<_, GroupStorageError, _>(|tx| {
                    check_cancelled(&cancellation)?;
                    let result = write(tx, &scope)?;
                    check_cancelled(&cancellation)?;
                    Ok(result)
                })
                .map_err(map_error)?;
            drop(conn);
            for update in &updates {
                if publish(update).is_err() {
                    tracing::warn!(
                        app_id = update.app_id,
                        "committed group state push unavailable"
                    );
                }
            }
            Ok(response)
        })
        .await
        .map_err(|_| rpc_error(503, unavailable))?
    }
}

/// Aborts an uncommitted operation using the group error boundary.
fn check_cancelled(cancellation: &RpcCancellationToken) -> Result<(), GroupStorageError> {
    if cancellation.is_cancelled() {
        Err(GroupStorageError::Validation("RPC_CANCELLED".into()))
    } else {
        Ok(())
    }
}

/// Encodes one bounded public group error.
pub(super) fn rpc_error(code: i32, message: &str) -> ProtocolError {
    ProtocolError::RpcError {
        code,
        message: message.into(),
    }
}
