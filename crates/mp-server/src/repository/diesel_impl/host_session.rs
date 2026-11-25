//! Terminal-user mapping and scoped host session issuance.

use chrono::{DateTime, Duration, Utc};
use diesel::{
    sql_types::{BigInt, Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use serde_json::json;
use uuid::Uuid;

use super::{
    device_key::{lock_active_host, DeviceScope},
    host_app::RedactedBind,
    TenantTx,
};
use crate::{
    outbox::{NewWebhookOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn},
    repository::RepositoryError,
};

const DEFAULT_TTL_SECS: i64 = 7 * 86_400;
const MAX_TTL_SECS: i64 = 30 * 86_400;
const PROFILE_EVENT: &str = "user.profile.updated";

/// Optional metadata supplied by a verified host.
pub struct HostUserProfile<'a> {
    pub nickname: &'a str,
    pub avatar_url: &'a str,
    pub phone: Option<&'a str>,
}

/// Host-side identity and lifetime for one session.
pub struct HostSessionRequest<'a> {
    pub host_user_id: &'a str,
    pub profile: Option<HostUserProfile<'a>>,
    pub ttl_secs: Option<i64>,
}

/// A successfully issued host user token.
pub struct IssuedHostSession {
    pub token: OpaqueToken,
    pub expires_at: DateTime<Utc>,
}

/// Failures distinguished by the distribution endpoint.
#[derive(Debug, thiserror::Error)]
pub enum HostSessionError {
    #[error("active scoped host not found")]
    HostUnavailable,
    #[error("host uses native accounts")]
    NativeHost,
    #[error("host user is disabled")]
    UserDisabled,
    #[error("invalid host user {0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Repository(#[from] RepositoryError),
}

impl From<diesel::result::Error> for HostSessionError {
    /// Preserves database errors under the repository error boundary.
    fn from(error: diesel::result::Error) -> Self {
        RepositoryError::from(error).into()
    }
}

/// PostgreSQL host session repository.
pub struct HostSessionRepository;

#[derive(QueryableByName)]
struct HostSource {
    #[diesel(sql_type = Text)]
    user_source: String,
}

#[derive(QueryableByName)]
struct HostPlan {
    #[diesel(sql_type = Nullable<Text>)]
    auth_tier: Option<String>,
}

#[derive(QueryableByName)]
struct UserId {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

#[derive(QueryableByName)]
struct ExistingUser {
    #[diesel(embed)]
    user: UserId,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Nullable<Text>)]
    nickname: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    avatar_url: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    phone_e164: Option<String>,
}

#[derive(QueryableByName)]
struct HostSessionWrite {
    #[diesel(sql_type = Bool)]
    written: bool,
}

#[derive(QueryableByName)]
struct HostSessionDeletes {
    #[diesel(sql_type = BigInt)]
    deleted: i64,
}

#[derive(QueryableByName)]
struct WebhookRecipient {
    #[diesel(sql_type = Text)]
    client_id: String,
    #[diesel(sql_type = Text)]
    openid: String,
}

impl HostSessionRepository {
    /// Maps the host-side identity and issues a token in the same transaction.
    pub fn issue(
        conn: &mut PgConnection,
        scope: DeviceScope,
        request: HostSessionRequest<'_>,
        now: DateTime<Utc>,
    ) -> Result<IssuedHostSession, HostSessionError> {
        validate_host_user(request.host_user_id)?;
        let ttl = request
            .ttl_secs
            .unwrap_or(DEFAULT_TTL_SECS)
            .min(MAX_TTL_SECS);
        if ttl <= 0 {
            return Err(HostSessionError::Invalid("ttl"));
        }
        let expires_at = now
            .checked_add_signed(Duration::seconds(ttl))
            .ok_or(HostSessionError::Invalid("ttl"))?;
        let token = OpaqueToken::generate(TokenPrefix::HostUser)
            .map_err(|error| RepositoryError::Internal(error.to_string()))?;

        let result = TenantTx::run_with(conn, scope.tenant_id, |conn| {
            require_mapped_host(conn, scope)?;
            let tier = host_auth_tier(conn, scope.tenant_id)?;
            let phone = profile_phone(&tier, request.profile.as_ref())?;
            let (user_id, fields) = save_user(conn, scope, &request, phone)?;
            let written = diesel::sql_query(
                "SELECT mp_auth.issue_host_user_session($1, $2, $3, $4, $5, $6) AS written",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(user_id)
            .bind::<Binary, _>(RedactedBind(token.hash().as_slice()))
            .bind::<Timestamptz, _>(now)
            .bind::<Timestamptz, _>(expires_at)
            .get_result::<HostSessionWrite>(conn)?;
            if !written.written {
                return Err(HostSessionError::HostUnavailable);
            }
            enqueue_profile_updates(conn, scope.tenant_id, user_id, &fields)?;
            Ok(())
        });
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id,
            issued = result.is_ok(), "host user session issuance resolved");
        result?;
        Ok(IssuedHostSession { token, expires_at })
    }

    /// Clears the scoped host binding and revokes R5 credentials atomically.
    pub fn revoke(
        conn: &mut PgConnection,
        scope: DeviceScope,
        host_user_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, HostSessionError> {
        validate_host_user(host_user_id)?;
        let result = TenantTx::run_with(conn, scope.tenant_id, |conn| {
            require_mapped_host(conn, scope)?;
            let user = diesel::sql_query(
                "SELECT id FROM mp_auth.mp_user
                 WHERE tenant_id = $1 AND host_app_id = $2 AND host_user_id = $3 AND source = 'host'
                 FOR UPDATE",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<Text, _>(RedactedBind(host_user_id))
            .get_result::<UserId>(conn)
            .optional()?;
            let Some(user) = user else {
                return Ok(false);
            };
            Ok(revoke_host_credentials(conn, scope, user.id, now)?)
        });
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id,
            revoked = matches!(result, Ok(true)), "host user session revocation resolved");
        result
    }
}

/// Validates the supported Unicode length for a scoped host identifier.
fn validate_host_user(host_user_id: &str) -> Result<(), HostSessionError> {
    if !(1..=128).contains(&host_user_id.chars().take(129).count()) {
        return Err(HostSessionError::Invalid("host_user_id"));
    }
    Ok(())
}

/// Locks the active host and requires a host-mapped identity source.
fn require_mapped_host(
    conn: &mut PgConnection,
    scope: DeviceScope,
) -> Result<(), HostSessionError> {
    if !lock_active_host(conn, scope)? {
        return Err(HostSessionError::HostUnavailable);
    }
    let source = diesel::sql_query(
        "SELECT user_source FROM mp_identity.host_app WHERE tenant_id = $1 AND id = $2",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(scope.host_app_id)
    .get_result::<HostSource>(conn)
    .optional()?
    .ok_or(HostSessionError::HostUnavailable)?;
    if source.user_source != "host" {
        return Err(HostSessionError::NativeHost);
    }
    Ok(())
}

/// Resolves the tenant's assigned or default plan under the caller's authority lock.
fn host_auth_tier(conn: &mut PgConnection, tenant_id: Uuid) -> Result<String, HostSessionError> {
    let plan = diesel::sql_query(
        "SELECT CASE WHEN t.plan_id IS NULL THEN coalesce(plan.auth_tier, 'basic') ELSE plan.auth_tier END AS auth_tier
         FROM public.tenants t
         LEFT JOIN LATERAL (
           SELECT p.auth_tier FROM mp_saas.tenant_plan p
           WHERE p.id = t.plan_id OR (t.plan_id IS NULL AND p.is_default)
           ORDER BY p.id LIMIT 1
         ) AS plan ON true
         WHERE t.id = $1",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .get_result::<HostPlan>(conn)
    .optional()?
    .ok_or(HostSessionError::HostUnavailable)?;
    plan.auth_tier
        .ok_or_else(|| RepositoryError::Configuration("host auth plan unavailable".into()).into())
}

/// Revokes credentials under the caller's user lock and records a completed R5 job if anything changed.
fn revoke_host_credentials(
    conn: &mut PgConnection,
    scope: DeviceScope,
    user_id: Uuid,
    now: DateTime<Utc>,
) -> Result<bool, RepositoryError> {
    let deleted =
        diesel::sql_query("SELECT mp_auth.delete_host_user_sessions($1, $2, $3) AS deleted")
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(user_id)
            .get_result::<HostSessionDeletes>(conn)?
            .deleted;
    let jobs = diesel::sql_query(
        "WITH devices AS MATERIALIZED (
            SELECT id FROM mp_auth.device_key WHERE tenant_id = $1 AND host_app_id = $2
         ), families AS MATERIALIZED (
            SELECT id FROM mp_auth.refresh_family
             WHERE tenant_id = $1 AND user_id = $3 AND device_key_id IN (SELECT id FROM devices)
         ), revoked_families AS (
            UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = 'host_session_revoked'
             WHERE tenant_id = $1 AND id IN (SELECT id FROM families) AND state = 'active' RETURNING 1
         ), revoked_access AS (
            UPDATE mp_auth.access_token SET revoked_at = $4
             WHERE tenant_id = $1 AND refresh_family_id IN (SELECT id FROM families)
               AND revoked_at IS NULL RETURNING 1
         ), revoked_devices AS (
            UPDATE mp_auth.device_session SET revoked_at = $4
             WHERE tenant_id = $1 AND user_id = $3 AND device_key_id IN (SELECT id FROM devices)
               AND revoked_at IS NULL RETURNING 1
         ), unbound AS (
            UPDATE mp_auth.device_key SET user_id = NULL, bound_host_session_id = NULL
             WHERE tenant_id = $1 AND host_app_id = $2 AND user_id = $3 RETURNING 1
         )
         INSERT INTO mp_auth.revocation_job (tenant_id, reason, scope, state, created_at, done_at)
         SELECT $1, 'host_session_revoked',
                jsonb_build_object('host_app_id', $2::uuid, 'user_id', $3::uuid), 'done', $4, $4
          WHERE $5 > 0 OR EXISTS (SELECT 1 FROM revoked_families)
             OR EXISTS (SELECT 1 FROM revoked_access) OR EXISTS (SELECT 1 FROM revoked_devices)
             OR EXISTS (SELECT 1 FROM unbound)",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(scope.host_app_id)
    .bind::<SqlUuid, _>(user_id)
    .bind::<Timestamptz, _>(now)
    .bind::<BigInt, _>(deleted)
    .execute(conn)?;
    Ok(jobs != 0)
}

/// Returns only the phone number the tenant plan allows the host to supply.
fn profile_phone<'a>(
    auth_tier: &str,
    profile: Option<&HostUserProfile<'a>>,
) -> Result<Option<&'a str>, HostSessionError> {
    let phone = profile.and_then(|profile| profile.phone);
    let Some(phone) = phone.filter(|_| auth_tier != "basic") else {
        return Ok(None);
    };
    let digits = phone
        .strip_prefix('+')
        .ok_or(HostSessionError::Invalid("phone"))?;
    if !(2..=15).contains(&digits.len())
        || digits.starts_with('0')
        || !digits.bytes().all(|digit| digit.is_ascii_digit())
    {
        return Err(HostSessionError::Invalid("phone"));
    }
    Ok(Some(phone))
}

/// Allocates the canonical user ID or locks the existing mapping for a profile update.
fn save_user(
    conn: &mut PgConnection,
    scope: DeviceScope,
    request: &HostSessionRequest<'_>,
    phone: Option<&str>,
) -> Result<(Uuid, Vec<&'static str>), HostSessionError> {
    let candidate = Uuid::now_v7();
    let user_ref = PublicIdKind::EndUser.encode(candidate.as_u128());
    let nickname = request
        .profile
        .as_ref()
        .map(|profile| RedactedBind(profile.nickname));
    let avatar_url = request
        .profile
        .as_ref()
        .map(|profile| RedactedBind(profile.avatar_url));
    let row = diesel::sql_query(
        "INSERT INTO mp_auth.mp_user
           (id, tenant_id, user_ref, source, host_app_id, host_user_id, nickname, avatar_url, phone_e164)
         VALUES ($1, $2, $3, 'host', $4, $5, $6, $7, $8)
         ON CONFLICT DO NOTHING RETURNING id",
    )
    .bind::<SqlUuid, _>(candidate)
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<Text, _>(&user_ref)
    .bind::<SqlUuid, _>(scope.host_app_id)
    .bind::<Text, _>(RedactedBind(request.host_user_id))
    .bind::<Nullable<Text>, _>(nickname)
    .bind::<Nullable<Text>, _>(avatar_url)
    .bind::<Nullable<Text>, _>(phone.map(RedactedBind))
    .get_result::<UserId>(conn)
    .optional()?;
    if let Some(row) = row {
        return Ok((row.id, Vec::new()));
    }

    let previous = diesel::sql_query(
        "SELECT id, state, nickname, avatar_url, phone_e164 FROM mp_auth.mp_user
         WHERE tenant_id = $1 AND host_app_id = $2 AND host_user_id = $3 AND source = 'host'
         FOR UPDATE",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(scope.host_app_id)
    .bind::<Text, _>(RedactedBind(request.host_user_id))
    .get_result::<ExistingUser>(conn)?;
    if previous.state != "active" {
        return Err(HostSessionError::UserDisabled);
    }
    let id = previous.user.id;
    let Some(profile) = &request.profile else {
        return Ok((id, Vec::new()));
    };
    let fields: Vec<_> = [
        (
            "nickname",
            previous.nickname.as_deref() != Some(profile.nickname),
        ),
        (
            "avatar_url",
            previous.avatar_url.as_deref() != Some(profile.avatar_url),
        ),
    ]
    .into_iter()
    .filter_map(|(name, changed)| changed.then_some(name))
    .collect();
    if !fields.is_empty()
        || phone.is_some_and(|phone| previous.phone_e164.as_deref() != Some(phone))
    {
        diesel::sql_query(
            "UPDATE mp_auth.mp_user
             SET nickname = $3, avatar_url = $4, phone_e164 = coalesce($5, phone_e164), revision = revision + 1
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<SqlUuid, _>(id)
        .bind::<Text, _>(RedactedBind(profile.nickname))
        .bind::<Text, _>(RedactedBind(profile.avatar_url))
        .bind::<Nullable<Text>, _>(phone.map(RedactedBind))
        .execute(conn)?;
    }
    Ok((id, fields))
}

/// Writes per-client profile notifications under the same transaction as the public update.
fn enqueue_profile_updates(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    fields: &[&str],
) -> Result<(), RepositoryError> {
    if fields.is_empty() {
        return Ok(());
    }
    let clients = diesel::sql_query(
        "SELECT client.client_id, mapping.openid
         FROM mp_auth.consent consent
         JOIN mp_auth.openid_mapping mapping ON mapping.user_id = consent.user_id AND mapping.miniapp_id = consent.miniapp_id
         JOIN mp_auth.oauth_client client ON client.tenant_id = consent.tenant_id AND client.miniapp_id = consent.miniapp_id
         WHERE consent.tenant_id = $1 AND consent.user_id = $2 AND consent.revoked_at IS NULL
           AND 'profile' = ANY(consent.scopes) AND $3 = ANY(client.webhook_events)
           AND client.webhook_url IS NOT NULL AND client.webhook_disabled_at IS NULL",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(user_id)
    .bind::<Text, _>(PROFILE_EVENT)
    .load::<WebhookRecipient>(conn)?;
    let mut tx = TenantTxConn::new(conn, tenant_id);
    for client in clients {
        PostgresOutboxWriter.write_webhook(
            &mut tx,
            NewWebhookOutbox {
                client_id: client.client_id,
                event: PROFILE_EVENT.into(),
                event_id: Uuid::now_v7(),
                payload: json!({"openid": client.openid, "fields": fields}),
            },
        )?;
    }
    Ok(())
}
