//! Native account credential verification and atomic device-session binding.

use argon2::{Argon2, PasswordHash, PasswordVerifier};
use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{BigInt, Binary, Bool, Integer, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::{
    device_key::{lock_active_host, DeviceScope},
    device_session::{DeviceSessionBinding, DeviceSessionRepository},
    host_app::RedactedBind,
    native_otp::{self, OtpTarget},
    TenantTx,
};
use crate::{errors::ErrorCode, repository::RepositoryError};

#[derive(QueryableByName)]
struct NativeUser {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Nullable<Text>)]
    password_hash: Option<String>,
    #[diesel(sql_type = Nullable<Integer>)]
    max_devices: Option<i32>,
}

#[derive(QueryableByName)]
struct DeviceCount {
    #[diesel(sql_type = BigInt)]
    occupied: i64,
}

#[derive(QueryableByName)]
struct NativeHost {
    #[diesel(sql_type = Text)]
    user_source: String,
}

#[derive(QueryableByName)]
pub(super) struct NativeDevice {
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub(super) user_id: Option<Uuid>,
}

#[derive(QueryableByName)]
struct FailureCounter {
    #[diesel(sql_type = Integer)]
    failures: i32,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    locked_until: Option<DateTime<Utc>>,
}

/// A business rejection can commit counters before becoming an HTTP error.
pub(crate) enum NativeLoginOutcome {
    Authenticated(Uuid),
    Denied(ErrorCode),
}

/// A password or a one-time email sign-in code on an already proven device.
pub(crate) enum NativeCredential {
    Password(String),
    EmailOtp(String),
}

/// Verifies a native credential and binds only the authenticated, still-active device session.
pub(crate) fn login(
    conn: &mut PgConnection,
    binding: DeviceSessionBinding,
    digest: &[u8; 32],
    login_id: &str,
    credential: NativeCredential,
    now: DateTime<Utc>,
) -> Result<NativeLoginOutcome, RepositoryError> {
    let result = TenantTx::run(conn, binding.tenant_id, |conn| {
        if let Some(denial) = native_host_denial(conn, binding)? {
            return Ok(NativeLoginOutcome::Denied(denial));
        }
        let subject = format!("native:{}:{login_id}", binding.tenant_id);
        diesel::sql_query(
            "INSERT INTO mp_auth.sign_in_throttle(subject, updated_at) VALUES ($1, $2)
             ON CONFLICT (subject) DO NOTHING",
        )
        .bind::<Text, _>(RedactedBind(subject.as_str()))
        .bind::<Timestamptz, _>(now)
        .execute(conn)?;
        let mut counter = diesel::sql_query(
            "SELECT failures, locked_until FROM mp_auth.sign_in_throttle WHERE subject = $1 FOR UPDATE",
        )
        .bind::<Text, _>(RedactedBind(subject.as_str()))
        .get_result::<FailureCounter>(conn)?;
        if let Some(until) = counter.locked_until {
            if until > now {
                return Ok(NativeLoginOutcome::Denied(ErrorCode::RateLimited));
            }
            diesel::sql_query("UPDATE mp_auth.sign_in_throttle SET failures = 0, locked_until = NULL, updated_at = $2 WHERE subject = $1")
                .bind::<Text, _>(RedactedBind(subject.as_str())).bind::<Timestamptz, _>(now).execute(conn)?;
            counter.failures = 0;
        }
        let user = diesel::sql_query(
            "SELECT u.id, u.password_hash,
                CASE WHEN t.plan_id IS NULL THEN coalesce(plan.max_devices_per_user, 10)
                     ELSE plan.max_devices_per_user END AS max_devices
             FROM mp_auth.mp_user u JOIN public.tenants t ON t.id = u.tenant_id
             LEFT JOIN LATERAL (
                 SELECT p.max_devices_per_user FROM mp_saas.tenant_plan p
                 WHERE p.id = t.plan_id OR (t.plan_id IS NULL AND p.is_default)
                 ORDER BY p.id LIMIT 1
             ) AS plan ON true
             WHERE u.tenant_id = $1 AND u.source = 'native' AND u.login_id = $2 AND u.state = 'active'
               AND (NOT $3 OR u.login_id_kind = 'email')
             FOR UPDATE OF u",
        )
        .bind::<SqlUuid, _>(binding.tenant_id)
        .bind::<Text, _>(RedactedBind(login_id))
        .bind::<Bool, _>(matches!(credential, NativeCredential::EmailOtp(_)))
        .get_result::<NativeUser>(conn)
        .optional()?;
        let Some(user) = user else {
            return record_failure(conn, &subject, now);
        };
        if let NativeCredential::Password(ref password) = credential {
            let verified = user
                .password_hash
                .as_deref()
                .and_then(|hash| PasswordHash::new(hash).ok())
                .is_some_and(|hash| {
                    Argon2::default()
                        .verify_password(password.as_bytes(), &hash)
                        .is_ok()
                });
            if !verified {
                return record_failure(conn, &subject, now);
            }
            if counter.failures >= 5 {
                return Ok(NativeLoginOutcome::Denied(ErrorCode::MfaRequired));
            }
        }
        let Some(device) = lock_native_device(conn, binding)? else {
            return Ok(NativeLoginOutcome::Denied(ErrorCode::OAuthTokenRevoked));
        };
        if DeviceSessionRepository::lookup_digest(conn, digest, now)? != Some(binding) {
            return Ok(NativeLoginOutcome::Denied(ErrorCode::OAuthTokenRevoked));
        }
        if let NativeCredential::EmailOtp(code) = credential {
            let target = OtpTarget::Login(Some(user.id));
            if !native_otp::consume_email_otp(conn, binding, login_id, target, &code, now)? {
                return record_failure(conn, &subject, now);
            }
        }
        if device.user_id.is_some_and(|id| id != user.id) {
            return Ok(NativeLoginOutcome::Denied(ErrorCode::PermissionDenied));
        }
        if device.user_id.is_none() {
            let limit = user
                .max_devices
                .filter(|limit| *limit >= 0)
                .ok_or_else(|| {
                    RepositoryError::Configuration("native device limit unavailable".into())
                })?;
            let count = diesel::sql_query(
                "SELECT count(*) AS occupied FROM mp_auth.device_key
                 WHERE tenant_id = $1 AND user_id = $2 AND id <> $3 AND state = 'active'",
            )
            .bind::<SqlUuid, _>(binding.tenant_id)
            .bind::<SqlUuid, _>(user.id)
            .bind::<SqlUuid, _>(binding.device_key_id)
            .get_result::<DeviceCount>(conn)?;
            if count.occupied >= i64::from(limit) {
                return Ok(NativeLoginOutcome::Denied(ErrorCode::DeviceLimitExceeded));
            }
        }
        bind_native_device(conn, binding, digest, user.id, now)?;
        diesel::sql_query(
            "UPDATE mp_auth.sign_in_throttle SET failures = 0, updated_at = $2 WHERE subject = $1",
        )
        .bind::<Text, _>(RedactedBind(subject.as_str()))
        .bind::<Timestamptz, _>(now)
        .execute(conn)?;
        Ok(NativeLoginOutcome::Authenticated(user.id))
    });
    tracing::debug!(
        authenticated = matches!(result, Ok(NativeLoginOutcome::Authenticated(_))),
        "native device login resolved"
    );
    result
}

/// Locks the host's current authority and returns any reason to deny native account access.
pub(super) fn native_host_denial(
    conn: &mut PgConnection,
    binding: DeviceSessionBinding,
) -> Result<Option<ErrorCode>, RepositoryError> {
    let scope = DeviceScope {
        tenant_id: binding.tenant_id,
        host_app_id: binding.host_app_id,
    };
    if !lock_active_host(conn, scope)? {
        return Ok(Some(ErrorCode::OAuthTokenRevoked));
    }
    let host = diesel::sql_query(
        "SELECT user_source FROM mp_identity.host_app WHERE tenant_id = $1 AND id = $2",
    )
    .bind::<SqlUuid, _>(binding.tenant_id)
    .bind::<SqlUuid, _>(binding.host_app_id)
    .get_result::<NativeHost>(conn)?;
    Ok((host.user_source != "native").then_some(ErrorCode::PermissionDenied))
}

/// Serializes native binding changes on the current active device row.
pub(super) fn lock_native_device(
    conn: &mut PgConnection,
    binding: DeviceSessionBinding,
) -> Result<Option<NativeDevice>, RepositoryError> {
    Ok(diesel::sql_query(
        "SELECT user_id FROM mp_auth.device_key WHERE tenant_id = $1 AND host_app_id = $2
         AND id = $3 AND state = 'active' AND bound_host_session_id IS NULL FOR NO KEY UPDATE",
    )
    .bind::<SqlUuid, _>(binding.tenant_id)
    .bind::<SqlUuid, _>(binding.host_app_id)
    .bind::<SqlUuid, _>(binding.device_key_id)
    .get_result::<NativeDevice>(conn)
    .optional()?)
}

/// Binds the locked device and its proven session inside the caller's transaction.
pub(super) fn bind_native_device(
    conn: &mut PgConnection,
    binding: DeviceSessionBinding,
    digest: &[u8; 32],
    user: Uuid,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "UPDATE mp_auth.device_key SET user_id = $4
         WHERE tenant_id = $1 AND host_app_id = $2 AND id = $3",
    )
    .bind::<SqlUuid, _>(binding.tenant_id)
    .bind::<SqlUuid, _>(binding.host_app_id)
    .bind::<SqlUuid, _>(binding.device_key_id)
    .bind::<SqlUuid, _>(user)
    .execute(conn)?;
    let changed = diesel::sql_query(
        "UPDATE mp_auth.device_session SET user_id = $4
         WHERE tenant_id = $1 AND device_key_id = $2 AND token_hash = $3 AND created_at = $5
           AND revoked_at IS NULL AND expires_at > $6",
    )
    .bind::<SqlUuid, _>(binding.tenant_id)
    .bind::<SqlUuid, _>(binding.device_key_id)
    .bind::<Binary, _>(RedactedBind(digest.as_slice()))
    .bind::<SqlUuid, _>(user)
    .bind::<Timestamptz, _>(binding.created_at)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    if changed != 1 {
        return Err(RepositoryError::Internal(
            "native account device session changed concurrently".into(),
        ));
    }
    Ok(())
}

/// Commits rejected credential attempts by returning a business outcome instead of rolling back.
fn record_failure(
    conn: &mut PgConnection,
    subject: &str,
    now: DateTime<Utc>,
) -> Result<NativeLoginOutcome, RepositoryError> {
    let counter = diesel::sql_query(
        "UPDATE mp_auth.sign_in_throttle SET failures = LEAST(failures + 1, 10),
         locked_until = CASE WHEN failures >= 9 THEN $2 + interval '15 minutes' ELSE NULL END,
         updated_at = $2 WHERE subject = $1 RETURNING failures, locked_until",
    )
    .bind::<Text, _>(RedactedBind(subject))
    .bind::<Timestamptz, _>(now)
    .get_result::<FailureCounter>(conn)?;
    Ok(NativeLoginOutcome::Denied(if counter.failures >= 10 {
        ErrorCode::RateLimited
    } else {
        ErrorCode::AuthFailed
    }))
}
