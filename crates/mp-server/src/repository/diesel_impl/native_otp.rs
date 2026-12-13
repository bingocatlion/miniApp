//! Purpose-bound email challenges for native account registration and sign-in.

use argon2::Argon2;
use chrono::{DateTime, Duration, Utc};
use diesel::{
    sql_types::{Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use rand::{rngs::OsRng, Rng};
use serde_json::json;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use super::{device_session::DeviceSessionBinding, host_app::RedactedBind};
use crate::{
    errors::ErrorCode,
    outbox::{NewMailOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn},
    repository::RepositoryError,
};

pub(crate) const OTP_LIFETIME_SECONDS: i64 = 600;

/// Associates a challenge with its operation and, for sign-in, the account that existed at issuance.
#[derive(Clone, Copy)]
pub(super) enum OtpTarget {
    Registration,
    Login(Option<Uuid>),
}

impl OtpTarget {
    /// Keeps the registration namespace stable across service upgrades.
    fn purpose(self) -> String {
        match self {
            Self::Registration => "register".into(),
            Self::Login(Some(user)) => format!("login:{user}"),
            Self::Login(None) => "login:unknown".into(),
        }
    }

    /// Suppresses delivery for unknown accounts while retaining the same public receipt and quota.
    fn template(self) -> Option<&'static str> {
        match self {
            Self::Registration => Some("native_registration_otp"),
            Self::Login(Some(_)) => Some("native_login_otp"),
            Self::Login(None) => None,
        }
    }
}

#[derive(QueryableByName)]
struct OtpIssueLimit {
    #[diesel(sql_type = Bool)]
    blocked: bool,
}

#[derive(QueryableByName)]
struct OtpChallenge {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Binary)]
    code_hash: Vec<u8>,
}

/// Rates by case-insensitive destination and binds verification to purpose, host, device and exact login ID.
fn challenge_scope(
    binding: DeviceSessionBinding,
    email: &str,
    target: OtpTarget,
) -> (String, String) {
    let recipient = hex::encode(Sha256::digest(email.to_ascii_lowercase().as_bytes()));
    let bucket = format!("mp-auth.native-otp:{}:{recipient}:", binding.tenant_id);
    let login = hex::encode(Sha256::digest(email.as_bytes()));
    let subject = format!(
        "{bucket}{}:{}:{}:{login}",
        target.purpose(),
        binding.host_app_id,
        binding.device_key_id
    );
    (bucket, subject)
}

/// Derives a salted, memory-hard verifier for a short one-time code.
fn hash_code(id: Uuid, code: &str) -> Result<[u8; 32], RepositoryError> {
    let mut hash = [0; 32];
    Argon2::default()
        .hash_password_into(code.as_bytes(), id.as_bytes(), &mut hash)
        .map_err(|_| RepositoryError::Internal("native OTP hashing failed".into()))?;
    Ok(hash)
}

/// Reserves the destination quota and enqueues the email in the same transaction as the challenge.
pub(super) fn issue_email_otp(
    tx: &mut TenantTxConn<'_>,
    binding: DeviceSessionBinding,
    email: &str,
    target: OtpTarget,
    now: DateTime<Utc>,
) -> Result<Result<(), ErrorCode>, RepositoryError> {
    let (bucket, subject) = challenge_scope(binding, email, target);
    let conn = tx.connection();
    diesel::sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind::<Text, _>(RedactedBind(bucket.as_str()))
        .execute(conn)?;
    let pattern = format!("{bucket}%");
    let limit = diesel::sql_query(
        "SELECT (count(*) >= 10 OR coalesce(max(created_at) > $2 - interval '60 seconds', false)) AS blocked
         FROM mp_auth.mfa_challenge WHERE subject_kind = 'native_login' AND subject_id LIKE $1
           AND created_at > $2 - interval '24 hours'",
    )
    .bind::<Text, _>(RedactedBind(pattern.as_str()))
    .bind::<Timestamptz, _>(now)
    .get_result::<OtpIssueLimit>(conn)?;
    if limit.blocked {
        return Ok(Err(ErrorCode::RateLimited));
    }
    let id = Uuid::new_v4();
    let code = format!("{:06}", OsRng.gen_range(0..1_000_000));
    let hash = hash_code(id, &code)?;
    let template = target.template();
    let stored_hash = template.map(|_| RedactedBind(hash.as_slice()));
    let expires = now + Duration::seconds(OTP_LIFETIME_SECONDS);
    diesel::sql_query(
        "INSERT INTO mp_auth.mfa_challenge
            (id, subject_kind, subject_id, method, code_hash, expires_at, created_at, updated_at)
         VALUES ($1, 'native_login', $2, 'email', $3, $4, $5, $5)",
    )
    .bind::<SqlUuid, _>(id)
    .bind::<Text, _>(RedactedBind(subject.as_str()))
    .bind::<Nullable<Binary>, _>(stored_hash)
    .bind::<Timestamptz, _>(expires)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    if let Some(template) = template {
        PostgresOutboxWriter.write_mail(
            tx,
            NewMailOutbox {
                to_addr: email.to_owned(),
                template: template.into(),
                locale: "zh-CN".into(),
                params: json!({"code": code, "expires_at": expires.to_rfc3339()}),
            },
        )?;
    }
    Ok(Ok(()))
}

/// Counts verification attempts and consumes only the latest eligible code for the authenticated scope.
pub(super) fn consume_email_otp(
    conn: &mut PgConnection,
    binding: DeviceSessionBinding,
    email: &str,
    target: OtpTarget,
    otp: &str,
    now: DateTime<Utc>,
) -> Result<bool, RepositoryError> {
    let (_, subject) = challenge_scope(binding, email, target);
    let challenge = diesel::sql_query(
        "SELECT id, code_hash FROM mp_auth.mfa_challenge WHERE id = (
             SELECT id FROM mp_auth.mfa_challenge WHERE subject_kind = 'native_login'
               AND subject_id = $1 AND method = 'email'
             ORDER BY created_at DESC, id DESC LIMIT 1
         ) AND code_hash IS NOT NULL AND verified_at IS NULL AND attempts < 5 AND expires_at > $2 FOR UPDATE",
    )
    .bind::<Text, _>(RedactedBind(subject.as_str()))
    .bind::<Timestamptz, _>(now)
    .get_result::<OtpChallenge>(conn)
    .optional()?;
    let Some(challenge) = challenge else {
        return Ok(false);
    };
    let hash = hash_code(challenge.id, otp)?;
    let verified = bool::from(hash.as_slice().ct_eq(&challenge.code_hash));
    let changed = diesel::sql_query(
        "UPDATE mp_auth.mfa_challenge SET attempts = attempts + 1,
             verified_at = CASE WHEN $2 THEN $3 ELSE NULL END, updated_at = $3
         WHERE id = $1 AND verified_at IS NULL AND attempts < 5 AND expires_at > $3",
    )
    .bind::<SqlUuid, _>(challenge.id)
    .bind::<Bool, _>(verified)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(changed == 1 && verified)
}
