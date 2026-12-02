//! Registers and authenticates native accounts against their anonymous devices.

use std::sync::LazyLock;

use argon2::{
    password_hash::{rand_core::OsRng, SaltString},
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
};
use chrono::{DateTime, Duration, Utc};
use diesel::{
    sql_types::{Bool, Integer, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use hmac::{Hmac, Mac};
use mp_kernel::ids::PublicIdKind;
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    device_binding::{DeviceBindingError, DeviceBindingRepository},
    device_session::{DeviceSessionBinding, DeviceSessionRepository, IssuedDeviceSession},
    host_app::RedactedBind,
    native_otp::{NativeOtpContext, NativeOtpIssuance, NativeOtpPurpose, NativeOtpRepository},
    TenantTx,
};
use crate::{
    outbox::native_otp::{enqueue, NativeOtpChannel, NativeOtpDelivery},
    repository::RepositoryError,
};

const OTP_AFTER: i32 = 5;
const LOCK_AFTER: i32 = 10;
const FAILURE_WINDOW: Duration = Duration::minutes(5);
const LOCK_PERIOD: Duration = Duration::minutes(15);

/// Exactly one login secret, retained in zeroizing storage.
pub(crate) enum NativeLoginCredential {
    Password(Zeroizing<String>),
    Otp(Zeroizing<String>),
}

/// Authenticated anonymous device with validated login input.
pub(crate) struct NativeAccountRequest<'a> {
    pub binding: DeviceSessionBinding,
    pub digest: &'a [u8; 32],
    pub login_id: &'a str,
    pub login_id_kind: &'static str,
    pub key: &'a [u8; 32],
    pub now: DateTime<Utc>,
}

/// Input rejections are outcomes so failure counters can commit.
pub(crate) enum NativeAccountOutcome {
    Bound(IssuedDeviceSession),
    InvalidDeviceMode,
    StaleDevice,
    InvalidCredentials,
    OtpRequired,
    LockedUntil(DateTime<Utc>),
    UserExists,
    OtpQueued { expires_at: DateTime<Utc> },
}

impl NativeAccountRequest<'_> {
    /// Restricts the code to the selected tenant, device and account operation.
    fn otp_scope(&self, purpose: NativeOtpPurpose) -> NativeOtpContext<'_> {
        NativeOtpContext {
            tenant_id: self.binding.tenant_id,
            device_key_id: self.binding.device_key_id,
            login_id: self.login_id,
            purpose,
        }
    }

    /// Verifies the code for this contact, device and operation inside the caller's transaction.
    fn consume_otp(
        &self,
        conn: &mut PgConnection,
        purpose: NativeOtpPurpose,
        code: &str,
    ) -> Result<bool, RepositoryError> {
        NativeOtpRepository::consume(conn, self.otp_scope(purpose), self.key, code, self.now)
    }
}

/// Issues the challenge and its notification intent under the same tenant transaction.
pub(crate) fn queue_otp(
    conn: &mut PgConnection,
    input: NativeAccountRequest<'_>,
    purpose: NativeOtpPurpose,
) -> Result<NativeAccountOutcome, DeviceBindingError> {
    Ok(TenantTx::run_outbox(conn, input.binding.tenant_id, |tx| {
        let conn = tx.connection();
        if !native_host(conn, input.binding)? {
            return Ok(NativeAccountOutcome::InvalidDeviceMode);
        }
        if DeviceSessionRepository::lookup_digest(conn, input.digest, input.now)?
            != Some(input.binding)
        {
            return Ok(NativeAccountOutcome::StaleDevice);
        }
        match NativeOtpRepository::issue(conn, input.otp_scope(purpose), input.key, input.now)? {
            NativeOtpIssuance::RateLimited { retry_at } => {
                Ok(NativeAccountOutcome::LockedUntil(retry_at))
            }
            NativeOtpIssuance::Issued {
                challenge_id,
                code,
                expires_at,
            } => {
                let channel = match input.login_id_kind {
                    "email" => NativeOtpChannel::Email,
                    "phone" => NativeOtpChannel::Sms,
                    _ => {
                        return Err(RepositoryError::Validation(
                            "invalid native contact kind".into(),
                        ))
                    }
                };
                enqueue(
                    tx,
                    NativeOtpDelivery {
                        challenge_id,
                        channel,
                        destination: input.login_id,
                        code: &code,
                        created_at: input.now,
                        expires_at,
                    },
                    input.key,
                )?;
                Ok(NativeAccountOutcome::OtpQueued { expires_at })
            }
        }
    })?)
}

#[derive(QueryableByName)]
struct Account {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Nullable<Text>)]
    password_hash: Option<String>,
}

#[derive(QueryableByName)]
struct Failures {
    #[diesel(sql_type = Integer)]
    failures: i32,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    locked_until: Option<DateTime<Utc>>,
    #[diesel(sql_type = Timestamptz)]
    last_failed_at: DateTime<Utc>,
}

#[derive(QueryableByName)]
struct NativeHost {
    #[diesel(sql_type = Bool)]
    eligible: bool,
}

/// Commits failures or consumes a correct credential together with the new device session.
pub(crate) fn login(
    conn: &mut PgConnection,
    input: NativeAccountRequest<'_>,
    credential: NativeLoginCredential,
) -> Result<NativeAccountOutcome, DeviceBindingError> {
    let tenant = input.binding.tenant_id;
    let result = TenantTx::run_with(conn, tenant, |conn| {
        if !native_host(conn, input.binding)? {
            return Ok(NativeAccountOutcome::InvalidDeviceMode);
        }
        let subject = throttle_subject(input.key, tenant, input.login_id);
        // The advisory lock serializes attempts even before a throttle row exists.
        diesel::sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1, 62))")
            .bind::<Text, _>(&subject)
            .execute(conn)?;
        if DeviceSessionRepository::lookup_digest(conn, input.digest, input.now)?
            != Some(input.binding)
        {
            return Ok(NativeAccountOutcome::StaleDevice);
        }
        let previous = diesel::sql_query(
            "SELECT failures, locked_until, coalesce(last_failed_at, updated_at) AS last_failed_at
             FROM mp_auth.sign_in_throttle WHERE subject = $1",
        )
        .bind::<Text, _>(&subject)
        .get_result::<Failures>(conn)
        .optional()?;
        if let Some(until) = previous
            .as_ref()
            .and_then(|row| row.locked_until)
            .filter(|until| *until > input.now)
        {
            return Ok(NativeAccountOutcome::LockedUntil(until));
        }
        let failures = previous
            .filter(|row| {
                row.locked_until.is_none() && input.now - row.last_failed_at < FAILURE_WINDOW
            })
            .map_or(0, |row| row.failures);
        if failures >= OTP_AFTER && matches!(&credential, NativeLoginCredential::Password(_)) {
            return Ok(NativeAccountOutcome::OtpRequired);
        }
        let account = diesel::sql_query(
            "SELECT id, password_hash FROM mp_auth.mp_user
             WHERE tenant_id = $1 AND login_id_kind = $2 AND login_id = $3
               AND source = 'native' AND state = 'active'",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<Text, _>(input.login_id_kind)
        .bind::<Text, _>(RedactedBind(input.login_id))
        .get_result::<Account>(conn)
        .optional()?;
        let verified = match &credential {
            NativeLoginCredential::Password(password) => verify_password(
                password,
                account
                    .as_ref()
                    .and_then(|account| account.password_hash.as_deref()),
            ),
            NativeLoginCredential::Otp(code) => {
                input.consume_otp(conn, NativeOtpPurpose::Login, code)?
            }
        };
        let Some(account) = account.filter(|_| verified) else {
            return Ok(record_failure(conn, &subject, failures + 1, input.now)?);
        };
        let issued = DeviceBindingRepository::bind_authenticated_native(
            conn,
            input.binding,
            input.digest,
            account.id,
            input.now,
        )?;
        diesel::sql_query("DELETE FROM mp_auth.sign_in_throttle WHERE subject = $1")
            .bind::<Text, _>(&subject)
            .execute(conn)?;
        Ok(NativeAccountOutcome::Bound(issued))
    });
    tracing::debug!(tenant_id = %tenant, bound = matches!(&result, Ok(NativeAccountOutcome::Bound(_))),
        "native account login resolved");
    result
}

/// Consumes a registration code, creates the user and binds the device in one transaction.
pub(crate) fn register(
    conn: &mut PgConnection,
    input: NativeAccountRequest<'_>,
    password: &str,
    otp: &str,
) -> Result<NativeAccountOutcome, DeviceBindingError> {
    let tenant = input.binding.tenant_id;
    let result = TenantTx::run_with(conn, tenant, |conn| {
        if !native_host(conn, input.binding)? {
            return Ok(NativeAccountOutcome::InvalidDeviceMode);
        }
        if DeviceSessionRepository::lookup_digest(conn, input.digest, input.now)?
            != Some(input.binding)
        {
            return Ok(NativeAccountOutcome::StaleDevice);
        }
        if !input.consume_otp(conn, NativeOtpPurpose::Register, otp)? {
            return Ok(NativeAccountOutcome::InvalidCredentials);
        }
        let password_hash = Argon2::default()
            .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
            .map_err(|_| RepositoryError::Internal("native password hashing failed".into()))?
            .to_string();
        let user = Uuid::now_v7();
        let inserted = diesel::sql_query(
            "INSERT INTO mp_auth.mp_user (id, tenant_id, user_ref, source, login_id, login_id_kind, password_hash)
             VALUES ($1,$2,$3,'native',$4,$5,$6)
             ON CONFLICT (tenant_id, login_id_kind, login_id) DO NOTHING",
        )
        .bind::<SqlUuid, _>(user)
        .bind::<SqlUuid, _>(tenant)
        .bind::<Text, _>(PublicIdKind::EndUser.encode(user.as_u128()))
        .bind::<Text, _>(RedactedBind(input.login_id))
        .bind::<Text, _>(input.login_id_kind)
        .bind::<Text, _>(RedactedBind(password_hash.as_str()))
        .execute(conn)?;
        if inserted == 0 {
            return Ok(NativeAccountOutcome::UserExists);
        }
        let issued = DeviceBindingRepository::bind_authenticated_native(
            conn,
            input.binding,
            input.digest,
            user,
            input.now,
        )?;
        Ok(NativeAccountOutcome::Bound(issued))
    });
    tracing::debug!(tenant_id = %tenant, registered = matches!(&result, Ok(NativeAccountOutcome::Bound(_))),
        "native account registration resolved");
    result
}

/// Requires anonymous authority and the native identity policy of the verified host.
fn native_host(
    conn: &mut PgConnection,
    binding: DeviceSessionBinding,
) -> Result<bool, RepositoryError> {
    if binding.user_id.is_some() || binding.host_session_id.is_some() {
        return Ok(false);
    }
    Ok(diesel::sql_query(
        "SELECT EXISTS (
            SELECT 1 FROM mp_identity.host_app
            WHERE tenant_id = $1 AND id = $2 AND user_source = 'native' AND state = 'active'
         ) AS eligible",
    )
    .bind::<SqlUuid, _>(binding.tenant_id)
    .bind::<SqlUuid, _>(binding.host_app_id)
    .get_result::<NativeHost>(conn)?
    .eligible)
}

/// Counts a rejected proof and records an account-level lock at the threshold.
fn record_failure(
    conn: &mut PgConnection,
    subject: &str,
    failures: i32,
    now: DateTime<Utc>,
) -> Result<NativeAccountOutcome, RepositoryError> {
    let lock = (failures >= LOCK_AFTER).then(|| now + LOCK_PERIOD);
    diesel::sql_query(
        "INSERT INTO mp_auth.sign_in_throttle (subject, failures, locked_until, last_failed_at)
         VALUES ($1,$2,$3,$4)
         ON CONFLICT (subject) DO UPDATE SET failures = excluded.failures,
             locked_until = excluded.locked_until, last_failed_at = excluded.last_failed_at",
    )
    .bind::<Text, _>(subject)
    .bind::<Integer, _>(failures)
    .bind::<Nullable<Timestamptz>, _>(lock)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(match lock {
        Some(until) => NativeAccountOutcome::LockedUntil(until),
        None if failures == OTP_AFTER => NativeAccountOutcome::OtpRequired,
        None => NativeAccountOutcome::InvalidCredentials,
    })
}

/// Derives a stable per-tenant throttle subject without retaining the contact address.
fn throttle_subject(key: &[u8; 32], tenant: Uuid, login_id: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts a fixed-length key");
    mac.update(b"mp-native-login:throttle:v1\0");
    mac.update(tenant.as_bytes());
    mac.update(login_id.as_bytes());
    format!(
        "native:{tenant}:{}",
        hex::encode(mac.finalize().into_bytes())
    )
}

/// Performs a full Argon2id check even for unknown, disabled or passwordless accounts.
fn verify_password(password: &str, saved: Option<&str>) -> bool {
    static DUMMY: LazyLock<String> = LazyLock::new(|| {
        let salt = SaltString::encode_b64(b"native-login-dummy").expect("valid fixed salt");
        Argon2::default()
            .hash_password(b"public fallback verifier", &salt)
            .expect("valid Argon2id fallback verifier parameters")
            .to_string()
    });
    let parsed = saved
        .and_then(|value| PasswordHash::new(value).ok())
        .filter(|hash| hash.algorithm.as_str() == "argon2id");
    let real = parsed.is_some();
    let hash = parsed.unwrap_or_else(|| PasswordHash::new(&DUMMY).expect("generated verifier"));
    let verified = Argon2::default()
        .verify_password(password.as_bytes(), &hash)
        .is_ok();
    real && verified
}
