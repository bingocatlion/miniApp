//! PostgreSQL redemption and rotation for first-party miniapp SDK grants.

use chrono::{DateTime, TimeDelta, Utc};
use diesel::{
    result::QueryResult,
    sql_types::{Array, Binary, Int4, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::clock::Clock;
use subtle::ConstantTimeEq;
use uuid::Uuid;

use super::postgres::{
    current_sdk_application, lock_grant_account, RedactedDigest, SdkApplicationPolicy,
};

mod developer;
pub use developer::{
    apply_developer_grant, DeveloperGrant, DeveloperGrantOutcome, DeveloperProof, IdentityContext,
};

const ACCESS_TTL: TimeDelta = TimeDelta::minutes(15);
const REFRESH_TTL: TimeDelta = TimeDelta::days(30);
const FAMILY_TTL: TimeDelta = TimeDelta::days(90);
const OFFLINE_SCOPE: &str = "offline_access";

/// Verified authority and new token digests, shared across the two SDK grants.
pub struct SdkGrant<'a> {
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub device_key_id: Uuid,
    pub session: &'a [u8; 32],
    pub client: &'a str,
    pub app: &'a str,
    pub new_access: &'a [u8; 32],
    pub new_refresh: &'a [u8; 32],
}

impl SdkGrant<'_> {
    /// Projects the validated device and token digests into shared credential storage.
    fn storage(&self) -> UserTokenStorage<'_> {
        UserTokenStorage {
            tenant_id: self.tenant_id,
            client: self.client,
            device_key_id: self.device_key_id,
            new_access: self.new_access,
            new_refresh: self.new_refresh,
        }
    }

    /// Rechecks live application admission and the requested scopes in the Auth tenant transaction.
    pub fn authorized_app(
        &self,
        conn: &mut PgConnection,
        scopes: &[String],
        now: DateTime<Utc>,
    ) -> QueryResult<Option<Uuid>> {
        current_sdk_application(
            conn,
            SdkApplicationPolicy {
                tenant_id: self.tenant_id,
                session: self.session,
                app_id: self.app,
                scopes,
                user_id: self.user_id,
                device_key_id: self.device_key_id,
                now,
            },
        )
    }
}

/// Storage inputs shared by both client types after grant authorization.
struct UserTokenStorage<'a> {
    tenant_id: Uuid,
    client: &'a str,
    device_key_id: Uuid,
    new_access: &'a [u8; 32],
    new_refresh: &'a [u8; 32],
}

/// Denials are returned as values so invalidations and reuse events can commit.
pub enum SdkTokenOutcome {
    Issued {
        scopes: Vec<String>,
        refresh: bool,
        expires_in: i64,
    },
    InvalidGrant(&'static str),
    CodeReused(Vec<[u8; 32]>),
    InvalidScope,
    Revoked,
    RefreshReuse(Vec<[u8; 32]>),
}

/// A refresh family has reached the end of its generation range.
#[derive(Debug)]
pub struct RefreshGenerationExhausted;

/// Delivery to persist in the same tenant transaction as the grant.
pub enum SdkTokenEvent {
    Issued {
        app: Uuid,
        grant: &'static str,
        scopes_count: usize,
        at: DateTime<Utc>,
    },
    RefreshReused {
        client_id: String,
        openid: Option<String>,
    },
}

/// Auth capabilities needed while a credential is locked in the tenant transaction.
pub trait SdkTokenEffects {
    type Error: From<diesel::result::Error> + From<RefreshGenerationExhausted>;

    /// Rechecks the same verified device session after waiting for a credential lock.
    fn session_is_current(
        &self,
        conn: &mut PgConnection,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<bool, Self::Error>;

    /// Persists the event on the active transaction connection.
    fn write_event(
        &self,
        conn: &mut PgConnection,
        tenant: Uuid,
        event: SdkTokenEvent,
    ) -> Result<(), Self::Error>;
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

/// Redeems an authorized code or records its disposition in the active Auth tenant transaction.
pub fn redeem_sdk_code<E: SdkTokenEffects>(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    digest: &[u8; 32],
    challenge: Option<&str>,
    clock: &dyn Clock,
    effects: &E,
) -> Result<SdkTokenOutcome, E::Error> {
    let user = grant.user_id;
    let tenant = grant.tenant_id;
    lock_grant_account(conn, tenant, user)?;
    let code = diesel::sql_query(
        "SELECT id, state, expires_at, code_challenge, scopes
         FROM mp_auth.authorization_code
         WHERE tenant_id = $1 AND code_hash = $2 AND client_id = $3
           AND user_id = $4 AND device_key_id = $5 AND redirect_uri IS NULL
         FOR UPDATE",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Binary, _>(RedactedDigest(digest.as_slice()))
    .bind::<Text, _>(grant.client)
    .bind::<SqlUuid, _>(user)
    .bind::<SqlUuid, _>(grant.device_key_id)
    .get_result::<CodeRow>(conn)
    .optional()?;
    let Some(code) = code else {
        return Ok(SdkTokenOutcome::InvalidGrant("invalid_code"));
    };
    let now = clock.now();
    match code.state.as_str() {
        "consumed" => {
            if !effects.session_is_current(conn, grant.session, now)? {
                return Ok(SdkTokenOutcome::Revoked);
            }
            let revoked = revoke_code_tokens(conn, tenant, code.id, now)?;
            return Ok(SdkTokenOutcome::CodeReused(revoked));
        }
        "issued" if code.expires_at > now => {}
        _ => {
            set_code_state(conn, tenant, code.id, "expired", now)?;
            return Ok(SdkTokenOutcome::InvalidGrant("code_expired"));
        }
    }

    if !check_pkce(challenge, &code.code_challenge) {
        set_code_state(conn, tenant, code.id, "consumed", now)?;
        return Ok(SdkTokenOutcome::InvalidGrant("pkce_mismatch"));
    }
    let Some(app) = grant.authorized_app(conn, &code.scopes, now)? else {
        return Ok(SdkTokenOutcome::Revoked);
    };

    let offline = code.scopes.iter().any(|scope| scope == OFFLINE_SCOPE);
    let storage = grant.storage();
    let family = if offline {
        let id = create_family(conn, &storage, user, code.id, &code.scopes, now, None)?;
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
    write_access(conn, &storage, access)?;
    set_code_state(conn, tenant, code.id, "consumed", now)?;
    record_issuance(
        conn,
        tenant,
        user,
        app,
        access,
        "authorization_code",
        |conn, tenant, event| effects.write_event(conn, tenant, event),
    )?;
    Ok(SdkTokenOutcome::Issued {
        scopes: code.scopes,
        refresh: offline,
        expires_in: ACCESS_TTL.num_seconds(),
    })
}

/// Rotates a refresh or retires the replayed family in the active Auth tenant transaction.
pub fn refresh_sdk_token<E: SdkTokenEffects>(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    digest: &[u8; 32],
    requested: Option<Vec<String>>,
    clock: &dyn Clock,
    effects: &E,
) -> Result<SdkTokenOutcome, E::Error> {
    let user = grant.user_id;
    let tenant = grant.tenant_id;
    lock_grant_account(conn, tenant, user)?;
    let current = diesel::sql_query(
        "SELECT f.id, f.origin_code_id, f.state, f.generation, f.absolute_expires_at,
                f.sdk_scopes, r.generation AS token_generation, r.expires_at, r.used_at
         FROM mp_auth.refresh_token r
         JOIN mp_auth.refresh_family f ON f.id = r.family_id
         WHERE r.token_hash = $1 AND f.tenant_id = $2 AND f.client_id = $3
           AND f.user_id = $4 AND f.device_key_id = $5
         FOR UPDATE OF f",
    )
    .bind::<Binary, _>(RedactedDigest(digest.as_slice()))
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(grant.client)
    .bind::<SqlUuid, _>(user)
    .bind::<SqlUuid, _>(grant.device_key_id)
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
        if !effects.session_is_current(conn, grant.session, now)? {
            return Ok(SdkTokenOutcome::Revoked);
        }
        let revoked = revoke_refresh_family(
            conn,
            tenant,
            grant.app,
            user,
            current.id,
            now,
            |conn, tenant, event| effects.write_event(conn, tenant, event),
        )?;
        return Ok(SdkTokenOutcome::RefreshReuse(revoked));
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
    let Some(app) = grant.authorized_app(conn, &required, now)? else {
        return Ok(SdkTokenOutcome::Revoked);
    };
    let generation = current
        .generation
        .checked_add(1)
        .ok_or(RefreshGenerationExhausted)?;

    consume_refresh_token(conn, digest, current.id, now)?;
    diesel::sql_query(
        "UPDATE mp_auth.refresh_family SET generation = $3, sdk_scopes = $4
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(current.id)
    .bind::<Int4, _>(generation)
    .bind::<Array<Text>, _>(&scopes)
    .execute(conn)?;
    let storage = grant.storage();
    write_refresh(
        conn,
        &storage,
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
    write_access(conn, &storage, access)?;
    record_issuance(
        conn,
        tenant,
        user,
        app,
        access,
        "refresh_token",
        |conn, tenant, event| effects.write_event(conn, tenant, event),
    )?;
    Ok(SdkTokenOutcome::Issued {
        scopes,
        refresh: true,
        expires_in,
    })
}

/// Retires the presented hash after its family row has been locked and checked.
fn consume_refresh_token(
    conn: &mut PgConnection,
    digest: &[u8; 32],
    family: Uuid,
    now: DateTime<Utc>,
) -> QueryResult<()> {
    diesel::sql_query(
        "UPDATE mp_auth.refresh_token SET used_at = $3 WHERE token_hash = $1 AND family_id = $2",
    )
    .bind::<Binary, _>(RedactedDigest(digest.as_slice()))
    .bind::<SqlUuid, _>(family)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(())
}

/// Compares the calculated S256 challenge without leaking matching bytes.
fn check_pkce(candidate: Option<&str>, expected: &str) -> bool {
    candidate.is_some_and(|candidate| bool::from(candidate.as_bytes().ct_eq(expected.as_bytes())))
}

/// Moves a previously locked code to a terminal state.
fn set_code_state(
    conn: &mut PgConnection,
    tenant: Uuid,
    code: Uuid,
    state: &str,
    now: DateTime<Utc>,
) -> QueryResult<()> {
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
    grant: &UserTokenStorage<'_>,
    user: Uuid,
    code_id: Uuid,
    scopes: &[String],
    now: DateTime<Utc>,
    auth_time: Option<DateTime<Utc>>,
) -> QueryResult<Uuid> {
    let family = Uuid::now_v7();
    let expires_at = now + FAMILY_TTL;
    diesel::sql_query(
        "INSERT INTO mp_auth.refresh_family
         (id, tenant_id, user_id, client_id, device_key_id, origin_code_id, created_at,
          absolute_expires_at, sdk_scopes, developer_scopes, auth_time)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8,
                 CASE WHEN $9 THEN $10::text[] END,
                 CASE WHEN NOT $9 THEN ARRAY(
                     SELECT req.scope FROM unnest($10::text[]) AS req(scope)
                     LEFT JOIN mp_auth.scope_catalog s ON s.scope = req.scope
                     WHERE NOT coalesce(s.reconfirm_each_time, false)
                     ORDER BY req.scope
                 ) END, $11)",
    )
    .bind::<SqlUuid, _>(family)
    .bind::<SqlUuid, _>(grant.tenant_id)
    .bind::<SqlUuid, _>(user)
    .bind::<Text, _>(grant.client)
    .bind::<SqlUuid, _>(grant.device_key_id)
    .bind::<SqlUuid, _>(code_id)
    .bind::<Timestamptz, _>(now)
    .bind::<Timestamptz, _>(expires_at)
    .bind::<diesel::sql_types::Bool, _>(grant.client.ends_with(".sdk"))
    .bind::<Array<Text>, _>(scopes)
    .bind::<Nullable<Timestamptz>, _>(auth_time)
    .execute(conn)?;
    write_refresh(conn, grant, family, 0, now, expires_at)?;
    Ok(family)
}

/// Stores a refresh hash up to the earlier of the sliding expiry and family deadline.
fn write_refresh(
    conn: &mut PgConnection,
    grant: &UserTokenStorage<'_>,
    family: Uuid,
    generation: i32,
    now: DateTime<Utc>,
    absolute_expiry: DateTime<Utc>,
) -> QueryResult<()> {
    diesel::sql_query(
        "INSERT INTO mp_auth.refresh_token (token_hash, family_id, generation, created_at, expires_at)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind::<Binary, _>(RedactedDigest(grant.new_refresh.as_slice()))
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
    grant: &UserTokenStorage<'_>,
    access: AccessReceipt<'_>,
) -> QueryResult<()> {
    diesel::sql_query(
        "INSERT INTO mp_auth.access_token
         (token_hash, tenant_id, kind, user_id, client_id, scopes, refresh_family_id,
          generation, origin_code_id, created_at, expires_at)
         VALUES ($1, $2, 'user', $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind::<Binary, _>(RedactedDigest(grant.new_access.as_slice()))
    .bind::<SqlUuid, _>(grant.tenant_id)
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
fn record_issuance<E: From<diesel::result::Error>>(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: Uuid,
    app: Uuid,
    access: AccessReceipt<'_>,
    grant_type: &'static str,
    write_event: impl FnOnce(&mut PgConnection, Uuid, SdkTokenEvent) -> Result<(), E>,
) -> Result<(), E> {
    diesel::sql_query(
        "UPDATE mp_auth.consent SET last_used_at = $4
         WHERE tenant_id = $1 AND miniapp_id = $2 AND user_id = $3 AND revoked_at IS NULL",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<SqlUuid, _>(user)
    .bind::<Timestamptz, _>(access.now)
    .execute(conn)?;
    write_event(
        conn,
        tenant,
        SdkTokenEvent::Issued {
            app,
            grant: grant_type,
            scopes_count: access.scopes.len(),
            at: access.now,
        },
    )
}

/// Revokes the original and related access receipts on an authenticated code replay.
fn revoke_code_tokens(
    conn: &mut PgConnection,
    tenant: Uuid,
    code: Uuid,
    now: DateTime<Utc>,
) -> QueryResult<Vec<[u8; 32]>> {
    diesel::sql_query(
        "UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = 'code_reuse'
         WHERE tenant_id = $1 AND origin_code_id = $2 AND state = 'active'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(code)
    .execute(conn)?;
    revoke_access_tokens(conn, tenant, AccessRevocationScope::Code(code), now)
}

/// Identifies the original grant or locked family whose access receipts must be retired.
enum AccessRevocationScope {
    Code(Uuid),
    Family(Uuid),
}

#[derive(QueryableByName)]
struct RevokedAccessDigest {
    #[diesel(sql_type = Binary)]
    token_hash: Vec<u8>,
}

/// Only access receipts still within their original lifetime can have a live cache key.
fn revoke_access_tokens(
    conn: &mut PgConnection,
    tenant: Uuid,
    scope: AccessRevocationScope,
    now: DateTime<Utc>,
) -> QueryResult<Vec<[u8; 32]>> {
    let (column, id) = match scope {
        AccessRevocationScope::Code(code) => ("origin_code_id", code),
        AccessRevocationScope::Family(family) => ("refresh_family_id", family),
    };
    diesel::sql_query(format!(
        "WITH revoked AS (
             UPDATE mp_auth.access_token SET revoked_at = $3
             WHERE tenant_id = $1 AND {column} = $2 AND revoked_at IS NULL
             RETURNING token_hash, expires_at
         )
         SELECT token_hash::bytea AS token_hash FROM revoked WHERE expires_at > $3",
    ))
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(id)
    .bind::<Timestamptz, _>(now)
    .load::<RevokedAccessDigest>(conn)?
    .into_iter()
    .map(|row| {
        row.token_hash.try_into().map_err(|_| {
            diesel::result::Error::DeserializationError("invalid access token digest width".into())
        })
    })
    .collect()
}

#[derive(QueryableByName)]
struct WebhookClient {
    #[diesel(sql_type = Text)]
    client_id: String,
    #[diesel(sql_type = Nullable<Text>)]
    openid: Option<String>,
}

/// Retires a locked family and queues revocation for subscribed clients of the same app.
fn revoke_refresh_family<E: From<diesel::result::Error>>(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: &str,
    user: Uuid,
    family: Uuid,
    now: DateTime<Utc>,
    mut write_event: impl FnMut(&mut PgConnection, Uuid, SdkTokenEvent) -> Result<(), E>,
) -> Result<Vec<[u8; 32]>, E> {
    diesel::sql_query(
        "UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = 'reuse'
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(family)
    .execute(conn)?;
    let revoked = revoke_access_tokens(conn, tenant, AccessRevocationScope::Family(family), now)?;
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
    .bind::<Text, _>(app)
    .bind::<SqlUuid, _>(user)
    .load::<WebhookClient>(conn)?;
    for client in clients {
        write_event(
            conn,
            tenant,
            SdkTokenEvent::RefreshReused {
                client_id: client.client_id,
                openid: client.openid,
            },
        )?;
    }
    Ok(revoked)
}
