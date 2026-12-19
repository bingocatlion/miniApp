//! Transactional authorization-code redemption and refresh for confidential clients.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Array, Binary, Bool, Int4, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::clock::Clock;
use uuid::Uuid;

use super::{
    check_pkce, consume_refresh_token, create_family, record_issuance, revoke_code_tokens,
    revoke_refresh_family, set_code_state, write_access, write_refresh, AccessReceipt,
    RedactedDigest, RefreshGenerationExhausted, SdkTokenEvent, UserTokenStorage, ACCESS_TTL,
    OFFLINE_SCOPE,
};

/// Authenticated client authority and the new token hashes.
pub struct DeveloperGrant<'a> {
    pub tenant: Uuid,
    pub miniapp: Uuid,
    pub client: &'a str,
    pub new_access: &'a [u8; 32],
    pub new_refresh: &'a [u8; 32],
    pub signed_identity: Option<&'a IdentityContext>,
}

impl DeveloperGrant<'_> {
    /// Projects the original device and new digests into the common token writer.
    fn storage(&self, device_key_id: Uuid) -> UserTokenStorage<'_> {
        UserTokenStorage {
            tenant_id: self.tenant,
            client: self.client,
            device_key_id,
            new_access: self.new_access,
            new_refresh: self.new_refresh,
        }
    }
}

/// Checked token hashes and grant-specific form fields.
#[derive(Clone)]
pub enum DeveloperProof {
    Code {
        digest: [u8; 32],
        challenge: Option<String>,
        redirect: Option<String>,
    },
    Refresh {
        digest: [u8; 32],
        scopes: Option<Vec<String>>,
    },
}

/// The locked authorization facts that must still match after RS256 signing.
#[derive(Clone, Eq, PartialEq)]
pub struct IdentityContext {
    pub tenant: Uuid,
    pub miniapp: Uuid,
    pub user: Uuid,
    pub credential: Uuid,
    pub generation: Option<i32>,
    pub auth_time: DateTime<Utc>,
    pub nonce: Option<String>,
    pub scopes: Vec<String>,
    pub access_hash: [u8; 32],
}

/// A denial is separate from transaction failures so invalidation can commit.
#[derive(Clone)]
pub enum DeveloperGrantOutcome {
    Issued {
        scopes: Vec<String>,
        offline: bool,
        expires_in: i64,
    },
    InvalidGrant(&'static str),
    CodeReused(Vec<[u8; 32]>),
    RedirectMismatch,
    InvalidScope,
    Revoked,
    RefreshReuse(Vec<[u8; 32]>),
    IdentityTokenRequired(IdentityContext),
    IdentityUnavailable,
}

/// Applies a checked grant without changing the authenticated client or tenant context.
pub fn apply_developer_grant<E: From<diesel::result::Error> + From<RefreshGenerationExhausted>>(
    conn: &mut PgConnection,
    grant: DeveloperGrant<'_>,
    proof: DeveloperProof,
    clock: &dyn Clock,
    write_event: impl FnMut(&mut PgConnection, Uuid, SdkTokenEvent) -> Result<(), E>,
) -> Result<DeveloperGrantOutcome, E> {
    let (query, digest, invalid) = match &proof {
        DeveloperProof::Code { digest, .. } => (
            "SELECT true AS eligible FROM mp_auth.authorization_code c
             JOIN mp_auth.mp_user u ON u.tenant_id = c.tenant_id AND u.id = c.user_id
             WHERE c.tenant_id = $1 AND c.client_id = $2 AND c.code_hash = $3 FOR SHARE OF u",
            digest,
            "invalid_code",
        ),
        DeveloperProof::Refresh { digest, .. } => (
            "SELECT true AS eligible FROM mp_auth.refresh_token r
             JOIN mp_auth.refresh_family f ON f.id = r.family_id
             JOIN mp_auth.mp_user u ON u.tenant_id = f.tenant_id AND u.id = f.user_id
             WHERE f.tenant_id = $1 AND f.client_id = $2 AND r.token_hash = $3
               AND f.sdk_scopes IS NULL AND f.device_key_id IS NOT NULL FOR SHARE OF u",
            digest,
            "invalid_refresh_token",
        ),
    };
    let account_locked = diesel::sql_query(query)
        .bind::<SqlUuid, _>(grant.tenant)
        .bind::<Text, _>(grant.client)
        .bind::<Binary, _>(RedactedDigest(digest.as_slice()))
        .get_result::<Eligible>(conn)
        .optional()?
        .is_some_and(|row| row.eligible);
    if !account_locked {
        return Ok(DeveloperGrantOutcome::InvalidGrant(invalid));
    }
    match proof {
        DeveloperProof::Code {
            digest,
            challenge,
            redirect,
        } => redeem_developer_code(
            conn,
            &grant,
            &digest,
            challenge.as_deref(),
            redirect.as_deref(),
            clock,
            write_event,
        ),
        DeveloperProof::Refresh { digest, scopes } => {
            rotate_developer_refresh(conn, &grant, &digest, scopes.as_deref(), clock, write_event)
        }
    }
}

#[derive(QueryableByName)]
struct CodeRow {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    user_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    device_key_id: Uuid,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Text)]
    code_challenge: String,
    #[diesel(sql_type = Nullable<Text>)]
    redirect_uri: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    nonce: Option<String>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    auth_time: Option<DateTime<Utc>>,
    #[diesel(sql_type = Array<Text>)]
    scopes: Vec<String>,
}

/// Redeems a bound authorization code in its authenticated client's tenant transaction.
fn redeem_developer_code<E: From<diesel::result::Error>>(
    conn: &mut PgConnection,
    grant: &DeveloperGrant<'_>,
    digest: &[u8; 32],
    challenge: Option<&str>,
    redirect: Option<&str>,
    clock: &dyn Clock,
    write_event: impl FnOnce(&mut PgConnection, Uuid, SdkTokenEvent) -> Result<(), E>,
) -> Result<DeveloperGrantOutcome, E> {
    use DeveloperGrantOutcome as Outcome;
    let code = diesel::sql_query(
        "SELECT id, user_id, device_key_id, state, expires_at, code_challenge, redirect_uri, scopes, nonce, auth_time
         FROM mp_auth.authorization_code
         WHERE tenant_id = $1 AND code_hash = $2 AND client_id = $3 FOR UPDATE",
    )
    .bind::<SqlUuid, _>(grant.tenant)
    .bind::<Binary, _>(RedactedDigest(digest.as_slice()))
    .bind::<Text, _>(grant.client)
    .get_result::<CodeRow>(conn)
    .optional()?;
    let Some(code) = code else {
        return Ok(Outcome::InvalidGrant("invalid_code"));
    };
    let now = clock.now();
    match code.state.as_str() {
        "consumed" => {
            let revoked = revoke_code_tokens(conn, grant.tenant, code.id, now)?;
            return Ok(Outcome::CodeReused(revoked));
        }
        "issued" if code.expires_at > now => {}
        _ => {
            set_code_state(conn, grant.tenant, code.id, "expired", now)?;
            return Ok(Outcome::InvalidGrant("code_expired"));
        }
    }
    if !check_pkce(challenge, &code.code_challenge) {
        set_code_state(conn, grant.tenant, code.id, "consumed", now)?;
        return Ok(Outcome::InvalidGrant("pkce_mismatch"));
    }
    if code.redirect_uri.as_deref() != redirect {
        return Ok(Outcome::RedirectMismatch);
    }
    if !application_is_current(
        conn,
        grant,
        code.user_id,
        code.device_key_id,
        &code.scopes,
        true,
    )? {
        return Ok(Outcome::Revoked);
    }
    if let Err(outcome) = check_identity(
        grant,
        code.user_id,
        code.id,
        None,
        code.auth_time,
        code.nonce,
        &code.scopes,
    ) {
        return Ok(outcome);
    }
    let storage = grant.storage(code.device_key_id);
    let offline = code.scopes.iter().any(|scope| scope == OFFLINE_SCOPE);
    let family = if offline {
        let id = create_family(
            conn,
            &storage,
            code.user_id,
            code.id,
            &code.scopes,
            now,
            code.auth_time,
        )?;
        Some((id, 0))
    } else {
        None
    };
    let access = AccessReceipt {
        user: code.user_id,
        origin_code: Some(code.id),
        family,
        scopes: &code.scopes,
        now,
        expires_at: now + ACCESS_TTL,
    };
    write_access(conn, &storage, access)?;
    set_code_state(conn, grant.tenant, code.id, "consumed", now)?;
    record_issuance(
        conn,
        grant.tenant,
        code.user_id,
        grant.miniapp,
        access,
        "authorization_code",
        write_event,
    )?;
    Ok(Outcome::Issued {
        scopes: code.scopes,
        offline,
        expires_in: ACCESS_TTL.num_seconds(),
    })
}

#[derive(QueryableByName)]
struct RefreshRow {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    origin_code_id: Option<Uuid>,
    #[diesel(sql_type = SqlUuid)]
    user_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    device_key_id: Uuid,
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
    developer_scopes: Option<Vec<String>>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    auth_time: Option<DateTime<Utc>>,
}

/// Rotates a verified refresh, or retires the locked family and sends its reuse event.
fn rotate_developer_refresh<E: From<diesel::result::Error> + From<RefreshGenerationExhausted>>(
    conn: &mut PgConnection,
    grant: &DeveloperGrant<'_>,
    digest: &[u8; 32],
    requested: Option<&[String]>,
    clock: &dyn Clock,
    write_event: impl FnMut(&mut PgConnection, Uuid, SdkTokenEvent) -> Result<(), E>,
) -> Result<DeveloperGrantOutcome, E> {
    use DeveloperGrantOutcome as Outcome;
    let current = diesel::sql_query(
        "SELECT f.id, f.origin_code_id, f.user_id, f.device_key_id, f.state, f.generation,
                f.absolute_expires_at, r.generation AS token_generation, r.expires_at, r.used_at, f.auth_time,
                coalesce(f.developer_scopes, CASE WHEN f.generation = 0 AND c.id IS NOT NULL THEN ARRAY(
                    SELECT q.scope FROM unnest(c.scopes) AS q(scope)
                    LEFT JOIN mp_auth.scope_catalog s ON s.scope = q.scope
                    WHERE NOT coalesce(s.reconfirm_each_time, false)
                    ORDER BY q.scope
                ) END) AS developer_scopes
         FROM mp_auth.refresh_token r
         JOIN mp_auth.refresh_family f ON f.id = r.family_id
         LEFT JOIN mp_auth.authorization_code c ON c.id = f.origin_code_id AND c.tenant_id = f.tenant_id
           AND c.client_id = f.client_id AND c.user_id = f.user_id AND c.device_key_id = f.device_key_id
           AND c.state = 'consumed' AND 'offline_access' = ANY(c.scopes)
           AND f.developer_scopes IS NULL AND f.generation = 0
         WHERE r.token_hash = $1 AND f.tenant_id = $2 AND f.client_id = $3
           AND f.user_id IS NOT NULL AND f.device_key_id IS NOT NULL AND f.sdk_scopes IS NULL
         FOR UPDATE OF f",
    )
    .bind::<Binary, _>(RedactedDigest(digest.as_slice()))
    .bind::<SqlUuid, _>(grant.tenant)
    .bind::<Text, _>(grant.client)
    .get_result::<RefreshRow>(conn)
    .optional()?;
    let Some(current) = current else {
        return Ok(Outcome::InvalidGrant("invalid_refresh_token"));
    };
    if current.state != "active" {
        return Ok(Outcome::Revoked);
    }
    let now = clock.now();
    if current.used_at.is_some() || current.token_generation < current.generation {
        let app_id = grant
            .client
            .strip_suffix(".sandbox")
            .unwrap_or(grant.client);
        let revoked = revoke_refresh_family(
            conn,
            grant.tenant,
            app_id,
            current.user_id,
            current.id,
            now,
            write_event,
        )?;
        return Ok(Outcome::RefreshReuse(revoked));
    }
    if current.token_generation != current.generation {
        return Ok(Outcome::InvalidGrant("invalid_refresh_token"));
    }
    let expiry = (now + ACCESS_TTL).min(current.absolute_expires_at);
    let expires_in = (expiry - now).num_seconds();
    if current.expires_at <= now || expires_in <= 0 {
        return Ok(Outcome::InvalidGrant("refresh_expired"));
    }
    let Some(mut required) = current.developer_scopes else {
        return Ok(Outcome::Revoked);
    };
    let scopes = requested.unwrap_or(&required);
    if !scopes.iter().all(|scope| required.contains(scope)) {
        return Ok(Outcome::InvalidScope);
    }
    let scopes = scopes.to_vec();
    if !required.iter().any(|scope| scope == OFFLINE_SCOPE) {
        required.push(OFFLINE_SCOPE.into());
    }
    if !application_is_current(
        conn,
        grant,
        current.user_id,
        current.device_key_id,
        &required,
        false,
    )? {
        return Ok(Outcome::Revoked);
    }
    if let Err(outcome) = check_identity(
        grant,
        current.user_id,
        current.id,
        Some(current.generation),
        current.auth_time,
        None,
        &scopes,
    ) {
        return Ok(outcome);
    }
    let generation = current
        .generation
        .checked_add(1)
        .ok_or(RefreshGenerationExhausted)?;
    consume_refresh_token(conn, digest, current.id, now)?;
    diesel::sql_query(
        "UPDATE mp_auth.refresh_family SET generation = $3, developer_scopes = $4
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind::<SqlUuid, _>(grant.tenant)
    .bind::<SqlUuid, _>(current.id)
    .bind::<Int4, _>(generation)
    .bind::<Array<Text>, _>(&scopes)
    .execute(conn)?;
    let storage = grant.storage(current.device_key_id);
    write_refresh(
        conn,
        &storage,
        current.id,
        generation,
        now,
        current.absolute_expires_at,
    )?;
    let access = AccessReceipt {
        user: current.user_id,
        origin_code: current.origin_code_id,
        family: Some((current.id, generation)),
        scopes: &scopes,
        now,
        expires_at: expiry,
    };
    write_access(conn, &storage, access)?;
    record_issuance(
        conn,
        grant.tenant,
        current.user_id,
        grant.miniapp,
        access,
        "refresh_token",
        write_event,
    )?;
    Ok(Outcome::Issued {
        scopes,
        offline: true,
        expires_in,
    })
}

/// Requires a signer receipt for the exact current login and credential before any token write.
fn check_identity(
    grant: &DeveloperGrant<'_>,
    user: Uuid,
    credential: Uuid,
    generation: Option<i32>,
    auth_time: Option<DateTime<Utc>>,
    nonce: Option<String>,
    scopes: &[String],
) -> Result<(), DeveloperGrantOutcome> {
    if !scopes.iter().any(|scope| scope == "openid") {
        return Ok(());
    }
    let context = IdentityContext {
        tenant: grant.tenant,
        miniapp: grant.miniapp,
        user,
        credential,
        generation,
        auth_time: auth_time.ok_or(DeveloperGrantOutcome::IdentityUnavailable)?,
        nonce,
        scopes: scopes.to_vec(),
        access_hash: *grant.new_access,
    };
    if grant.signed_identity == Some(&context) {
        Ok(())
    } else {
        Err(DeveloperGrantOutcome::IdentityTokenRequired(context))
    }
}

#[derive(QueryableByName)]
struct Eligible {
    #[diesel(sql_type = Bool)]
    eligible: bool,
}

/// Rechecks app, user, device and tenant policy after locking the credential.
fn application_is_current(
    conn: &mut PgConnection,
    grant: &DeveloperGrant<'_>,
    user_id: Uuid,
    device_key_id: Uuid,
    scopes: &[String],
    allow_reconfirm: bool,
) -> diesel::QueryResult<bool> {
    diesel::sql_query(
        "SELECT EXISTS (
            SELECT 1 FROM mp_miniapp.miniapp m
            JOIN public.tenants t ON t.id = m.tenant_id AND t.state = 'active'
            JOIN mp_auth.mp_user u ON u.tenant_id = m.tenant_id AND u.id = $3 AND u.state = 'active'
            JOIN mp_auth.device_key d ON d.tenant_id = m.tenant_id AND d.id = $4
                AND d.user_id = u.id AND d.state = 'active'
            JOIN mp_identity.host_app h ON h.tenant_id = m.tenant_id AND h.id = d.host_app_id AND h.state = 'active'
            JOIN mp_release.miniapp_host_binding b ON b.tenant_id = m.tenant_id
                AND b.miniapp_id = m.id AND b.host_app_id = h.id AND b.state = 'approved'
            LEFT JOIN mp_auth.consent c ON c.tenant_id = m.tenant_id AND c.miniapp_id = m.id AND c.user_id = u.id
            LEFT JOIN mp_saas.tenant_settings settings ON settings.tenant_id = t.id
            LEFT JOIN LATERAL (
                SELECT p.auth_tier FROM mp_saas.tenant_plan p
                WHERE p.id = t.plan_id OR (t.plan_id IS NULL AND p.is_default)
                ORDER BY p.id LIMIT 1
            ) plan ON true
            WHERE m.tenant_id = $1 AND m.id = $2 AND m.state = 'active' AND c.revoked_at IS NULL
                AND m.listing NOT IN ('tenant_offline', 'platform_offline', 'delisted')
                AND NOT EXISTS (
                    SELECT FROM unnest($5::text[]) req(scope)
                    LEFT JOIN mp_auth.scope_catalog sc ON sc.scope = req.scope
                    WHERE sc.scope IS NULL OR sc.deprecated
                        OR (req.scope <> 'openid' AND NOT req.scope = ANY(m.approved_scopes))
                        OR coalesce((settings.auth_policy -> 'disabled_scopes') ? req.scope, false)
                        OR (CASE sc.min_auth_tier WHEN 'basic' THEN 1 WHEN 'standard' THEN 2
                             WHEN 'enterprise' THEN 3 ELSE 4 END) >
                           (CASE plan.auth_tier WHEN 'enterprise' THEN 3 WHEN 'standard' THEN 2 ELSE 1 END)
                        OR (sc.consent_required AND NOT sc.reconfirm_each_time
                            AND NOT coalesce(req.scope = ANY(c.scopes), false))
                        OR (sc.reconfirm_each_time AND NOT $6)
                )
        ) AS eligible",
    )
    .bind::<SqlUuid, _>(grant.tenant)
    .bind::<SqlUuid, _>(grant.miniapp)
    .bind::<SqlUuid, _>(user_id)
    .bind::<SqlUuid, _>(device_key_id)
    .bind::<Array<Text>, _>(scopes)
    .bind::<Bool, _>(allow_reconfirm)
    .get_result::<Eligible>(conn)
    .map(|row| row.eligible)
}
