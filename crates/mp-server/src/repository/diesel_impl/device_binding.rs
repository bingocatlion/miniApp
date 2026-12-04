//! Atomic account binding and device session issuance.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{BigInt, Binary, Integer, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::{
    device_key::{lock_active_host, DeviceScope},
    device_session::{
        DeviceSessionBinding, DeviceSessionProof, DeviceSessionRepository, IssuedDeviceSession,
    },
    host_app::RedactedBind,
    revocation::CredentialDigestRow,
    TenantTx,
};
use crate::repository::RepositoryError;

/// Failures of a device session request that can bind an authenticated host user.
#[derive(Debug, thiserror::Error)]
pub enum DeviceBindingError {
    #[error("invalid device or host session binding")]
    InvalidBinding,
    #[error("the user's device limit is reached")]
    DeviceLimit,
    #[error(transparent)]
    Repository(#[from] RepositoryError),
}

impl From<diesel::result::Error> for DeviceBindingError {
    /// Wraps Diesel errors without interpreting them as identity failures.
    fn from(error: diesel::result::Error) -> Self {
        RepositoryError::from(error).into()
    }
}

/// PostgreSQL authority for binding an authenticated account to a device.
pub struct DeviceBindingRepository;

#[derive(QueryableByName, Eq, PartialEq)]
struct DeviceBinding {
    #[diesel(sql_type = Nullable<SqlUuid>)]
    user_id: Option<Uuid>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    bound_host_session_id: Option<Uuid>,
}

#[derive(QueryableByName, Eq, PartialEq)]
struct HostSession {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    user_id: Uuid,
}

#[derive(QueryableByName)]
struct UserQuota {
    #[diesel(sql_type = Nullable<Integer>)]
    max_devices: Option<i32>,
}

#[derive(QueryableByName)]
struct DeviceCount {
    #[diesel(sql_type = BigInt)]
    occupied: i64,
}

#[derive(QueryableByName)]
struct NativeDeviceProof {
    #[diesel(sql_type = Binary)]
    public_key: Vec<u8>,
    #[diesel(sql_type = Text)]
    host_key_environment: String,
}

impl DeviceBindingRepository {
    /// Binds an already authenticated native user to the device that presented an anonymous session.
    /// The caller must verify the user's login credentials before supplying the account ID.
    pub fn bind_authenticated_native(
        conn: &mut PgConnection,
        session: DeviceSessionBinding,
        digest: &[u8; 32],
        authenticated_user: Uuid,
        now: DateTime<Utc>,
    ) -> Result<IssuedDeviceSession, DeviceBindingError> {
        Self::bind_authenticated_native_with_effects(conn, session, digest, authenticated_user, now)
            .map(|(issued, _)| issued)
    }

    /// Issues the bound session and returns the digests the outer caller can evict after commit.
    pub(crate) fn bind_authenticated_native_with_effects(
        conn: &mut PgConnection,
        session: DeviceSessionBinding,
        digest: &[u8; 32],
        authenticated_user: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(IssuedDeviceSession, Vec<[u8; 32]>), DeviceBindingError> {
        if session.user_id.is_some() || session.host_session_id.is_some() {
            return Err(DeviceBindingError::InvalidBinding);
        }
        let scope = DeviceScope {
            tenant_id: session.tenant_id,
            host_app_id: session.host_app_id,
        };
        let result = TenantTx::run_with(conn, scope.tenant_id, |conn| {
            if !lock_active_host(conn, scope)? {
                return Err(DeviceBindingError::InvalidBinding);
            }
            let quota = lock_user_quota(conn, scope, authenticated_user, "native")?;
            let proof = lock_native_device(conn, session, digest)?;
            if DeviceSessionRepository::lookup_digest(conn, digest, now)? != Some(session) {
                return Err(DeviceBindingError::InvalidBinding);
            }
            let key: [u8; 32] = proof.public_key.try_into().map_err(|_| {
                RepositoryError::Configuration("invalid enrolled device key".into())
            })?;
            bind_user(
                conn,
                scope,
                session.device_key_id,
                authenticated_user,
                None,
                quota,
            )?;
            let revoked = diesel::sql_query(
                "UPDATE mp_auth.device_session SET revoked_at = $3
                 WHERE tenant_id = $1 AND device_key_id = $2 AND user_id IS NULL
                   AND revoked_at IS NULL AND created_at > $3 - interval '24 hours'
                   AND expires_at > $3
                 RETURNING token_hash::bytea AS token_hash",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(session.device_key_id)
            .bind::<Timestamptz, _>(now)
            .load::<CredentialDigestRow>(conn)?
            .into_iter()
            .map(CredentialDigestRow::into_digest)
            .collect::<Result<Vec<_>, _>>()?;
            let issued = DeviceSessionRepository::issue(
                conn,
                scope,
                DeviceSessionProof {
                    device_key_id: session.device_key_id,
                    public_key: &key,
                    host_session_id: None,
                    host_key_environment: &proof.host_key_environment,
                },
                now,
            )?;
            Ok((issued, revoked))
        });
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id,
            device_key_id = %session.device_key_id, issued = result.is_ok(),
            "native account device binding resolved");
        result
    }

    /// Binds or renews a verified device, and issues the session in the same transaction.
    pub fn issue(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
        public_key: &[u8; 32],
        host_token_hash: Option<&[u8; 32]>,
        host_key_environment: &str,
        now: DateTime<Utc>,
    ) -> Result<IssuedDeviceSession, DeviceBindingError> {
        let result = TenantTx::run_with(conn, scope.tenant_id, |conn| {
            if !lock_active_host(conn, scope)? {
                return Err(DeviceBindingError::InvalidBinding);
            }
            let observed = load_device(conn, scope, device_key_id, public_key, false)?;
            let host_session_id = observed
                .bound_host_session_id
                .filter(|_| host_token_hash.is_none());
            let session = if host_token_hash.is_some() || host_session_id.is_some() {
                let hint = resolve_host_session(
                    conn,
                    scope,
                    host_token_hash,
                    host_session_id,
                    now,
                    false,
                )?;
                let quota = lock_user_quota(conn, scope, hint.user_id, "host")?;
                let session =
                    resolve_host_session(conn, scope, host_token_hash, host_session_id, now, true)?;
                if session != hint {
                    return Err(DeviceBindingError::InvalidBinding);
                }
                Some((session, quota))
            } else {
                None
            };
            let current = load_device(conn, scope, device_key_id, public_key, true)?;
            if host_token_hash.is_none() && current != observed {
                return Err(DeviceBindingError::InvalidBinding);
            }
            if let Some((session, quota)) = &session {
                if host_token_hash.is_some() {
                    bind_user(
                        conn,
                        scope,
                        device_key_id,
                        session.user_id,
                        Some(session.id),
                        *quota,
                    )?;
                } else if current.user_id != Some(session.user_id) {
                    return Err(DeviceBindingError::InvalidBinding);
                }
            }
            DeviceSessionRepository::issue(
                conn,
                scope,
                DeviceSessionProof {
                    device_key_id,
                    public_key,
                    host_session_id: session.map(|(session, _)| session.id),
                    host_key_environment,
                },
                now,
            )
            .map_err(|error| match error {
                RepositoryError::NotFound(_) => DeviceBindingError::InvalidBinding,
                error => error.into(),
            })
        });
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id,
            %device_key_id, supplied_host_token = host_token_hash.is_some(), issued = result.is_ok(),
            "device session binding resolved");
        result
    }
}

/// Locks only the anonymous device presented to an active native host and reads its key provenance.
fn lock_native_device(
    conn: &mut PgConnection,
    session: DeviceSessionBinding,
    digest: &[u8; 32],
) -> Result<NativeDeviceProof, DeviceBindingError> {
    diesel::sql_query(
        "SELECT d.public_key, s.host_key_environment::text AS host_key_environment
         FROM mp_auth.device_key d
         JOIN mp_identity.host_app h ON h.tenant_id = d.tenant_id AND h.id = d.host_app_id
         JOIN mp_auth.device_session s ON s.tenant_id = d.tenant_id AND s.device_key_id = d.id
         WHERE d.tenant_id = $1 AND d.host_app_id = $2 AND d.id = $3
           AND d.state = 'active' AND d.user_id IS NULL AND d.bound_host_session_id IS NULL
           AND h.user_source = 'native' AND s.token_hash = $4 AND s.created_at = $5
         FOR NO KEY UPDATE OF d",
    )
    .bind::<SqlUuid, _>(session.tenant_id)
    .bind::<SqlUuid, _>(session.host_app_id)
    .bind::<SqlUuid, _>(session.device_key_id)
    .bind::<Binary, _>(RedactedBind(digest.as_slice()))
    .bind::<Timestamptz, _>(session.created_at)
    .get_result(conn)
    .optional()?
    .ok_or(DeviceBindingError::InvalidBinding)
}

/// Reads the device proof and optionally obtains its write lock after user authority is locked.
fn load_device(
    conn: &mut PgConnection,
    scope: DeviceScope,
    id: Uuid,
    key: &[u8; 32],
    lock: bool,
) -> Result<DeviceBinding, DeviceBindingError> {
    let lock = if lock { "FOR NO KEY UPDATE" } else { "" };
    diesel::sql_query(format!(
        "SELECT user_id, bound_host_session_id FROM mp_auth.device_key
         WHERE tenant_id = $1 AND host_app_id = $2 AND id = $3 AND public_key = $4
           AND state = 'active' {lock}"
    ))
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(scope.host_app_id)
    .bind::<SqlUuid, _>(id)
    .bind::<Binary, _>(key.as_slice())
    .get_result::<DeviceBinding>(conn)
    .optional()?
    .ok_or(DeviceBindingError::InvalidBinding)
}

/// Resolves one valid host session and optionally locks it after the owning user's row is locked.
fn resolve_host_session(
    conn: &mut PgConnection,
    scope: DeviceScope,
    token_hash: Option<&[u8; 32]>,
    session_id: Option<Uuid>,
    now: DateTime<Utc>,
    lock: bool,
) -> Result<HostSession, DeviceBindingError> {
    let query = if lock {
        "SELECT * FROM mp_auth.lock_host_user_session($1, $2, $3, $4, $5)"
    } else {
        "SELECT * FROM mp_auth.find_host_user_session($1, $2, $3, $4, $5)"
    };
    diesel::sql_query(query)
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<SqlUuid, _>(scope.host_app_id)
        .bind::<Nullable<Binary>, _>(token_hash.map(|digest| RedactedBind(digest.as_slice())))
        .bind::<Nullable<SqlUuid>, _>(session_id)
        .bind::<Timestamptz, _>(now)
        .get_result::<HostSession>(conn)
        .optional()?
        .ok_or(DeviceBindingError::InvalidBinding)
}

/// Serializes competing bindings for the user and resolves the current plan's device limit.
fn lock_user_quota(
    conn: &mut PgConnection,
    scope: DeviceScope,
    user_id: Uuid,
    source: &str,
) -> Result<i32, DeviceBindingError> {
    let quota = diesel::sql_query(
        "SELECT CASE WHEN t.plan_id IS NULL THEN coalesce(plan.max_devices_per_user, 10)
                     ELSE plan.max_devices_per_user END AS max_devices
         FROM mp_auth.mp_user u
         JOIN public.tenants t ON t.id = u.tenant_id
         LEFT JOIN LATERAL (
             SELECT p.max_devices_per_user FROM mp_saas.tenant_plan p
             WHERE p.id = t.plan_id OR (t.plan_id IS NULL AND p.is_default)
             ORDER BY p.id LIMIT 1
         ) AS plan ON true
         WHERE u.tenant_id = $1 AND u.id = $3 AND u.state = 'active'
           AND u.source = $4 AND ($4 = 'native' OR u.host_app_id = $2)
         FOR UPDATE OF u",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(scope.host_app_id)
    .bind::<SqlUuid, _>(user_id)
    .bind::<Text, _>(source)
    .get_result::<UserQuota>(conn)
    .optional()?
    .ok_or(DeviceBindingError::InvalidBinding)?;
    quota
        .max_devices
        .filter(|limit| *limit >= 0)
        .ok_or_else(|| RepositoryError::Configuration("device limit unavailable".into()).into())
}

/// Checks the stable quota and writes the association held by the current device.
fn bind_user(
    conn: &mut PgConnection,
    scope: DeviceScope,
    device_key_id: Uuid,
    user_id: Uuid,
    host_session_id: Option<Uuid>,
    quota: i32,
) -> Result<(), DeviceBindingError> {
    let count = diesel::sql_query(
        "SELECT count(*) AS occupied FROM mp_auth.device_key
         WHERE tenant_id = $1 AND user_id = $2 AND id <> $3 AND state = 'active'",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(user_id)
    .bind::<SqlUuid, _>(device_key_id)
    .get_result::<DeviceCount>(conn)?;
    if count.occupied >= i64::from(quota) {
        return Err(DeviceBindingError::DeviceLimit);
    }
    diesel::sql_query(
        "UPDATE mp_auth.device_key SET user_id = $4, bound_host_session_id = $5
         WHERE tenant_id = $1 AND host_app_id = $2 AND id = $3",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(scope.host_app_id)
    .bind::<SqlUuid, _>(device_key_id)
    .bind::<SqlUuid, _>(user_id)
    .bind::<Nullable<SqlUuid>, _>(host_session_id)
    .execute(conn)?;
    Ok(())
}
