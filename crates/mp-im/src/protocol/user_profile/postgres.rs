//! On-demand reads through the platform's scoped profile projection.

use std::time::Duration;

use diesel::prelude::*;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::{BigInt, Nullable, Text, Uuid as SqlUuid};
use im_protocol::protocol::{ApiMethodId, UsersGetFullUserResponse};
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;
use uuid::Uuid;

use super::{decode_full_user_target, display_user, full_user_result, PlatformImUserProfile};
use crate::protocol::auth_scope::auth_session_scope_from_context;
use crate::tenancy::run_for_tenant;

type PgPool = Pool<ConnectionManager<PgConnection>>;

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
    #[diesel(sql_type = Nullable<Text>)]
    nickname: Option<String>,
}

/// Reads only the current nickname allowed by the authenticated tenant and host scope.
pub async fn find_platform_im_profile(
    pool: PgPool,
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
) -> Result<Option<PlatformImUserProfile>, ProfileReadError> {
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        let row = run_for_tenant(&mut conn, tenant_id, |conn| {
            diesel::sql_query("SELECT nickname FROM mp_im.read_protocol_user_profile($1, $2, $3)")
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
        Ok(row.map(|row| PlatformImUserProfile {
            nickname: row.nickname,
        }))
    })
    .await?
}

/// Handles display lookups for platform-authenticated Wire2 connections.
pub struct PostgresUsersGetFullUserHandler(PgPool);

impl PostgresUsersGetFullUserHandler {
    /// Uses the gateway's restricted PostgreSQL pool for profile queries.
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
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
                find_platform_im_profile(self.0.clone(), scope.tenant_id, scope.app_id, target)
                    .await
                    .map_err(|_| {
                        tracing::warn!(
                            app_id = scope.app_id,
                            request_id = context.request_id(),
                            "IM display profile lookup failed"
                        );
                        ProtocolError::InternalError("IM display profile lookup failed".into())
                    })?
                    .ok_or_else(|| ProtocolError::RpcError {
                        code: 404,
                        message: "user not found".into(),
                    })?;
            let user = display_user(target, None, profile.nickname.as_deref(), None);
            Ok(UsersGetFullUserResponse {
                result: Some(full_user_result(target, user)),
            }
            .encode_to_vec())
        })
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUsersGetfulluser as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}
