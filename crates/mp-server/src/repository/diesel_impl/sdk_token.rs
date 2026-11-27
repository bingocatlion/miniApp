//! Transactional OAuth code redemption and refresh for device-bound SDK clients.

use chrono::{DateTime, TimeDelta, Utc};
use diesel::{
    sql_types::{Array, Binary, Int4, Nullable, Text, Timestamptz, Uuid as SqlUuid},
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
    outbox::{
        NewAnalyticsOutbox, NewWebhookOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn,
    },
    repository::RepositoryError,
    worker::Clock,
};

const ACCESS_TTL: TimeDelta = TimeDelta::minutes(15);
const REFRESH_TTL: TimeDelta = TimeDelta::days(30);
const FAMILY_TTL: TimeDelta = TimeDelta::days(90);
const OFFLINE_SCOPE: &str = "offline_access";

/// Verified authority and new token digests, shared across the two SDK grants.
pub(crate) struct SdkGrant<'a> {
    pub binding: DeviceSessionBinding,
    pub session: &'a [u8; 32],
    pub client: &'a str,
    pub app: &'a str,
    pub new_access: &'a [u8; 32],
    pub new_refresh: &'a [u8; 32],
}

/// Denials are returned as values so invalidations and reuse events can commit.
pub(crate) enum SdkTokenOutcome {
    Issued {
        scopes: Vec<String>,
        refresh: bool,
        expires_in: i64,
    },
    InvalidGrant(&'static str),
    InvalidScope,
    Revoked,
    RefreshReuse,
}

/// Establishes the SDK client's quota authority before processing its submitted grant.
pub(crate) fn is_sdk_client_authorized(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    now: DateTime<Utc>,
) -> Result<bool, RepositoryError> {
    let Some(user) = grant.binding.user_id else {
        return Ok(false);
    };
    TenantTx::run(conn, grant.binding.tenant_id, |conn| {
        Ok(current_app(conn, grant, user, &[], now)?.is_some())
    })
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

#[derive(QueryableByName)]
struct RefreshRow {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    origin_code_id: Option<Uuid>,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Int4)]
    generation: i32,
    #[diesel(sql_type = Int4)]
    token_generation: i32,
    #[diesel(sql_type = Timestamptz)]
    absolute_expires_at: DateTime<Utc>,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    used_at: Option<DateTime<Utc>>,
    #[diesel(sql_type = Nullable<Array<Text>>)]
    sdk_scopes: Option<Vec<String>>,
}

/// Locks the authorized code and commits disposition with any issued or revoked tokens.
pub(crate) fn redeem_sdk_code(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    digest: &[u8; 32],
    challenge: Option<&str>,
    clock: &dyn Clock,
) -> Result<SdkTokenOutcome, RepositoryError> {
    let Some(user) = grant.binding.user_id else {
        return Ok(SdkTokenOutcome::Revoked);
    };
    let tenant = grant.binding.tenant_id;
    TenantTx::run(conn, tenant, |conn| {
        let code = diesel::sql_query(
            "SELECT id, state, expires_at, code_challenge, scopes
             FROM mp_auth.authorization_code
             WHERE tenant_id = $1 AND code_hash = $2 AND client_id = $3
               AND user_id = $4 AND device_key_id = $5 AND redirect_uri IS NULL
             FOR UPDATE",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<Binary, _>(RedactedBind(digest.as_slice()))
        .bind::<Text, _>(grant.client)
        .bind::<SqlUuid, _>(user)
        .bind::<SqlUuid, _>(grant.binding.device_key_id)
        .get_result::<CodeRow>(conn)
        .optional()?;
        let Some(code) = code else {
            return Ok(SdkTokenOutcome::InvalidGrant("invalid_code"));
        };
        let now = clock.now();
        match code.state.as_str() {
            "consumed" => {
                if !is_session_current(conn, grant, now)? {
                    return Ok(SdkTokenOutcome::Revoked);
                }
                revoke_code_tokens(conn, tenant, code.id, now)?;
                return Ok(SdkTokenOutcome::InvalidGrant("code_reused"));
            }
            "issued" if code.expires_at > now => {}
            _ => {
                set_code_state(conn, tenant, code.id, "expired", now)?;
                return Ok(SdkTokenOutcome::InvalidGrant("code_expired"));
            }
        }

        if !challenge.is_some_and(|candidate| {
            bool::from(candidate.as_bytes().ct_eq(code.code_challenge.as_bytes()))
        }) {
            set_code_state(conn, tenant, code.id, "consumed", now)?;
            return Ok(SdkTokenOutcome::InvalidGrant("pkce_mismatch"));
        }
        let Some(app) = current_app(conn, grant, user, &code.scopes, now)? else {
            return Ok(SdkTokenOutcome::Revoked);
        };

        let offline = code.scopes.iter().any(|scope| scope == OFFLINE_SCOPE);
        let family = if offline {
            let id = create_family(conn, grant, user, &code, now)?;
            Some((id, 0))
        } else {
            None
        };
        let access = AccessReceipt {
            user,
            origin_code: Some(code.id),
            family,
            scopes: &code.scopes,
            now,
            expires_at: now + ACCESS_TTL,
        };
        write_access(conn, grant, access)?;
        set_code_state(conn, tenant, code.id, "consumed", now)?;
        record_issuance(conn, tenant, user, app, access, "authorization_code")?;
        Ok(SdkTokenOutcome::Issued {
            scopes: code.scopes,
            refresh: offline,
            expires_in: ACCESS_TTL.num_seconds(),
        })
    })
}

/// Rotates a valid refresh once. An authenticated replay retires the entire family.
pub(crate) fn refresh_sdk_token(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    digest: &[u8; 32],
    requested: Option<Vec<String>>,
    clock: &dyn Clock,
) -> Result<SdkTokenOutcome, RepositoryError> {
    let Some(user) = grant.binding.user_id else {
        return Ok(SdkTokenOutcome::Revoked);
    };
    let tenant = grant.binding.tenant_id;
    TenantTx::run(conn, tenant, |conn| {
        let current = diesel::sql_query(
            "SELECT f.id, f.origin_code_id, f.state, f.generation, f.absolute_expires_at,
                    f.sdk_scopes, r.generation AS token_generation, r.expires_at, r.used_at
             FROM mp_auth.refresh_token r
             JOIN mp_auth.refresh_family f ON f.id = r.family_id
             WHERE r.token_hash = $1 AND f.tenant_id = $2 AND f.client_id = $3
               AND f.user_id = $4 AND f.device_key_id = $5
             FOR UPDATE OF f",
        )
        .bind::<Binary, _>(RedactedBind(digest.as_slice()))
        .bind::<SqlUuid, _>(tenant)
        .bind::<Text, _>(grant.client)
        .bind::<SqlUuid, _>(user)
        .bind::<SqlUuid, _>(grant.binding.device_key_id)
        .get_result::<RefreshRow>(conn)
        .optional()?;
        let Some(current) = current else {
            return Ok(SdkTokenOutcome::InvalidGrant("invalid_refresh_token"));
        };
        if current.state != "active" {
            return Ok(SdkTokenOutcome::Revoked);
        }
        let now = clock.now();
        if current.used_at.is_some() || current.token_generation < current.generation {
            if !is_session_current(conn, grant, now)? {
                return Ok(SdkTokenOutcome::Revoked);
            }
            revoke_refresh_family(conn, grant, user, current.id, now)?;
            return Ok(SdkTokenOutcome::RefreshReuse);
        }
        let expiry = (now + ACCESS_TTL).min(current.absolute_expires_at);
        let expires_in = (expiry - now).num_seconds();
        if current.expires_at <= now || expires_in <= 0 {
            return Ok(SdkTokenOutcome::InvalidGrant("refresh_expired"));
        }
        let Some(family_scopes) = current.sdk_scopes else {
            return Ok(SdkTokenOutcome::Revoked);
        };
        let scopes = requested.unwrap_or_else(|| family_scopes.clone());
        if scopes.iter().any(|scope| !family_scopes.contains(scope)) {
            return Ok(SdkTokenOutcome::InvalidScope);
        }
        // The original permission to issue a refresh still applies after access scope narrowing.
        let mut required = family_scopes;
        if !required.iter().any(|scope| scope == OFFLINE_SCOPE) {
            required.push(OFFLINE_SCOPE.into());
        }
        let Some(app) = current_app(conn, grant, user, &required, now)? else {
            return Ok(SdkTokenOutcome::Revoked);
        };
        let generation = current
            .generation
            .checked_add(1)
            .ok_or_else(|| RepositoryError::Internal("SDK refresh generation exhausted".into()))?;

        diesel::sql_query(
            "UPDATE mp_auth.refresh_token SET used_at = $3 WHERE token_hash = $1 AND family_id = $2",
        )
        .bind::<Binary, _>(RedactedBind(digest.as_slice()))
        .bind::<SqlUuid, _>(current.id)
        .bind::<Timestamptz, _>(now)
        .execute(conn)?;
        diesel::sql_query(
            "UPDATE mp_auth.refresh_family SET generation = $3, sdk_scopes = $4
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(current.id)
        .bind::<Int4, _>(generation)
        .bind::<Array<Text>, _>(&scopes)
        .execute(conn)?;
        write_refresh(
            conn,
            grant,
            current.id,
            generation,
            now,
            current.absolute_expires_at,
        )?;
        let access = AccessReceipt {
            user,
            origin_code: current.origin_code_id,
            family: Some((current.id, generation)),
            scopes: &scopes,
            now,
            expires_at: expiry,
        };
        write_access(conn, grant, access)?;
        record_issuance(conn, tenant, user, app, access, "refresh_token")?;
        Ok(SdkTokenOutcome::Issued {
            scopes,
            refresh: true,
            expires_in,
        })
    })
}

/// Verifies that a session waiting for a credential lock has retained its authority.
fn is_session_current(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    now: DateTime<Utc>,
) -> Result<bool, RepositoryError> {
    Ok(DeviceSessionRepository::lookup_digest(conn, grant.session, now)? == Some(grant.binding))
}

/// Evaluates the current device, application binding and approved consent for the grant.
fn current_app(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    user: Uuid,
    scopes: &[String],
    now: DateTime<Utc>,
) -> Result<Option<Uuid>, RepositoryError> {
    Ok(diesel::sql_query(format!(
        "{SDK_POLICY_CTE}
         SELECT miniapp_id FROM policy
         WHERE user_id = $6 AND device_key_id = $7
           AND NOT EXISTS (SELECT 1 FROM decisions WHERE invalid OR needs_consent)"
    ))
    .bind::<SqlUuid, _>(grant.binding.tenant_id)
    .bind::<Binary, _>(RedactedBind(grant.session.as_slice()))
    .bind::<Text, _>(grant.app)
    .bind::<Timestamptz, _>(now)
    .bind::<Array<Text>, _>(scopes)
    .bind::<SqlUuid, _>(user)
    .bind::<SqlUuid, _>(grant.binding.device_key_id)
    .get_result::<MiniAppRow>(conn)
    .optional()?
    .map(|row| row.miniapp_id))
}

/// Moves a previously locked code to a terminal state.
fn set_code_state(
    conn: &mut PgConnection,
    tenant: Uuid,
    code: Uuid,
    state: &str,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "UPDATE mp_auth.authorization_code SET state = $3,
           consumed_at = CASE WHEN $3 = 'consumed' THEN $4 ELSE consumed_at END
         WHERE tenant_id = $1 AND id = $2 AND state = 'issued'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(code)
    .bind::<Text, _>(state)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(())
}

/// Links the initial refresh receipt to its device, scope and origin code.
fn create_family(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    user: Uuid,
    code: &CodeRow,
    now: DateTime<Utc>,
) -> Result<Uuid, RepositoryError> {
    let family = Uuid::now_v7();
    let expires_at = now + FAMILY_TTL;
    diesel::sql_query(
        "INSERT INTO mp_auth.refresh_family
         (id, tenant_id, user_id, client_id, device_key_id, origin_code_id, created_at,
          absolute_expires_at, sdk_scopes)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind::<SqlUuid, _>(family)
    .bind::<SqlUuid, _>(grant.binding.tenant_id)
    .bind::<SqlUuid, _>(user)
    .bind::<Text, _>(grant.client)
    .bind::<SqlUuid, _>(grant.binding.device_key_id)
    .bind::<SqlUuid, _>(code.id)
    .bind::<Timestamptz, _>(now)
    .bind::<Timestamptz, _>(expires_at)
    .bind::<Array<Text>, _>(&code.scopes)
    .execute(conn)?;
    write_refresh(conn, grant, family, 0, now, expires_at)?;
    Ok(family)
}

/// Stores a refresh hash up to the earlier of the sliding expiry and family deadline.
fn write_refresh(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    family: Uuid,
    generation: i32,
    now: DateTime<Utc>,
    absolute_expiry: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "INSERT INTO mp_auth.refresh_token (token_hash, family_id, generation, created_at, expires_at)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind::<Binary, _>(RedactedBind(grant.new_refresh.as_slice()))
    .bind::<SqlUuid, _>(family)
    .bind::<Int4, _>(generation)
    .bind::<Timestamptz, _>(now)
    .bind::<Timestamptz, _>((now + REFRESH_TTL).min(absolute_expiry))
    .execute(conn)?;
    Ok(())
}

/// Common data for access-token storage and the corresponding issuance event.
#[derive(Clone, Copy)]
struct AccessReceipt<'a> {
    user: Uuid,
    origin_code: Option<Uuid>,
    family: Option<(Uuid, i32)>,
    scopes: &'a [String],
    now: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

/// Stores the access hash with the exact family generation and original code.
fn write_access(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    access: AccessReceipt<'_>,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "INSERT INTO mp_auth.access_token
         (token_hash, tenant_id, kind, user_id, client_id, scopes, refresh_family_id,
          generation, origin_code_id, created_at, expires_at)
         VALUES ($1, $2, 'user', $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind::<Binary, _>(RedactedBind(grant.new_access.as_slice()))
    .bind::<SqlUuid, _>(grant.binding.tenant_id)
    .bind::<SqlUuid, _>(access.user)
    .bind::<Text, _>(grant.client)
    .bind::<Array<Text>, _>(access.scopes)
    .bind::<Nullable<SqlUuid>, _>(access.family.map(|(id, _)| id))
    .bind::<Nullable<Int4>, _>(access.family.map(|(_, generation)| generation))
    .bind::<Nullable<SqlUuid>, _>(access.origin_code)
    .bind::<Timestamptz, _>(access.now)
    .bind::<Timestamptz, _>(access.expires_at)
    .execute(conn)?;
    Ok(())
}

/// Updates consent use and queues a count-only event in the token transaction.
fn record_issuance(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: Uuid,
    app: Uuid,
    access: AccessReceipt<'_>,
    grant_type: &'static str,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "UPDATE mp_auth.consent SET last_used_at = $4
         WHERE tenant_id = $1 AND miniapp_id = $2 AND user_id = $3 AND revoked_at IS NULL",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<SqlUuid, _>(user)
    .bind::<Timestamptz, _>(access.now)
    .execute(conn)?;
    PostgresOutboxWriter.write_analytics(
        &mut TenantTxConn::new(conn, tenant),
        NewAnalyticsOutbox {
            event: "TokenIssued".into(),
            ts: access.now,
            payload: json!({"app_id": app, "grant": grant_type, "scopes_count": access.scopes.len()}),
            dedup_key: None,
        },
    )
}

/// Revokes the original and related access receipts on an authenticated code replay.
fn revoke_code_tokens(
    conn: &mut PgConnection,
    tenant: Uuid,
    code: Uuid,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = 'code_reuse'
         WHERE tenant_id = $1 AND origin_code_id = $2 AND state = 'active'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(code)
    .execute(conn)?;
    diesel::sql_query(
        "UPDATE mp_auth.access_token SET revoked_at = $3
         WHERE tenant_id = $1 AND origin_code_id = $2 AND revoked_at IS NULL",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(code)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(())
}

#[derive(QueryableByName)]
struct WebhookClient {
    #[diesel(sql_type = Text)]
    client_id: String,
    #[diesel(sql_type = Nullable<Text>)]
    openid: Option<String>,
}

/// Retires a locked family and queues revocation for subscribed clients of the same app.
fn revoke_refresh_family(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    user: Uuid,
    family: Uuid,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    let tenant = grant.binding.tenant_id;
    diesel::sql_query(
        "UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = 'reuse'
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(family)
    .execute(conn)?;
    diesel::sql_query(
        "UPDATE mp_auth.access_token SET revoked_at = $3
         WHERE tenant_id = $1 AND refresh_family_id = $2 AND revoked_at IS NULL",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(family)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    let clients = diesel::sql_query(
        "SELECT c.client_id, mapping.openid
         FROM mp_miniapp.miniapp m
         JOIN mp_auth.oauth_client c ON c.tenant_id = m.tenant_id AND c.miniapp_id = m.id
         LEFT JOIN mp_auth.openid_mapping mapping ON mapping.miniapp_id = m.id AND mapping.user_id = $3
         WHERE m.tenant_id = $1 AND m.app_id = $2
           AND 'authorization.revoked' = ANY(c.webhook_events)
           AND c.webhook_url IS NOT NULL AND c.webhook_disabled_at IS NULL",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(grant.app)
    .bind::<SqlUuid, _>(user)
    .load::<WebhookClient>(conn)?;
    let mut tx = TenantTxConn::new(conn, tenant);
    for client in clients {
        let mut payload = json!({"reason": "refresh_reuse"});
        if let Some(openid) = client.openid {
            payload["openid"] = openid.into();
        }
        PostgresOutboxWriter.write_webhook(
            &mut tx,
            NewWebhookOutbox {
                client_id: client.client_id,
                event: "authorization.revoked".into(),
                event_id: Uuid::now_v7(),
                payload,
            },
        )?;
    }
    Ok(())
}
