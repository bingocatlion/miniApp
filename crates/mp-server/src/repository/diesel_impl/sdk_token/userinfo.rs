//! Issuer-scoped access checks and transactionally audited UserInfo claims.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Array, Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use serde::Serialize;
use uuid::Uuid;

use super::identity::project_identity;
use crate::{
    audit::{AuditDetails, AuditEntry, AuditWriter},
    repository::{
        diesel_impl::{host_app::RedactedBind, oauth_jwks::resolve_issuer, TenantTx},
        RepositoryError,
    },
};

/// Bearer rejection with enough detail for a client to refresh only an expired grant.
pub(crate) enum UserInfoDenial {
    Revoked,
    Expired,
    ClientToken,
}

/// Raw OpenID Connect UserInfo claims from one active access grant.
#[derive(Serialize)]
pub(crate) struct UserInfo {
    sub: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    unionid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    picture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    phone_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
}

/// Resolves the issuer's tenant and validates a single token before requesting its KMS key.
pub(crate) fn authenticate(
    conn: &mut PgConnection,
    host: &str,
    platform_base_domain: Option<&str>,
    digest: &[u8; 32],
    now: DateTime<Utc>,
) -> Result<Result<Uuid, UserInfoDenial>, RepositoryError> {
    let Some(tenant) = active_issuer(conn, host, platform_base_domain)? else {
        return Ok(Err(UserInfoDenial::Revoked));
    };
    TenantTx::run(conn, tenant, |conn| {
        Ok(load_access(conn, tenant, digest, now)?.map(|_| tenant))
    })
}

/// Returns the tenant of the configured issuer only while it is active.
pub(crate) fn active_issuer(
    conn: &mut PgConnection,
    host: &str,
    platform_base_domain: Option<&str>,
) -> Result<Option<Uuid>, RepositoryError> {
    Ok(resolve_issuer(conn, host, platform_base_domain)?
        .filter(|issuer| issuer.tenant_state == "active")
        .map(|issuer| issuer.tenant_id))
}

/// Revalidates the bearer and commits required disclosure audit rows before returning claims.
pub(crate) fn read(
    conn: &mut PgConnection,
    tenant: Uuid,
    digest: &[u8; 32],
    now: DateTime<Utc>,
    tenant_key: &[u8; 32],
    request_id: Option<Uuid>,
) -> Result<Result<UserInfo, UserInfoDenial>, RepositoryError> {
    TenantTx::run_outbox(conn, tenant, |tx| {
        let grant = match load_access(tx.connection(), tenant, digest, now)? {
            Ok(grant) => grant,
            Err(denial) => return Ok(Err(denial)),
        };
        let subject = project_identity(
            tx.connection(),
            tenant,
            grant.app,
            grant.user,
            &grant.scopes,
            tenant_key,
        )?;
        let phone = grant.scopes.iter().any(|scope| scope == "phone");
        let email = grant.scopes.iter().any(|scope| scope == "email");
        let contacts = if phone || email {
            diesel::sql_query(
                "SELECT CASE WHEN $3 THEN phone_e164 END AS phone_number,
                        CASE WHEN $4 THEN email END AS email
                 FROM mp_auth.mp_user WHERE tenant_id = $1 AND id = $2 AND state = 'active'",
            )
            .bind::<SqlUuid, _>(tenant)
            .bind::<SqlUuid, _>(grant.user)
            .bind::<Bool, _>(phone)
            .bind::<Bool, _>(email)
            .get_result::<ContactFields>(tx.connection())?
        } else {
            ContactFields::default()
        };
        let fields = [
            contacts.phone_number.as_ref().map(|_| "phone_number"),
            contacts.email.as_ref().map(|_| "email"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        if !fields.is_empty() {
            AuditWriter.write_in(
                tx,
                AuditEntry {
                    surface: "oauth".into(),
                    actor_kind: "user".into(),
                    actor_id: grant.user.to_string(),
                    action: "pii.reveal".into(),
                    resource_ref: grant.app_ref,
                    created_at: now,
                    details: AuditDetails::Disclosure { request_id, fields },
                },
            )?;
        }
        Ok(Ok(UserInfo {
            sub: subject.openid,
            unionid: subject.unionid,
            name: subject.name,
            picture: subject.picture,
            locale: subject.locale,
            phone_number: contacts.phone_number,
            email: contacts.email,
        }))
    })
}

#[derive(Default, QueryableByName)]
struct ContactFields {
    #[diesel(sql_type = Nullable<Text>)]
    phone_number: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    email: Option<String>,
}

pub(crate) struct UserGrant {
    pub(crate) app: Uuid,
    app_ref: String,
    pub(crate) user: Uuid,
    pub(crate) scopes: Vec<String>,
    pub(crate) sdk: bool,
}

#[derive(QueryableByName)]
struct AccessRow {
    #[diesel(sql_type = SqlUuid)]
    app: Uuid,
    #[diesel(sql_type = Text)]
    app_ref: String,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    user_id: Option<Uuid>,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Bool)]
    active: bool,
    #[diesel(sql_type = Bool)]
    sdk: bool,
    #[diesel(sql_type = Array<Text>)]
    scopes: Vec<String>,
}

/// Validates the bearer within its issuer and projects only currently effective scopes.
pub(crate) fn load_access(
    conn: &mut PgConnection,
    tenant: Uuid,
    digest: &[u8; 32],
    now: DateTime<Utc>,
) -> Result<Result<UserGrant, UserInfoDenial>, RepositoryError> {
    access(conn, tenant, digest, now, " FOR SHARE OF a")
}

/// Verifies a bearer snapshot without locking its row before a credential mutation.
pub(crate) fn inspect_access(
    conn: &mut PgConnection,
    tenant: Uuid,
    digest: &[u8; 32],
    now: DateTime<Utc>,
) -> Result<Result<UserGrant, UserInfoDenial>, RepositoryError> {
    access(conn, tenant, digest, now, "")
}

/// Applies the shared issuer grant policy with the caller's internal lock mode.
fn access(
    conn: &mut PgConnection,
    tenant: Uuid,
    digest: &[u8; 32],
    now: DateTime<Utc>,
    lock: &'static str,
) -> Result<Result<UserGrant, UserInfoDenial>, RepositoryError> {
    let mut rows = diesel::sql_query(format!(
        "SELECT m.id AS app, m.app_id AS app_ref, a.user_id, a.kind, a.expires_at,
                (client.id IS NULL AND a.client_id = m.app_id || '.sdk') AS sdk,
                (a.revoked_at IS NULL AND t.state = 'active' AND m.state = 'active'
                 AND m.listing NOT IN ('tenant_offline','platform_offline','delisted')
                 AND u.state IS NOT DISTINCT FROM 'active' AND c.revoked_at IS NULL
                 AND (a.refresh_family_id IS NULL OR
                      coalesce(f.state = 'active' AND f.absolute_expires_at > $3, false))) AS active,
                ARRAY(SELECT req.scope FROM unnest(a.scopes) req(scope)
                      JOIN mp_auth.scope_catalog sc ON sc.scope = req.scope
                      WHERE (req.scope = 'openid' OR req.scope = ANY(m.approved_scopes))
                        AND NOT coalesce((settings.auth_policy -> 'disabled_scopes') ? req.scope, false)
                        AND (NOT sc.consent_required OR sc.reconfirm_each_time
                             OR req.scope = ANY(c.scopes))) AS scopes
         FROM mp_auth.access_token a
         JOIN public.tenants t ON t.id = a.tenant_id
         LEFT JOIN mp_auth.oauth_client client
           ON client.tenant_id = a.tenant_id AND client.client_id = a.client_id
         JOIN mp_miniapp.miniapp m ON m.tenant_id = a.tenant_id
           AND (m.id = client.miniapp_id OR (client.id IS NULL AND a.client_id = m.app_id || '.sdk'))
         LEFT JOIN mp_auth.mp_user u ON u.tenant_id = a.tenant_id AND u.id = a.user_id
         LEFT JOIN mp_auth.consent c ON c.tenant_id = a.tenant_id AND c.miniapp_id = m.id
           AND c.user_id = a.user_id
         LEFT JOIN mp_auth.refresh_family f ON f.tenant_id = a.tenant_id AND f.id = a.refresh_family_id
           AND f.user_id = a.user_id AND f.client_id = a.client_id
         LEFT JOIN mp_saas.tenant_settings settings ON settings.tenant_id = a.tenant_id
         WHERE a.tenant_id = $1 AND a.token_hash = $2 AND a.created_at <= $3
         LIMIT 2{lock}",
    ))
    .bind::<SqlUuid, _>(tenant)
    .bind::<Binary, _>(RedactedBind(digest.as_slice()))
    .bind::<Timestamptz, _>(now)
    .load::<AccessRow>(conn)?;
    let Some(row) = rows.pop().filter(|_| rows.is_empty()) else {
        return Ok(Err(UserInfoDenial::Revoked));
    };
    if row.kind != "user" {
        return Ok(Err(UserInfoDenial::ClientToken));
    }
    let Some(user) = row.user_id.filter(|_| row.active) else {
        return Ok(Err(UserInfoDenial::Revoked));
    };
    if row.expires_at <= now {
        return Ok(Err(UserInfoDenial::Expired));
    }
    Ok(Ok(UserGrant {
        app: row.app,
        app_ref: row.app_ref,
        user,
        scopes: row.scopes,
        sdk: row.sdk,
    }))
}
