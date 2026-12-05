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

const ACTIVE_ACCESS: &str = "a.revoked_at IS NULL AND t.state = 'active' AND m.state = 'active'
    AND m.listing NOT IN ('tenant_offline','platform_offline','delisted')
    AND (u.state IS NOT DISTINCT FROM 'active'
         OR (a.kind = 'client' AND a.user_id IS NULL AND a.refresh_family_id IS NULL AND client.id IS NOT NULL))
    AND c.revoked_at IS NULL
    AND (a.refresh_family_id IS NULL OR
         coalesce(f.state = 'active' AND f.absolute_expires_at > $3, false))";

const ACCESS_SOURCE: &str = "FROM mp_auth.access_token a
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
    WHERE a.tenant_id = $1 AND a.token_hash = $2 AND a.created_at <= $3";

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

/// Positive issuer binding stored under a credential digest.
#[derive(Clone, Copy)]
#[cfg_attr(feature = "redis-cache", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct AccessTokenBinding {
    pub(crate) tenant_id: Uuid,
    pub(crate) expires_at: DateTime<Utc>,
}

/// Live authority before a UserInfo request obtains the tenant key.
pub(crate) struct AccessPreflight {
    pub(crate) issuer: Option<Uuid>,
    pub(crate) binding: Result<AccessTokenBinding, UserInfoDenial>,
    pub(crate) confirmed_hint: bool,
}

/// Resolves the live issuer and checks the grant before looking up the tenant key.
pub(crate) fn authenticate(
    conn: &mut PgConnection,
    host: &str,
    platform_base_domain: Option<&str>,
    digest: &[u8; 32],
    now: DateTime<Utc>,
    hint: Option<AccessTokenBinding>,
) -> Result<AccessPreflight, RepositoryError> {
    let Some(tenant) = active_issuer(conn, host, platform_base_domain)? else {
        return Ok(AccessPreflight {
            issuer: None,
            binding: Err(UserInfoDenial::Revoked),
            confirmed_hint: false,
        });
    };
    TenantTx::run(conn, tenant, |conn| {
        if let Some(hint) = hint.filter(|hint| hint.tenant_id == tenant && hint.expires_at > now) {
            if confirm_access(conn, digest, hint, now)? {
                return Ok(AccessPreflight {
                    issuer: Some(tenant),
                    binding: Ok(hint),
                    confirmed_hint: true,
                });
            }
        }
        let binding = load_access(conn, tenant, digest, now)?.map(|grant| AccessTokenBinding {
            tenant_id: tenant,
            expires_at: grant.expires_at,
        });
        Ok(AccessPreflight {
            issuer: Some(tenant),
            binding,
            confirmed_hint: false,
        })
    })
}

#[derive(QueryableByName)]
struct AccessConfirmation {
    #[diesel(sql_type = Bool)]
    confirmed: bool,
}

/// Checks uniqueness and live grant authority without projecting scopes or claims for a cache hit.
fn confirm_access(
    conn: &mut PgConnection,
    digest: &[u8; 32],
    binding: AccessTokenBinding,
    now: DateTime<Utc>,
) -> Result<bool, RepositoryError> {
    let result = diesel::sql_query(format!(
        "SELECT count(*) = 1 AND coalesce(bool_and(matches_binding), false) AS confirmed
         FROM (
             SELECT (a.kind = 'user' AND a.user_id IS NOT NULL AND a.expires_at = $4
                 AND a.expires_at > $3 AND ({ACTIVE_ACCESS})) AS matches_binding
             {ACCESS_SOURCE}
             LIMIT 2 FOR SHARE OF a
         ) candidates",
    ))
    .bind::<SqlUuid, _>(binding.tenant_id)
    .bind::<Binary, _>(RedactedBind(digest.as_slice()))
    .bind::<Timestamptz, _>(now)
    .bind::<Timestamptz, _>(binding.expires_at)
    .get_result::<AccessConfirmation>(conn)?;
    Ok(result.confirmed)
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
    expires_at: DateTime<Utc>,
}

#[derive(QueryableByName)]
struct AccessRow {
    #[diesel(sql_type = SqlUuid)]
    app: Uuid,
    #[diesel(sql_type = Text)]
    app_ref: String,
    #[diesel(sql_type = Text)]
    client_id: String,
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
    let Some(row) = access_row(conn, tenant, digest, now, lock)? else {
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
        expires_at: row.expires_at,
    }))
}

/// An active OAuth file principal and the exact app granted to it.
pub(crate) struct FileAccess {
    pub(crate) app: Uuid,
    pub(crate) user: Option<Uuid>,
    pub(crate) client_id: String,
}

/// File access rejects a missing scope independently of an expired bearer.
pub(crate) enum FileAccessDenial {
    Revoked,
    Expired,
    Scope,
}

/// The file capability required by an Open API operation.
#[derive(Clone, Copy)]
pub(crate) enum FileAccessScope {
    Read,
    Write,
}

/// Checks a user or persisted confidential client bearer within the issuer transaction.
pub(crate) fn load_file_access(
    conn: &mut PgConnection,
    tenant: Uuid,
    digest: &[u8; 32],
    now: DateTime<Utc>,
    scope: FileAccessScope,
) -> Result<Result<FileAccess, FileAccessDenial>, RepositoryError> {
    let Some(row) = access_row(conn, tenant, digest, now, " FOR SHARE OF a")? else {
        return Ok(Err(FileAccessDenial::Revoked));
    };
    let valid_subject = match row.kind.as_str() {
        "user" => row.user_id.is_some(),
        "client" => row.user_id.is_none() && !row.sdk,
        _ => false,
    };
    if !row.active || !valid_subject {
        return Ok(Err(FileAccessDenial::Revoked));
    }
    if row.expires_at <= now {
        return Ok(Err(FileAccessDenial::Expired));
    }
    let required = match scope {
        FileAccessScope::Read => "file.read",
        FileAccessScope::Write => "file.write",
    };
    if !row.scopes.iter().any(|scope| scope == required) {
        return Ok(Err(FileAccessDenial::Scope));
    }
    Ok(Ok(FileAccess {
        app: row.app,
        user: row.user_id,
        client_id: row.client_id,
    }))
}

/// Resolves the unique live issuer row before endpoint-specific subject checks.
fn access_row(
    conn: &mut PgConnection,
    tenant: Uuid,
    digest: &[u8; 32],
    now: DateTime<Utc>,
    lock: &'static str,
) -> Result<Option<AccessRow>, RepositoryError> {
    let mut rows = diesel::sql_query(format!(
        "SELECT m.id AS app, m.app_id AS app_ref, a.client_id, a.user_id, a.kind, a.expires_at,
                (client.id IS NULL AND a.client_id = m.app_id || '.sdk') AS sdk,
                ({ACTIVE_ACCESS}) AS active,
                ARRAY(SELECT req.scope FROM unnest(a.scopes) req(scope)
                      JOIN mp_auth.scope_catalog sc ON sc.scope = req.scope
                      WHERE (req.scope = 'openid' OR req.scope = ANY(m.approved_scopes))
                        AND NOT coalesce((settings.auth_policy -> 'disabled_scopes') ? req.scope, false)
                        AND (NOT sc.consent_required OR sc.reconfirm_each_time
                             OR req.scope = ANY(c.scopes)
                             OR (a.kind = 'client' AND client.id IS NOT NULL))) AS scopes
         {ACCESS_SOURCE}
         LIMIT 2{lock}",
    ))
    .bind::<SqlUuid, _>(tenant)
    .bind::<Binary, _>(RedactedBind(digest.as_slice()))
    .bind::<Timestamptz, _>(now)
    .load::<AccessRow>(conn)?;
    Ok(rows.pop().filter(|_| rows.is_empty()))
}
