//! Transactional redemption of OAuth codes bound to a mini-app and device.

use chrono::{DateTime, TimeDelta, Utc};
use diesel::{
    sql_types::{Array, Binary, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use serde_json::json;
use subtle::ConstantTimeEq;
use uuid::Uuid;

use super::{
    device_session::{DeviceSessionBinding, DeviceSessionRepository},
    host_app::RedactedBind,
    sdk_authorize::SDK_POLICY_CTE,
    TenantTx,
};
use crate::{
    outbox::{NewAnalyticsOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn},
    repository::RepositoryError,
    worker::Clock,
};

pub(crate) const ACCESS_TTL_SECONDS: i64 = 900;

/// Only verified authority, token digests and the PKCE verifier's digest reach the database.
pub(crate) struct RedeemSdkCode<'a> {
    pub binding: DeviceSessionBinding,
    pub session: &'a [u8; 32],
    pub code: &'a [u8; 32],
    pub challenge: Option<&'a str>,
    pub client: &'a str,
    pub app: &'a str,
    pub access: &'a [u8; 32],
    pub refresh: &'a [u8; 32],
    pub now: DateTime<Utc>,
}

/// Business denials are returned as values so revocation and consumption can commit.
pub(crate) enum RedeemOutcome {
    Issued { scopes: Vec<String>, offline: bool },
    InvalidGrant(&'static str),
    Revoked,
}

#[derive(QueryableByName)]
struct CodeRow {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Text)]
    code_challenge: String,
    #[diesel(sql_type = Array<Text>)]
    scopes: Vec<String>,
}

#[derive(QueryableByName)]
struct MiniAppRow {
    #[diesel(sql_type = SqlUuid)]
    miniapp_id: Uuid,
}

/// Locks the authorized code and commits its disposition together with issued or revoked tokens.
pub(crate) fn redeem_sdk_code(
    conn: &mut PgConnection,
    mut input: RedeemSdkCode<'_>,
    clock: &dyn Clock,
) -> Result<RedeemOutcome, RepositoryError> {
    let Some(user) = input.binding.user_id else {
        return Ok(RedeemOutcome::Revoked);
    };
    TenantTx::run(conn, input.binding.tenant_id, |conn| {
        let code = diesel::sql_query(
            "SELECT id, state, expires_at, code_challenge, scopes
             FROM mp_auth.authorization_code
             WHERE tenant_id = $1 AND code_hash = $2 AND client_id = $3
               AND user_id = $4 AND device_key_id = $5 AND redirect_uri IS NULL
             FOR UPDATE",
        )
        .bind::<SqlUuid, _>(input.binding.tenant_id)
        .bind::<Binary, _>(RedactedBind(input.code.as_slice()))
        .bind::<Text, _>(input.client)
        .bind::<SqlUuid, _>(user)
        .bind::<SqlUuid, _>(input.binding.device_key_id)
        .get_result::<CodeRow>(conn)
        .optional()?;
        let Some(code) = code else {
            return Ok(RedeemOutcome::InvalidGrant("invalid_code"));
        };
        input.now = clock.now();

        match code.state.as_str() {
            "consumed" => {
                if DeviceSessionRepository::lookup_digest(conn, input.session, input.now)?
                    != Some(input.binding)
                {
                    return Ok(RedeemOutcome::Revoked);
                }
                revoke_code_tokens(conn, &input, code.id)?;
                return Ok(RedeemOutcome::InvalidGrant("code_reused"));
            }
            "issued" if code.expires_at > input.now => {}
            _ => {
                set_code_state(conn, &input, code.id, "expired")?;
                return Ok(RedeemOutcome::InvalidGrant("code_expired"));
            }
        }

        let matches = input.challenge.is_some_and(|candidate| {
            bool::from(candidate.as_bytes().ct_eq(code.code_challenge.as_bytes()))
        });
        if !matches {
            set_code_state(conn, &input, code.id, "consumed")?;
            return Ok(RedeemOutcome::InvalidGrant("pkce_mismatch"));
        }

        let authority = diesel::sql_query(format!(
            "{SDK_POLICY_CTE}
             SELECT miniapp_id FROM policy
             WHERE user_id = $6 AND device_key_id = $7
               AND NOT EXISTS (SELECT 1 FROM decisions WHERE invalid OR needs_consent)"
        ))
        .bind::<SqlUuid, _>(input.binding.tenant_id)
        .bind::<Binary, _>(RedactedBind(input.session.as_slice()))
        .bind::<Text, _>(input.app)
        .bind::<Timestamptz, _>(input.now)
        .bind::<Array<Text>, _>(&code.scopes)
        .bind::<SqlUuid, _>(user)
        .bind::<SqlUuid, _>(input.binding.device_key_id)
        .get_result::<MiniAppRow>(conn)
        .optional()?;
        let Some(authority) = authority else {
            return Ok(RedeemOutcome::Revoked);
        };
        let offline = code.scopes.iter().any(|scope| scope == "offline_access");
        let family = if offline {
            Some(create_family(conn, &input, code.id, user)?)
        } else {
            None
        };
        write_access(conn, &input, &code, user, family)?;
        set_code_state(conn, &input, code.id, "consumed")?;
        diesel::sql_query(
            "UPDATE mp_auth.consent SET last_used_at = $4
             WHERE tenant_id = $1 AND miniapp_id = $2 AND user_id = $3 AND revoked_at IS NULL",
        )
        .bind::<SqlUuid, _>(input.binding.tenant_id)
        .bind::<SqlUuid, _>(authority.miniapp_id)
        .bind::<SqlUuid, _>(user)
        .bind::<Timestamptz, _>(input.now)
        .execute(conn)?;
        PostgresOutboxWriter.write_analytics(
            &mut TenantTxConn::new(conn, input.binding.tenant_id),
            NewAnalyticsOutbox {
                event: "TokenIssued".into(),
                ts: input.now,
                payload: json!({
                    "app_id": authority.miniapp_id,
                    "grant": "authorization_code",
                    "scopes_count": code.scopes.len(),
                }),
                dedup_key: None,
            },
        )?;
        Ok(RedeemOutcome::Issued {
            scopes: code.scopes,
            offline,
        })
    })
}

/// Moves a previously locked code to a terminal state.
fn set_code_state(
    conn: &mut PgConnection,
    input: &RedeemSdkCode<'_>,
    code: Uuid,
    state: &str,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "UPDATE mp_auth.authorization_code SET state = $3,
           consumed_at = CASE WHEN $3 = 'consumed' THEN $4 ELSE consumed_at END
         WHERE tenant_id = $1 AND id = $2 AND state = 'issued'",
    )
    .bind::<SqlUuid, _>(input.binding.tenant_id)
    .bind::<SqlUuid, _>(code)
    .bind::<Text, _>(state)
    .bind::<Timestamptz, _>(input.now)
    .execute(conn)?;
    Ok(())
}

/// Links the initial refresh receipt to its device and origin code.
fn create_family(
    conn: &mut PgConnection,
    input: &RedeemSdkCode<'_>,
    code: Uuid,
    user: Uuid,
) -> Result<Uuid, RepositoryError> {
    let family = Uuid::now_v7();
    diesel::sql_query(
        "INSERT INTO mp_auth.refresh_family
         (id, tenant_id, user_id, client_id, device_key_id, origin_code_id, created_at, absolute_expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $7 + interval '2160 hours')",
    )
    .bind::<SqlUuid, _>(family)
    .bind::<SqlUuid, _>(input.binding.tenant_id)
    .bind::<SqlUuid, _>(user)
    .bind::<Text, _>(input.client)
    .bind::<SqlUuid, _>(input.binding.device_key_id)
    .bind::<SqlUuid, _>(code)
    .bind::<Timestamptz, _>(input.now)
    .execute(conn)?;
    diesel::sql_query(
        "INSERT INTO mp_auth.refresh_token (token_hash, family_id, generation, created_at, expires_at)
         VALUES ($1, $2, 0, $3, $3 + interval '720 hours')",
    )
    .bind::<Binary, _>(RedactedBind(input.refresh.as_slice()))
    .bind::<SqlUuid, _>(family)
    .bind::<Timestamptz, _>(input.now)
    .execute(conn)?;
    Ok(family)
}

/// Writes the access receipt without persisting the wire token.
fn write_access(
    conn: &mut PgConnection,
    input: &RedeemSdkCode<'_>,
    code: &CodeRow,
    user: Uuid,
    family: Option<Uuid>,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "INSERT INTO mp_auth.access_token
         (token_hash, tenant_id, kind, user_id, client_id, scopes, refresh_family_id,
          generation, origin_code_id, created_at, expires_at)
         VALUES ($1, $2, 'user', $3, $4, $5, $6, CASE WHEN $6 IS NULL THEN NULL ELSE 0 END,
                 $7, $8, $9)",
    )
    .bind::<Binary, _>(RedactedBind(input.access.as_slice()))
    .bind::<SqlUuid, _>(input.binding.tenant_id)
    .bind::<SqlUuid, _>(user)
    .bind::<Text, _>(input.client)
    .bind::<Array<Text>, _>(&code.scopes)
    .bind::<Nullable<SqlUuid>, _>(family)
    .bind::<SqlUuid, _>(code.id)
    .bind::<Timestamptz, _>(input.now)
    .bind::<Timestamptz, _>(input.now + TimeDelta::seconds(ACCESS_TTL_SECONDS))
    .execute(conn)?;
    Ok(())
}

/// Revokes the original and related access receipts on an authenticated code replay.
fn revoke_code_tokens(
    conn: &mut PgConnection,
    input: &RedeemSdkCode<'_>,
    code: Uuid,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = 'code_reuse'
         WHERE tenant_id = $1 AND origin_code_id = $2 AND state = 'active'",
    )
    .bind::<SqlUuid, _>(input.binding.tenant_id)
    .bind::<SqlUuid, _>(code)
    .execute(conn)?;
    diesel::sql_query(
        "UPDATE mp_auth.access_token SET revoked_at = $3
         WHERE tenant_id = $1 AND origin_code_id = $2 AND revoked_at IS NULL",
    )
    .bind::<SqlUuid, _>(input.binding.tenant_id)
    .bind::<SqlUuid, _>(code)
    .bind::<Timestamptz, _>(input.now)
    .execute(conn)?;
    Ok(())
}
