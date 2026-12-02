//! Persistence for native account verification codes.

use chrono::{DateTime, Duration, Utc};
use diesel::{
    sql_types::{BigInt, Binary, Integer, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, Rng};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::repository::RepositoryError;

use super::{host_app::RedactedBind, TenantTx};

const ISSUE_LIMIT: usize = 10;
const MAX_FAILURES: i32 = 5;

/// Scope of a native account verification code.
#[derive(Clone, Copy)]
pub enum NativeOtpPurpose {
    Register,
    Login,
}

impl NativeOtpPurpose {
    /// Returns the value persisted with the verification code.
    fn as_str(self) -> &'static str {
        match self {
            Self::Register => "register",
            Self::Login => "login",
        }
    }
}

/// Trusted route context for a verified anonymous device and canonical contact.
#[derive(Clone, Copy)]
pub struct NativeOtpContext<'a> {
    pub tenant_id: Uuid,
    pub device_key_id: Uuid,
    pub login_id: &'a str,
    pub purpose: NativeOtpPurpose,
}

/// Outcome of an issuance attempt. The plaintext code is for notification delivery only.
pub enum NativeOtpIssuance {
    Issued {
        challenge_id: Uuid,
        code: Zeroizing<String>,
        expires_at: DateTime<Utc>,
    },
    RateLimited {
        retry_at: DateTime<Utc>,
    },
}

/// PostgreSQL authority for native account verification codes.
pub struct NativeOtpRepository;

#[derive(QueryableByName)]
struct IssueTime {
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

#[derive(QueryableByName)]
struct Challenge {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Binary)]
    code_hash: Vec<u8>,
    #[diesel(sql_type = Integer)]
    attempts: i32,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    consumed_at: Option<DateTime<Utc>>,
}

impl NativeOtpRepository {
    /// Issues a code or returns the next time the contact can receive one.
    /// An enclosing transaction may queue delivery before the challenge becomes visible.
    pub fn issue(
        conn: &mut PgConnection,
        scope: NativeOtpContext<'_>,
        key: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<NativeOtpIssuance, RepositoryError> {
        let contact = contact_hash(scope, key);
        let result = TenantTx::run(conn, scope.tenant_id, |conn| {
            lock_contact(conn, &contact)?;
            let recent = diesel::sql_query(
                "SELECT created_at FROM mp_auth.native_otp_challenge
                 WHERE tenant_id = $1 AND contact_hash = $2
                   AND created_at > $3 - interval '24 hours'
                 ORDER BY created_at DESC LIMIT $4",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<Binary, _>(RedactedBind(contact.as_slice()))
            .bind::<Timestamptz, _>(now)
            .bind::<BigInt, _>(ISSUE_LIMIT as i64)
            .load::<IssueTime>(conn)?;
            let retry_at = [
                recent
                    .first()
                    .map(|row| row.created_at + Duration::minutes(1)),
                recent
                    .get(ISSUE_LIMIT - 1)
                    .map(|row| row.created_at + Duration::hours(24)),
            ]
            .into_iter()
            .flatten()
            .max();
            if let Some(retry_at) = retry_at.filter(|retry_at| *retry_at > now) {
                return Ok(NativeOtpIssuance::RateLimited { retry_at });
            }
            let id = Uuid::now_v7();
            let code = Zeroizing::new(format!("{:06}", OsRng.gen_range(0..1_000_000_u32)));
            let digest: [u8; 32] = code_mac(key, id, &code).finalize().into_bytes().into();
            let expires_at = now
                .checked_add_signed(Duration::minutes(10))
                .ok_or_else(|| {
                    RepositoryError::Validation("verification code expiry overflow".into())
                })?;
            let inserted = diesel::sql_query(
                "INSERT INTO mp_auth.native_otp_challenge
                   (id, tenant_id, device_key_id, purpose, contact_hash, code_hash, created_at, expires_at)
                 SELECT $1, $2, d.id, $4, $5, $6, $7, $8
                 FROM mp_auth.device_key d
                 JOIN mp_identity.host_app h ON h.tenant_id = d.tenant_id AND h.id = d.host_app_id
                 JOIN public.tenants t ON t.id = d.tenant_id AND t.state = 'active'
                 WHERE d.tenant_id = $2 AND d.id = $3 AND d.state = 'active'
                   AND d.user_id IS NULL AND d.bound_host_session_id IS NULL
                   AND h.user_source = 'native' AND h.state = 'active'
                 FOR SHARE OF d",
            )
            .bind::<SqlUuid, _>(id)
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.device_key_id)
            .bind::<Text, _>(scope.purpose.as_str())
            .bind::<Binary, _>(RedactedBind(contact.as_slice()))
            .bind::<Binary, _>(RedactedBind(digest.as_slice()))
            .bind::<Timestamptz, _>(now)
            .bind::<Timestamptz, _>(expires_at)
            .execute(conn)?;
            if inserted != 1 {
                return Err(RepositoryError::NotFound("eligible native device".into()));
            }
            Ok(NativeOtpIssuance::Issued {
                challenge_id: id,
                code,
                expires_at,
            })
        });
        tracing::debug!(tenant_id = %scope.tenant_id, purpose = scope.purpose.as_str(),
            issued = matches!(&result, Ok(NativeOtpIssuance::Issued { .. })),
            "native verification code issuance resolved");
        result
    }

    /// Accepts the latest code once and records rejected attempts.
    /// A rejected code is a normal outcome so its failure count can commit.
    pub fn consume(
        conn: &mut PgConnection,
        scope: NativeOtpContext<'_>,
        key: &[u8; 32],
        code: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let contact = contact_hash(scope, key);
        let result = TenantTx::run(conn, scope.tenant_id, |conn| {
            lock_contact(conn, &contact)?;
            let challenge = diesel::sql_query(
                "SELECT id, code_hash, attempts, created_at, expires_at, consumed_at
                 FROM mp_auth.native_otp_challenge
                 WHERE tenant_id = $1 AND contact_hash = $2 AND device_key_id = $3 AND purpose = $4
                   AND created_at > $5 - interval '10 minutes'
                 ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<Binary, _>(RedactedBind(contact.as_slice()))
            .bind::<SqlUuid, _>(scope.device_key_id)
            .bind::<Text, _>(scope.purpose.as_str())
            .bind::<Timestamptz, _>(now)
            .get_result::<Challenge>(conn)
            .optional()?;
            let Some(challenge) = challenge.filter(|challenge| {
                challenge.created_at <= now
                    && now < challenge.expires_at
                    && challenge.attempts < MAX_FAILURES
                    && challenge.consumed_at.is_none()
            }) else {
                return Ok(false);
            };
            let valid = code_mac(key, challenge.id, code)
                .verify_slice(&challenge.code_hash)
                .is_ok();
            diesel::sql_query(
                "UPDATE mp_auth.native_otp_challenge
                 SET attempts = $3, consumed_at = $4 WHERE tenant_id = $1 AND id = $2",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(challenge.id)
            .bind::<Integer, _>(challenge.attempts + i32::from(!valid))
            .bind::<Nullable<Timestamptz>, _>(valid.then_some(now))
            .execute(conn)?;
            Ok(valid)
        });
        tracing::debug!(tenant_id = %scope.tenant_id, purpose = scope.purpose.as_str(),
            consumed = matches!(&result, Ok(true)), "native verification code check resolved");
        result
    }
}

/// Serializes contact quota and code checks across requests and server processes.
fn lock_contact(conn: &mut PgConnection, contact: &[u8; 32]) -> Result<(), RepositoryError> {
    diesel::sql_query("SELECT pg_advisory_xact_lock(hashtextextended(encode($1, 'hex'), 60))")
        .bind::<Binary, _>(RedactedBind(contact.as_slice()))
        .execute(conn)?;
    Ok(())
}

/// Derives a stable quota key without storing the user's contact address.
fn contact_hash(scope: NativeOtpContext<'_>, key: &[u8; 32]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts a fixed-length key");
    mac.update(b"mp-native-otp:contact:v1\0");
    mac.update(scope.tenant_id.as_bytes());
    mac.update(scope.login_id.as_bytes());
    mac.finalize().into_bytes().into()
}

/// Binds a six-digit code to one challenge under a dedicated HMAC domain.
fn code_mac(key: &[u8; 32], id: Uuid, code: &str) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts a fixed-length key");
    mac.update(b"mp-native-otp:code:v1\0");
    mac.update(id.as_bytes());
    mac.update(code.as_bytes());
    mac
}
