//! On-demand reads through the platform's scoped profile projection.

use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

use diesel::prelude::*;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::{BigInt, Nullable, Text, Uuid as SqlUuid};
use im_protocol::protocol::{
    user_status, ApiMethodId, UserStatus, UserStatusOfflineCtor, UserStatusOnlineCtor,
};
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use uuid::Uuid;

use super::{
    decode_full_user_target, display_user, encode_full_user_response, profile_not_found,
    PlatformImUserProfile,
};
use crate::cluster::SharedClusterRegistry;
use crate::protocol::auth_scope::auth_session_scope_from_context;
use crate::push::device_presence::ClusterDevicePresence;
use crate::tenancy::run_for_tenant;

type PgPool = Pool<ConnectionManager<PgConnection>>;

const ONLINE_PROFILE_TTL_SECONDS: i64 = 30;

/// Encodes the result of a scoped online-device lookup for the profile response.
fn profile_presence(online: Option<bool>, now: i64) -> Option<UserStatus> {
    let kind = if online? {
        let expires = i32::try_from(now.checked_add(ONLINE_PROFILE_TTL_SECONDS)?).ok()?;
        user_status::Kind::UserStatusOnline(UserStatusOnlineCtor { expires })
    } else {
        user_status::Kind::UserStatusOffline(UserStatusOfflineCtor { was_online: 0 })
    };
    Some(UserStatus { kind: Some(kind) })
}

/// Failures accessing the platform's scoped display profile.
#[derive(Debug, thiserror::Error)]
pub enum ProfileReadError {
    #[error(transparent)]
    Connection(#[from] diesel::r2d2::PoolError),
    #[error(transparent)]
    Database(#[from] diesel::result::Error),
    #[error(transparent)]
    Task(#[from] tokio::task::JoinError),
}

#[derive(QueryableByName)]
struct ProfileRow {
    #[diesel(sql_type = Text)]
    username: String,
    #[diesel(sql_type = Nullable<Text>)]
    nickname: Option<String>,
}

/// Reads the nickname projection while keeping its existing public Rust contract unchanged.
pub async fn find_platform_im_profile(
    pool: PgPool,
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
) -> Result<Option<PlatformImUserProfile>, ProfileReadError> {
    Ok(find_platform_im_identity(pool, tenant_id, app_id, user_id)
        .await?
        .map(|row| PlatformImUserProfile {
            nickname: row.nickname,
        }))
}

/// Reads the active subject's username and nickname through the scoped public-field projection.
async fn find_platform_im_identity(
    pool: PgPool,
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
) -> Result<Option<ProfileRow>, ProfileReadError> {
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        let row = run_for_tenant(&mut conn, tenant_id, |conn| {
            diesel::sql_query(
                "SELECT username, nickname FROM mp_im.read_protocol_user_identity($1, $2, $3)",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<BigInt, _>(app_id)
            .bind::<BigInt, _>(user_id)
            .get_result::<ProfileRow>(conn)
            .optional()
        })?;
        tracing::debug!(
            app_id,
            found = row.is_some(),
            "read scoped IM display profile"
        );
        Ok(row)
    })
    .await?
}

/// Handles display lookups for platform-authenticated Wire2 connections.
pub struct PostgresUsersGetFullUserHandler {
    pool: PgPool,
    device_presence: Arc<ClusterDevicePresence>,
    cluster_registry: Arc<OnceLock<SharedClusterRegistry>>,
}

impl PostgresUsersGetFullUserHandler {
    /// Uses the restricted profile pool and the gateway's shared live socket view.
    pub fn new(
        pool: PgPool,
        device_presence: Arc<ClusterDevicePresence>,
        cluster_registry: Arc<OnceLock<SharedClusterRegistry>>,
    ) -> Self {
        Self {
            pool,
            device_presence,
            cluster_registry,
        }
    }

    /// Resolves presence only after the caller has read the target's scoped profile.
    async fn read_presence(&self, app_id: i64, target: i64) -> Option<UserStatus> {
        let registry = self.cluster_registry.get()?;
        let online = match self
            .device_presence
            .online_devices(registry, app_id, target)
            .await
        {
            Ok(devices) => Some(!devices.is_empty()),
            Err(reason) => {
                tracing::debug!(app_id, reason, "IM profile presence unavailable");
                None
            }
        };
        profile_presence(online, chrono::Utc::now().timestamp())
    }
}

impl RpcHandler for PostgresUsersGetFullUserHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "users.getFullUser requires asynchronous dispatch".into(),
        ))
    }

    fn supports_async_dispatch(&self) -> bool {
        true
    }

    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            let scope = auth_session_scope_from_context(context)?;
            let target = decode_full_user_target(params, scope.user_id)?;
            if cancellation.is_cancelled() {
                return Err(ProtocolError::RpcError {
                    code: 408,
                    message: "RPC_CANCELLED".into(),
                });
            }
            let profile =
                find_platform_im_identity(self.pool.clone(), scope.tenant_id, scope.app_id, target)
                    .await
                    .map_err(|_| {
                        tracing::warn!(
                            app_id = scope.app_id,
                            request_id = context.request_id(),
                            "IM display profile lookup failed"
                        );
                        ProtocolError::InternalError("IM display profile lookup failed".into())
                    })?
                    .ok_or_else(profile_not_found)?;
            let status = tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Err(ProtocolError::RpcError {
                    code: 408,
                    message: "RPC_CANCELLED".into(),
                }),
                status = self.read_presence(scope.app_id, target) => status,
            };
            let user = display_user(
                target,
                Some(&profile.username),
                profile.nickname.as_deref(),
                status,
            );
            Ok(encode_full_user_response(target, user))
        })
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUsersGetfulluser as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A missing cluster result stays unknown and a confirmed offline account has no observed last-seen time.
    #[test]
    fn scoped_profile_presence_distinguishes_unknown_offline_and_online() {
        let now = 1_790_000_000;
        assert_eq!(profile_presence(None, now), None);
        assert_eq!(
            profile_presence(Some(false), now).and_then(|status| status.kind),
            Some(user_status::Kind::UserStatusOffline(
                UserStatusOfflineCtor { was_online: 0 }
            )),
        );
        assert_eq!(
            profile_presence(Some(true), now).and_then(|status| status.kind),
            Some(user_status::Kind::UserStatusOnline(UserStatusOnlineCtor {
                expires: 1_790_000_030,
            })),
        );
    }
}
