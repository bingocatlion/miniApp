//! Native email registration, with an expiring challenge and an atomic Notify handoff.

use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Text, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::PublicIdKind;
use rand::rngs::OsRng;
use uuid::Uuid;

use super::{
    device_session::{DeviceSessionBinding, DeviceSessionRepository},
    host_app::RedactedBind,
    native_login::{bind_native_device, lock_native_device, native_host_denial},
    native_otp::{self, OtpTarget},
    TenantTx,
};
use crate::{errors::ErrorCode, repository::RepositoryError};

pub(crate) use super::native_otp::OTP_LIFETIME_SECONDS;

/// Public purposes accepted by the native email OTP endpoint.
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EmailOtpPurpose {
    Register,
    Login,
}

/// Authoritative scope, token digest, and clock for a native device operation.
pub(crate) struct NativeDeviceAuthority {
    pub(crate) binding: DeviceSessionBinding,
    pub(crate) digest: [u8; 32],
    pub(crate) now: DateTime<Utc>,
}

/// A business rejection may commit an OTP attempt before becoming an HTTP error.
pub(crate) type SignupResult<T> = Result<Result<T, ErrorCode>, RepositoryError>;

/// Allocated public identity, with the username assigned by the shared database trigger.
#[derive(QueryableByName)]
pub(crate) struct RegisteredIdentity {
    #[diesel(sql_type = Text)]
    pub(crate) user_ref: String,
    #[diesel(sql_type = Text)]
    pub(crate) username: String,
}

#[derive(QueryableByName)]
struct LoginRecipient {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

/// Checks the unbound device under the same transaction and locks used by native login.
fn unbound_device_denial(
    conn: &mut PgConnection,
    authority: &NativeDeviceAuthority,
) -> Result<Option<ErrorCode>, RepositoryError> {
    let binding = authority.binding;
    if let Some(denial) = native_host_denial(conn, binding)? {
        return Ok(Some(denial));
    }
    let Some(device) = lock_native_device(conn, binding)? else {
        return Ok(Some(ErrorCode::OAuthTokenRevoked));
    };
    if DeviceSessionRepository::lookup_digest(conn, &authority.digest, authority.now)?
        != Some(binding)
    {
        return Ok(Some(ErrorCode::OAuthTokenRevoked));
    }
    Ok((device.user_id.is_some() || binding.user_id.is_some())
        .then_some(ErrorCode::PermissionDenied))
}

/// Checks the native device and queues the purpose-specific email without disclosing account existence.
pub(crate) fn issue_email_otp(
    conn: &mut PgConnection,
    authority: NativeDeviceAuthority,
    email: &str,
    purpose: EmailOtpPurpose,
) -> SignupResult<()> {
    let outcome = TenantTx::run_outbox(conn, authority.binding.tenant_id, |tx| {
        let conn = tx.connection();
        if let Some(denial) = unbound_device_denial(conn, &authority)? {
            return Ok(Err(denial));
        }
        let target = match purpose {
            EmailOtpPurpose::Register => OtpTarget::Registration,
            EmailOtpPurpose::Login => {
                let recipient = diesel::sql_query(
                    "SELECT id FROM mp_auth.mp_user WHERE tenant_id = $1 AND source = 'native'
                       AND login_id_kind = 'email' AND login_id = $2 AND state = 'active'",
                )
                .bind::<SqlUuid, _>(authority.binding.tenant_id)
                .bind::<Text, _>(RedactedBind(email))
                .get_result::<LoginRecipient>(conn)
                .optional()?;
                OtpTarget::Login(recipient.map(|user| user.id))
            }
        };
        native_otp::issue_email_otp(tx, authority.binding, email, target, authority.now)
    });
    tracing::debug!(
        accepted = matches!(outcome, Ok(Ok(()))),
        "native email OTP request resolved"
    );
    outcome
}

/// Consumes a matching challenge and creates and binds the native account atomically.
pub(crate) fn register_email(
    conn: &mut PgConnection,
    authority: NativeDeviceAuthority,
    email: &str,
    password: &str,
    otp: &str,
) -> SignupResult<RegisteredIdentity> {
    let binding = authority.binding;
    let now = authority.now;
    let outcome = TenantTx::run(conn, binding.tenant_id, |conn| {
        if let Some(denial) = unbound_device_denial(conn, &authority)? {
            return Ok(Err(denial));
        }
        if !native_otp::consume_email_otp(conn, binding, email, OtpTarget::Registration, otp, now)?
        {
            return Ok(Err(ErrorCode::MfaRequired));
        }
        let password_hash = Argon2::default()
            .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
            .map_err(|_| RepositoryError::Internal("native password hashing failed".into()))?
            .to_string();
        let id = Uuid::now_v7();
        let user_ref = PublicIdKind::EndUser.encode(id.as_u128());
        let user = diesel::sql_query(
            "INSERT INTO mp_auth.mp_user (id, tenant_id, user_ref, source, login_id, login_id_kind,
                                           email, password_hash)
             VALUES ($1, $2, $3, 'native', $4, 'email', $4, $5)
             ON CONFLICT (tenant_id, login_id_kind, login_id) DO NOTHING RETURNING user_ref, username",
        )
        .bind::<SqlUuid, _>(id)
        .bind::<SqlUuid, _>(binding.tenant_id)
        .bind::<Text, _>(&user_ref)
        .bind::<Text, _>(RedactedBind(email))
        .bind::<Text, _>(RedactedBind(password_hash.as_str()))
        .get_result::<RegisteredIdentity>(conn)
        .optional()?;
        let Some(user) = user else {
            return Ok(Err(ErrorCode::UserExists));
        };
        bind_native_device(conn, binding, &authority.digest, id, now)?;
        Ok(Ok(user))
    });
    tracing::debug!(
        registered = matches!(outcome, Ok(Ok(_))),
        "native email registration resolved"
    );
    outcome
}
