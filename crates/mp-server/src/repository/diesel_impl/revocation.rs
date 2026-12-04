//! Synchronous platform credential revocation in a caller-owned tenant transaction.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Array, BigInt, Binary, Bool, Jsonb, Text, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::repository::RepositoryError;

/// The authenticated party that withdrew an application consent.
#[cfg(feature = "miniapp-sdk-oauth")]
#[derive(Clone, Copy)]
pub(crate) enum ConsentRevokedBy {
    User,
    Tenant,
}

#[cfg(feature = "miniapp-sdk-oauth")]
impl ConsentRevokedBy {
    /// Returns the stored actor class.
    fn label(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Tenant => "tenant",
        }
    }

    /// Returns the public reason supporting both R1 entry points.
    pub(super) fn webhook_reason(self) -> &'static str {
        match self {
            Self::User => "user_revoked",
            Self::Tenant => "tenant_revoked",
        }
    }
}

/// Reasons supported by the synchronous revocation chain.
#[derive(Clone, Copy)]
pub(super) enum RevocationCause {
    #[cfg(feature = "miniapp-sdk-oauth")]
    ConsentRevoked {
        user_id: Uuid,
        miniapp_id: Uuid,
        by: ConsentRevokedBy,
    },
    UserBanned {
        user_id: Uuid,
    },
    UserDeleted {
        user_id: Uuid,
    },
    DeviceRevoked {
        host_app_id: Uuid,
        device_key_id: Uuid,
    },
    DeviceLoggedOut {
        device_key_id: Uuid,
    },
    HostSessionRevoked {
        host_app_id: Uuid,
        user_id: Uuid,
    },
}

impl RevocationCause {
    /// Returns the persisted reason name and the minimal scope required by downstream consumers.
    fn job(self) -> (&'static str, Value) {
        match self {
            #[cfg(feature = "miniapp-sdk-oauth")]
            Self::ConsentRevoked {
                user_id,
                miniapp_id,
                ..
            } => (
                "consent_revoked",
                json!({ "user_id": user_id, "miniapp_id": miniapp_id }),
            ),
            Self::UserBanned { user_id } => ("user_banned", json!({ "user_id": user_id })),
            Self::UserDeleted { user_id } => ("user_deleted", json!({ "user_id": user_id })),
            Self::DeviceRevoked { device_key_id, .. } => {
                ("device_revoked", json!({ "device_key_id": device_key_id }))
            }
            Self::DeviceLoggedOut { device_key_id } => {
                ("device_logout", json!({ "device_key_id": device_key_id }))
            }
            Self::HostSessionRevoked {
                host_app_id,
                user_id,
            } => (
                "host_session_revoked",
                json!({ "host_app_id": host_app_id, "user_id": user_id }),
            ),
        }
    }
}

/// Shared transaction entry point for R1, R2, R4 and R5.
pub(super) struct RevocationChain;

/// Change status and cache identities for the caller to invalidate after commit.
pub(crate) struct RevocationOutcome {
    pub(crate) changed: bool,
    pub(crate) digests: RevokedCredentialDigests,
}

/// Exact cache identities affected by committed revocations.
#[derive(Default)]
pub(crate) struct RevokedCredentialDigests {
    pub(crate) manifests: Vec<[u8; 32]>,
    pub(crate) device_sessions: Vec<[u8; 32]>,
    pub(crate) access_tokens: Vec<[u8; 32]>,
}

/// Stored credential hash projected by the authoritative SQL write.
#[derive(QueryableByName)]
pub(crate) struct CredentialDigestRow {
    #[diesel(sql_type = Binary)]
    token_hash: Vec<u8>,
}

impl CredentialDigestRow {
    /// Validates the persisted SHA-256 width before constructing a cache identity.
    pub(crate) fn into_digest(self) -> Result<[u8; 32], RepositoryError> {
        self.token_hash.try_into().map_err(|_| {
            RepositoryError::Internal("invalid stored credential digest length".into())
        })
    }

    /// Validates each digest returned by an aggregate of SQL write effects.
    pub(crate) fn decode_hashes(hashes: Vec<Vec<u8>>) -> Result<Vec<[u8; 32]>, RepositoryError> {
        hashes
            .into_iter()
            .map(|token_hash| Self { token_hash }.into_digest())
            .collect()
    }
}

/// Access and device-session cache identities returned by the same credential write.
#[derive(QueryableByName)]
pub(crate) struct AuthRevocationRows {
    #[diesel(sql_type = Array<Binary>)]
    access_tokens: Vec<Vec<u8>>,
    #[diesel(sql_type = Array<Binary>)]
    device_sessions: Vec<Vec<u8>>,
}

impl AuthRevocationRows {
    /// Converts the affected rows to exact cache addresses for post-commit eviction.
    pub(crate) fn into_digests(self) -> Result<RevokedCredentialDigests, RepositoryError> {
        Ok(RevokedCredentialDigests {
            access_tokens: CredentialDigestRow::decode_hashes(self.access_tokens)?,
            device_sessions: CredentialDigestRow::decode_hashes(self.device_sessions)?,
            ..Default::default()
        })
    }
}

#[derive(QueryableByName)]
struct DeletedHostSessions {
    #[diesel(sql_type = BigInt)]
    deleted: i64,
}

#[derive(QueryableByName)]
struct ChangedCredentials {
    #[diesel(sql_type = Bool)]
    changed: bool,
    #[diesel(sql_type = Array<Binary>)]
    device_sessions: Vec<Vec<u8>>,
}

impl RevocationChain {
    /// Applies credential changes and writes their completion record under the caller's authority lock.
    pub(super) fn execute(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        cause: RevocationCause,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        Ok(Self::execute_with_effects(conn, tenant_id, cause, now)?.changed)
    }

    /// Returns the affected credential digests alongside the existing change result.
    pub(super) fn execute_with_effects(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        cause: RevocationCause,
        now: DateTime<Utc>,
    ) -> Result<RevocationOutcome, RepositoryError> {
        let (reason, scope) = cause.job();
        let mut digests = RevokedCredentialDigests::default();
        let changed = match cause {
            #[cfg(feature = "miniapp-sdk-oauth")]
            RevocationCause::ConsentRevoked {
                user_id,
                miniapp_id,
                by,
            } => {
                let (changed, access_tokens) =
                    revoke_consent(conn, tenant_id, user_id, miniapp_id, by, now)?;
                digests.access_tokens = access_tokens;
                changed
            }
            RevocationCause::UserBanned { user_id } | RevocationCause::UserDeleted { user_id } => {
                digests = revoke_user(conn, tenant_id, user_id, reason, now)?;
                true
            }
            RevocationCause::DeviceRevoked {
                host_app_id,
                device_key_id,
            } => {
                digests = revoke_device(conn, tenant_id, host_app_id, device_key_id, reason, now)?;
                true
            }
            RevocationCause::DeviceLoggedOut { device_key_id } => {
                digests.device_sessions =
                    revoke_device_sessions(conn, tenant_id, device_key_id, reason, now)?;
                true
            }
            RevocationCause::HostSessionRevoked {
                host_app_id,
                user_id,
            } => {
                let (changed, device_sessions) =
                    revoke_host(conn, tenant_id, host_app_id, user_id, reason, now)?;
                digests.device_sessions = device_sessions;
                changed
            }
        };
        if changed {
            diesel::sql_query(
                "INSERT INTO mp_auth.revocation_job (tenant_id, reason, scope, state, created_at, done_at)
                 VALUES ($1, $2, $3, 'done', $4, $4)",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<Text, _>(reason)
            .bind::<Jsonb, _>(scope)
            .bind::<Timestamptz, _>(now)
            .execute(conn)?;
        }
        tracing::debug!(
            %tenant_id,
            reason,
            changed,
            manifest_cache_keys = digests.manifests.len(),
            device_session_cache_keys = digests.device_sessions.len(),
            access_token_cache_keys = digests.access_tokens.len(),
            "synchronous revocation applied"
        );
        Ok(RevocationOutcome { changed, digests })
    }
}

#[cfg(feature = "miniapp-sdk-oauth")]
#[derive(QueryableByName)]
struct ClientId {
    #[diesel(sql_type = Text)]
    client_id: String,
}

/// Retires one app's user consent, unused codes and all SDK and developer credential families.
#[cfg(feature = "miniapp-sdk-oauth")]
fn revoke_consent(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: Uuid,
    app: Uuid,
    by: ConsentRevokedBy,
    now: DateTime<Utc>,
) -> Result<(bool, Vec<[u8; 32]>), RepositoryError> {
    let changed = diesel::sql_query(
        "UPDATE mp_auth.consent SET revoked_at = $4, revoked_by = $5
         WHERE tenant_id = $1 AND user_id = $2 AND miniapp_id = $3 AND revoked_at IS NULL",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(user)
    .bind::<SqlUuid, _>(app)
    .bind::<Timestamptz, _>(now)
    .bind::<Text, _>(by.label())
    .execute(conn)?;
    if changed == 0 {
        return Ok((false, Vec::new()));
    }

    let clients: Vec<_> = diesel::sql_query(
        "SELECT client_id FROM mp_auth.oauth_client WHERE tenant_id = $1 AND miniapp_id = $2
         UNION
         SELECT m.app_id || suffix.value AS client_id FROM mp_miniapp.miniapp m
           CROSS JOIN unnest(ARRAY['', '.sandbox', '.sdk']) AS suffix(value)
         WHERE m.tenant_id = $1 AND m.id = $2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .load::<ClientId>(conn)?
    .into_iter()
    .map(|row| row.client_id)
    .collect();

    diesel::sql_query(
        "UPDATE mp_auth.authorization_code SET state = 'expired'
         WHERE tenant_id = $1 AND user_id = $2 AND client_id = ANY($3) AND state = 'issued'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(user)
    .bind::<Array<Text>, _>(&clients)
    .execute(conn)?;
    diesel::sql_query(
        "UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = 'consent_revoked'
         WHERE tenant_id = $1 AND user_id = $2 AND client_id = ANY($3) AND state = 'active'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(user)
    .bind::<Array<Text>, _>(&clients)
    .execute(conn)?;
    let access_tokens = diesel::sql_query(
        "WITH revoked AS (
             UPDATE mp_auth.access_token SET revoked_at = $4
             WHERE tenant_id = $1 AND user_id = $2 AND kind = 'user'
               AND client_id = ANY($3) AND revoked_at IS NULL
             RETURNING token_hash, expires_at
         )
         SELECT token_hash::bytea AS token_hash FROM revoked WHERE expires_at > $4",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(user)
    .bind::<Array<Text>, _>(&clients)
    .bind::<Timestamptz, _>(now)
    .load::<CredentialDigestRow>(conn)?
    .into_iter()
    .map(CredentialDigestRow::into_digest)
    .collect::<Result<Vec<_>, _>>()?;
    Ok((true, access_tokens))
}

/// Invalidates terminal-user credentials and consent across the tenant (R2).
fn revoke_user(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    reason: &'static str,
    now: DateTime<Utc>,
) -> Result<RevokedCredentialDigests, RepositoryError> {
    // Match the device-before-credentials order of R4, including previous user bindings.
    diesel::sql_query(
        "SELECT d.id FROM mp_auth.device_key d
         WHERE d.tenant_id = $1 AND (d.user_id = $2 OR d.id IN (
             SELECT device_key_id FROM mp_auth.device_session
             WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL
             UNION
             SELECT device_key_id FROM mp_auth.refresh_family
             WHERE tenant_id = $1 AND user_id = $2
         )) ORDER BY d.id FOR UPDATE",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(user_id)
    .execute(conn)?;
    diesel::sql_query(
        "UPDATE mp_auth.device_key SET user_id = NULL, bound_host_session_id = NULL
         WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(user_id)
    .execute(conn)?;
    diesel::sql_query("SELECT mp_auth.delete_disabled_user_host_sessions($1, $2)")
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<SqlUuid, _>(user_id)
        .execute(conn)?;
    let revoked = diesel::sql_query(
        "WITH revoked_consents AS (
            UPDATE mp_auth.consent SET revoked_at = $4, revoked_by = $3
             WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL
         ), revoked_families AS (
            UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = $3
             WHERE tenant_id = $1 AND user_id = $2 AND state = 'active'
         ), revoked_access AS (
            UPDATE mp_auth.access_token SET revoked_at = $4
             WHERE tenant_id = $1 AND user_id = $2 AND kind = 'user' AND revoked_at IS NULL
             RETURNING token_hash, expires_at
         ), revoked_sessions AS (
            UPDATE mp_auth.device_session SET revoked_at = $4
            WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL
            RETURNING token_hash, expires_at
         )
         SELECT ARRAY(SELECT token_hash::bytea FROM revoked_access WHERE expires_at > $4) AS access_tokens,
                ARRAY(SELECT token_hash::bytea FROM revoked_sessions WHERE expires_at > $4) AS device_sessions",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(user_id)
    .bind::<Text, _>(reason)
    .bind::<Timestamptz, _>(now)
    .get_result::<AuthRevocationRows>(conn)?;
    revoked.into_digests()
}

/// Invalidates credentials of one device after revocation or key replacement (R4).
fn revoke_device(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    host_app_id: Uuid,
    device_key_id: Uuid,
    reason: &'static str,
    now: DateTime<Utc>,
) -> Result<RevokedCredentialDigests, RepositoryError> {
    let manifests = diesel::sql_query(
        "SELECT token_hash FROM mp_auth.revoke_device_manifest_cache_keys($1, $2, $3, $4)",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(host_app_id)
    .bind::<SqlUuid, _>(device_key_id)
    .bind::<Timestamptz, _>(now)
    .load::<CredentialDigestRow>(conn)?
    .into_iter()
    .map(CredentialDigestRow::into_digest)
    .collect::<Result<Vec<_>, _>>()?;
    let device_sessions = revoke_device_sessions(conn, tenant_id, device_key_id, reason, now)?;
    Ok(RevokedCredentialDigests {
        manifests,
        device_sessions,
        ..Default::default()
    })
}

/// Revokes the device's OAuth families and sessions while retaining its enrollment.
fn revoke_device_sessions(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    device_key_id: Uuid,
    reason: &'static str,
    now: DateTime<Utc>,
) -> Result<Vec<[u8; 32]>, RepositoryError> {
    let rows = diesel::sql_query(
        "WITH families AS MATERIALIZED (
            SELECT id FROM mp_auth.refresh_family WHERE tenant_id = $1 AND device_key_id = $2
         ), revoked_families AS (
            UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = $3
            WHERE tenant_id = $1 AND id IN (SELECT id FROM families) AND state = 'active'
         ), revoked_access AS (
            UPDATE mp_auth.access_token SET revoked_at = $4
            WHERE tenant_id = $1 AND refresh_family_id IN (SELECT id FROM families) AND revoked_at IS NULL
         ), revoked_sessions AS (
            UPDATE mp_auth.device_session SET revoked_at = $4
            WHERE tenant_id = $1 AND device_key_id = $2 AND revoked_at IS NULL
            RETURNING token_hash, expires_at
         )
         SELECT token_hash::bytea AS token_hash FROM revoked_sessions WHERE expires_at > $4",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(device_key_id)
    .bind::<Text, _>(reason)
    .bind::<Timestamptz, _>(now)
    .load::<CredentialDigestRow>(conn)?;
    rows.into_iter()
        .map(CredentialDigestRow::into_digest)
        .collect()
}

/// Removes one user's host sessions, platform bindings and scoped credentials (R5).
fn revoke_host(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    host_app_id: Uuid,
    user_id: Uuid,
    reason: &'static str,
    now: DateTime<Utc>,
) -> Result<(bool, Vec<[u8; 32]>), RepositoryError> {
    let host_sessions =
        diesel::sql_query("SELECT mp_auth.delete_host_user_sessions($1, $2, $3) AS deleted")
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .bind::<SqlUuid, _>(user_id)
            .get_result::<DeletedHostSessions>(conn)?;
    let credentials = diesel::sql_query(
        "WITH devices AS MATERIALIZED (
            SELECT id FROM mp_auth.device_key WHERE tenant_id = $1 AND host_app_id = $2
         ), families AS MATERIALIZED (
            SELECT id FROM mp_auth.refresh_family
             WHERE tenant_id = $1 AND user_id = $3 AND device_key_id IN (SELECT id FROM devices)
         ), revoked_families AS (
            UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = $4
             WHERE tenant_id = $1 AND id IN (SELECT id FROM families) AND state = 'active' RETURNING 1
         ), revoked_access AS (
            UPDATE mp_auth.access_token SET revoked_at = $5
             WHERE tenant_id = $1 AND refresh_family_id IN (SELECT id FROM families)
               AND revoked_at IS NULL RETURNING 1
         ), revoked_devices AS (
            UPDATE mp_auth.device_session SET revoked_at = $5
             WHERE tenant_id = $1 AND user_id = $3 AND device_key_id IN (SELECT id FROM devices)
               AND revoked_at IS NULL RETURNING token_hash, expires_at
         ), unbound AS (
            UPDATE mp_auth.device_key SET user_id = NULL, bound_host_session_id = NULL
             WHERE tenant_id = $1 AND host_app_id = $2 AND user_id = $3 RETURNING 1
         )
         SELECT EXISTS (SELECT 1 FROM revoked_families) OR EXISTS (SELECT 1 FROM revoked_access)
             OR EXISTS (SELECT 1 FROM revoked_devices) OR EXISTS (SELECT 1 FROM unbound) AS changed,
             ARRAY(SELECT token_hash::bytea FROM revoked_devices WHERE expires_at > $5) AS device_sessions",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(host_app_id)
    .bind::<SqlUuid, _>(user_id)
    .bind::<Text, _>(reason)
    .bind::<Timestamptz, _>(now)
    .get_result::<ChangedCredentials>(conn)?;
    let device_sessions = CredentialDigestRow::decode_hashes(credentials.device_sessions)?;
    Ok((
        host_sessions.deleted != 0 || credentials.changed,
        device_sessions,
    ))
}
