//! Transactional authorization-code redemption for a registered confidential client.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Array, Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::clock::Clock;
use uuid::Uuid;

use super::{
    check_pkce, create_family, record_issuance, revoke_code_tokens, set_code_state, write_access,
    AccessReceipt, RedactedDigest, SdkTokenEvent, UserTokenStorage, ACCESS_TTL, OFFLINE_SCOPE,
};

/// Authenticated client authority and the verified or hashed form fields.
pub struct DeveloperCodeGrant<'a> {
    pub tenant: Uuid,
    pub miniapp: Uuid,
    pub client: &'a str,
    pub digest: &'a [u8; 32],
    pub challenge: Option<&'a str>,
    pub redirect: Option<&'a str>,
    pub new_access: &'a [u8; 32],
    pub new_refresh: &'a [u8; 32],
}

/// The code disposition is separate from transaction failures so invalidation can commit.
pub enum DeveloperCodeOutcome {
    Issued {
        scopes: Vec<String>,
        offline: bool,
        expires_in: i64,
    },
    InvalidGrant(&'static str),
    RedirectMismatch,
    Revoked,
    IdentityTokenRequired,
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
    #[diesel(sql_type = Array<Text>)]
    scopes: Vec<String>,
}

/// Redeems a bound authorization code in its authenticated client's tenant transaction.
pub fn redeem_developer_code<E: From<diesel::result::Error>>(
    conn: &mut PgConnection,
    grant: DeveloperCodeGrant<'_>,
    clock: &dyn Clock,
    write_event: impl FnOnce(&mut PgConnection, Uuid, SdkTokenEvent) -> Result<(), E>,
) -> Result<DeveloperCodeOutcome, E> {
    use DeveloperCodeOutcome as Outcome;
    let code = diesel::sql_query(
        "SELECT id, user_id, device_key_id, state, expires_at, code_challenge, redirect_uri, scopes
         FROM mp_auth.authorization_code
         WHERE tenant_id = $1 AND code_hash = $2 AND client_id = $3 FOR UPDATE",
    )
    .bind::<SqlUuid, _>(grant.tenant)
    .bind::<Binary, _>(RedactedDigest(grant.digest.as_slice()))
    .bind::<Text, _>(grant.client)
    .get_result::<CodeRow>(conn)
    .optional()?;
    let Some(code) = code else {
        return Ok(Outcome::InvalidGrant("invalid_code"));
    };
    let now = clock.now();
    match code.state.as_str() {
        "consumed" => {
            revoke_code_tokens(conn, grant.tenant, code.id, now)?;
            return Ok(Outcome::InvalidGrant("code_reused"));
        }
        "issued" if code.expires_at > now => {}
        _ => {
            set_code_state(conn, grant.tenant, code.id, "expired", now)?;
            return Ok(Outcome::InvalidGrant("code_expired"));
        }
    }
    if !check_pkce(grant.challenge, &code.code_challenge) {
        set_code_state(conn, grant.tenant, code.id, "consumed", now)?;
        return Ok(Outcome::InvalidGrant("pkce_mismatch"));
    }
    if code.redirect_uri.as_deref() != grant.redirect {
        return Ok(Outcome::RedirectMismatch);
    }
    if !application_is_current(conn, &grant, &code)? {
        return Ok(Outcome::Revoked);
    }
    if code.scopes.iter().any(|scope| scope == "openid") {
        return Ok(Outcome::IdentityTokenRequired);
    }
    let storage = UserTokenStorage {
        tenant_id: grant.tenant,
        client: grant.client,
        device_key_id: code.device_key_id,
        new_access: grant.new_access,
        new_refresh: grant.new_refresh,
    };
    let offline = code.scopes.iter().any(|scope| scope == OFFLINE_SCOPE);
    let family = if offline {
        let id = create_family(conn, &storage, code.user_id, code.id, &code.scopes, now)?;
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
struct Eligible {
    #[diesel(sql_type = Bool)]
    eligible: bool,
}

/// Rechecks app, user, device and current tenant scope policy after acquiring the code lock.
fn application_is_current(
    conn: &mut PgConnection,
    grant: &DeveloperCodeGrant<'_>,
    code: &CodeRow,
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
                )
        ) AS eligible",
    )
    .bind::<SqlUuid, _>(grant.tenant)
    .bind::<SqlUuid, _>(grant.miniapp)
    .bind::<SqlUuid, _>(code.user_id)
    .bind::<SqlUuid, _>(code.device_key_id)
    .bind::<Array<Text>, _>(&code.scopes)
    .get_result::<Eligible>(conn)
    .map(|row| row.eligible)
}
