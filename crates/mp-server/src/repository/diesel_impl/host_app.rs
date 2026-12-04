//! Tenant-scoped PostgreSQL host identity persistence.

use std::fmt;

use chrono::{DateTime, Utc};
use diesel::{
    pg::Pg,
    serialize::{self, Output, ToSql},
    sql_types::{Array, BigInt, Binary, Jsonb, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use crate::repository::{
    HostApp, HostAppRepository, HostKey, HostKeySlot, HostKeyTarget, HostSigningKey, NewHostApp,
    NewHostKey, RepositoryError,
};

use super::TenantTx;

#[cfg(feature = "redis-cache")]
use crate::repository::HostSigningMetadata;

const HOST_COLUMNS: &str =
    "id, tenant_id, host_ref, name, platforms, bundle_ids, user_source, state, revision";
const SCOPED_KEY_COLUMNS: &str =
    "k.id, k.host_app_id, k.host_key, k.environment::text, k.state, k.expires_at, k.last_used_at";

/// A credential expired by the identity worker and its authoritative tenant.
#[derive(QueryableByName)]
pub(crate) struct ExpiredHostKey {
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(embed)]
    pub key: HostKey,
}

/// In a fenced identity worker transaction, revoke a bounded batch past its grace period.
pub(crate) fn expire_rotating_keys(
    conn: &mut PgConnection,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<ExpiredHostKey>, RepositoryError> {
    Ok(diesel::sql_query(format!(
        "WITH due AS (
             SELECT k.id, h.tenant_id
               FROM mp_identity.host_app_key AS k
               JOIN mp_identity.host_app AS h ON h.id = k.host_app_id
              WHERE k.state = 'rotating' AND k.expires_at < $1
              ORDER BY k.expires_at, k.id
              LIMIT $2 FOR UPDATE OF k SKIP LOCKED
         )
         UPDATE mp_identity.host_app_key AS k SET state = 'revoked'
           FROM due WHERE due.id = k.id
         RETURNING due.tenant_id, {SCOPED_KEY_COLUMNS}"
    ))
    .bind::<Timestamptz, _>(now)
    .bind::<BigInt, _>(limit)
    .load(conn)?)
}

#[derive(QueryableByName)]
struct AdminId {
    #[diesel(sql_type = BigInt)]
    user_id: i64,
}

#[derive(QueryableByName)]
struct CurrentHostState {
    #[diesel(sql_type = Text)]
    state: String,
}

/// Bind a credential as its real SQL value while masking it in query instrumentation.
pub(super) struct RedactedBind<'a, T: ?Sized>(pub(super) &'a T);

impl<T: ?Sized> fmt::Debug for RedactedBind<'_, T> {
    /// Printed by Diesel's query formatter when instrumentation is enabled.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl<Sql, T: ToSql<Sql, Pg> + ?Sized> ToSql<Sql, Pg> for RedactedBind<'_, T> {
    /// Preserve the original parameter bytes on the PostgreSQL wire.
    fn to_sql<'b>(&'b self, output: &mut Output<'b, '_, Pg>) -> serialize::Result {
        self.0.to_sql(output)
    }
}

/// PostgreSQL implementation of the host app repository.
pub struct DieselHostAppRepository;

/// Insert a host, using PostgreSQL's UUID generator for callers that only supply a public ref.
fn persist_host(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    id: Option<Uuid>,
    data: &NewHostApp,
) -> Result<HostApp, RepositoryError> {
    let host = TenantTx::run(conn, tenant_id, |conn| {
        Ok(diesel::sql_query(format!(
                "INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms, bundle_ids, user_source)
                 VALUES (COALESCE($7, mp_platform.uuid_v7()), $1, $2, $3, $4, $5, $6) RETURNING {HOST_COLUMNS}"
            ))
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<Text, _>(&data.host_ref)
            .bind::<Text, _>(&data.name)
            .bind::<Array<Text>, _>(&data.platforms)
            .bind::<Jsonb, _>(&data.bundle_ids)
            .bind::<Text, _>(&data.user_source)
            .bind::<Nullable<SqlUuid>, _>(id)
            .get_result::<HostApp>(conn)?)
    })?;
    tracing::debug!(%tenant_id, host_app_id = %host.id, "host app created");
    Ok(host)
}

/// Current authority and usage metadata for a verified signing key.
#[derive(QueryableByName)]
pub(crate) struct HostSigningAuthority {
    #[diesel(sql_type = SqlUuid)]
    pub key_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub host_app_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    pub tenant_domain: String,
    #[diesel(sql_type = Text)]
    pub tenant_state: String,
    #[diesel(sql_type = Text)]
    pub host_state: String,
    #[diesel(sql_type = Text)]
    pub environment: String,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    pub last_used_at: Option<DateTime<Utc>>,
}

impl From<&HostSigningKey> for HostSigningAuthority {
    /// Projects authority while the caller retains the wrapped signing material.
    fn from(live: &HostSigningKey) -> Self {
        Self {
            key_id: live.key.id,
            host_app_id: live.key.host_app_id,
            tenant_id: live.tenant_id,
            tenant_domain: live.tenant_domain.clone(),
            tenant_state: live.tenant_state.clone(),
            host_state: live.host_state.clone(),
            environment: live.key.environment.clone(),
            last_used_at: live.key.last_used_at,
        }
    }
}

/// Check a cached identity and return current authority without transferring its KMS envelope.
#[cfg(feature = "redis-cache")]
pub(crate) fn confirm_signing_metadata(
    conn: &mut PgConnection,
    host_key: &str,
    now: DateTime<Utc>,
    hint: &HostSigningMetadata,
) -> Result<Option<HostSigningAuthority>, RepositoryError> {
    Ok(diesel::sql_query(
        "SELECT live.id AS key_id, live.host_app_id, live.tenant_id, live.tenant_domain,
                live.tenant_state, live.host_state, live.environment, live.last_used_at
            FROM mp_dist.lookup_host_signing_key($1, $2) AS live
             WHERE live.id = $3 AND live.tenant_id = $4 AND live.host_app_id = $5
               AND live.state = $6 AND live.environment = $7",
    )
    .bind::<Text, _>(RedactedBind(host_key))
    .bind::<Timestamptz, _>(now)
    .bind::<SqlUuid, _>(hint.key_id)
    .bind::<SqlUuid, _>(hint.tenant_id)
    .bind::<SqlUuid, _>(hint.host_app_id)
    .bind::<Text, _>(&hint.state)
    .bind::<Text, _>(&hint.environment)
    .get_result::<HostSigningAuthority>(conn)
    .optional()?)
}

/// Record key usage through the narrow tenant-scoped function used by distribution.
pub(crate) fn mark_host_signing_key_used(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    host_app_id: Uuid,
    key_id: Uuid,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    TenantTx::run(conn, tenant_id, |conn| {
        diesel::sql_query("SELECT mp_dist.mark_host_signing_key_used($1, $2, $3, $4)")
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .bind::<SqlUuid, _>(key_id)
            .bind::<Timestamptz, _>(now)
            .execute(conn)?;
        Ok(())
    })
}

impl HostAppRepository for DieselHostAppRepository {
    /// Persist a new host app under its authenticated tenant.
    fn create_host(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        data: &NewHostApp,
    ) -> Result<HostApp, RepositoryError> {
        persist_host(conn, tenant_id, None, data)
    }

    /// Persist a host whose public reference was derived from its generated UUID.
    fn create_host_with_id(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        id: Uuid,
        data: &NewHostApp,
    ) -> Result<HostApp, RepositoryError> {
        persist_host(conn, tenant_id, Some(id), data)
    }

    /// Look up a host by its external reference under the authenticated tenant.
    fn find_host(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_ref: &str,
    ) -> Result<Option<HostApp>, RepositoryError> {
        let host = TenantTx::run(conn, tenant_id, |conn| {
            Ok(diesel::sql_query(format!(
                "SELECT {HOST_COLUMNS} FROM mp_identity.host_app WHERE tenant_id = $1 AND host_ref = $2"
            ))
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<Text, _>(host_ref)
            .get_result::<HostApp>(conn)
            .optional()?)
        })?;
        tracing::debug!(%tenant_id, found = host.is_some(), "host app lookup finished");
        Ok(host)
    }

    /// Changes the scoped host state and queues R8 on suspension.
    fn set_suspended(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        suspended: bool,
    ) -> Result<bool, RepositoryError> {
        let state = if suspended { "suspended" } else { "active" };
        let changed = TenantTx::run(conn, tenant_id, |conn| {
            let current = diesel::sql_query(
                "SELECT state FROM mp_identity.host_app
                 WHERE tenant_id = $1 AND id = $2 AND state IN ('active', 'suspended')
                 FOR UPDATE",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .get_result::<CurrentHostState>(conn)
            .optional()?
            .ok_or_else(|| RepositoryError::NotFound("host app in tenant scope".into()))?;
            if current.state == state {
                return Ok(false);
            }
            diesel::sql_query(
                "UPDATE mp_identity.host_app SET state = $3, revision = revision + 1
                 WHERE tenant_id = $1 AND id = $2",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .bind::<Text, _>(state)
            .execute(conn)?;
            if suspended {
                diesel::sql_query("SELECT mp_identity.enqueue_host_suspension($1, $2)")
                    .bind::<SqlUuid, _>(tenant_id)
                    .bind::<SqlUuid, _>(host_app_id)
                    .execute(conn)?;
            }
            Ok(true)
        })?;
        tracing::debug!(%tenant_id, %host_app_id, state, changed, "host suspension resolved");
        Ok(changed)
    }

    /// Insert prepared key material for a host owned by the tenant.
    fn insert_key(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        data: &NewHostKey,
    ) -> Result<HostKey, RepositoryError> {
        let key = TenantTx::run(conn, tenant_id, |conn| {
            diesel::sql_query(
                "INSERT INTO mp_identity.host_app_key (host_app_id, host_key, secret_hash, sign_key_enc, environment, expires_at)
                 SELECT h.id, $3, $4, $5, $6::mp_platform.environment, $7
                   FROM mp_identity.host_app AS h WHERE h.tenant_id = $1 AND h.id = $2
                 RETURNING id, host_app_id, host_key, environment::text, state, expires_at, last_used_at",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .bind::<Text, _>(RedactedBind(&data.host_key))
            .bind::<Text, _>(RedactedBind(data.secret_hash.expose()))
            .bind::<Binary, _>(RedactedBind(data.sign_key_enc.expose()))
            .bind::<Text, _>(&data.environment)
            .bind::<Nullable<Timestamptz>, _>(data.expires_at)
            .get_result::<HostKey>(conn)
            .optional()?
            .ok_or_else(|| RepositoryError::NotFound("host app".into()))
        })?;
        tracing::debug!(%tenant_id, %host_app_id, key_id = %key.id, "host key stored");
        Ok(key)
    }

    /// Serialize changes to this host's keys through the existing host row.
    fn lock_host(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
    ) -> Result<(), RepositoryError> {
        diesel::sql_query(
            "SELECT id FROM mp_identity.host_app WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<SqlUuid, _>(host_app_id)
        .execute(conn)?;
        Ok(())
    }

    /// Read the active-key slot after the host lock when called from a write operation.
    fn key_slot(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        environment: &str,
    ) -> Result<Option<HostKeySlot>, RepositoryError> {
        Ok(diesel::sql_query(
            "SELECT t.state AS tenant_state, h.state AS host_state,
                    EXISTS (SELECT 1 FROM mp_identity.host_app_key AS k
                             WHERE k.host_app_id = h.id AND k.environment = $3::mp_platform.environment
                               AND k.state = 'active') AS has_active_key
              FROM mp_identity.host_app AS h
              JOIN public.tenants AS t ON t.id = h.tenant_id
             WHERE h.tenant_id = $1 AND h.id = $2",
        )
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<SqlUuid, _>(host_app_id)
        .bind::<Text, _>(environment)
        .get_result::<HostKeySlot>(conn)
        .optional()?)
    }

    /// Read one tenant-owned key's states without returning KMS material or the password verifier.
    fn key_target(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        key_id: Uuid,
    ) -> Result<Option<HostKeyTarget>, RepositoryError> {
        Ok(diesel::sql_query(format!(
            "SELECT {SCOPED_KEY_COLUMNS}, t.state AS tenant_state, h.state AS host_state
               FROM mp_identity.host_app_key AS k
               JOIN mp_identity.host_app AS h ON h.id = k.host_app_id
               JOIN public.tenants AS t ON t.id = h.tenant_id
              WHERE h.tenant_id = $1 AND k.id = $2"
        ))
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<SqlUuid, _>(key_id)
        .get_result::<HostKeyTarget>(conn)
        .optional()?)
    }

    /// Retire all former rotating keys in the specified environment and return their cache identities.
    fn retire_rotating_keys(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        environment: &str,
    ) -> Result<Vec<HostKey>, RepositoryError> {
        Ok(diesel::sql_query(format!(
            "UPDATE mp_identity.host_app_key AS k SET state = 'revoked'
               FROM mp_identity.host_app AS h
              WHERE h.tenant_id = $1 AND h.id = $2 AND k.host_app_id = h.id
                AND k.environment = $3::mp_platform.environment AND k.state = 'rotating'
              RETURNING {SCOPED_KEY_COLUMNS}"
        ))
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<SqlUuid, _>(host_app_id)
        .bind::<Text, _>(environment)
        .load(conn)?)
    }

    /// Persist the service's grace deadline for a currently active key.
    fn start_key_rotation(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        key_id: Uuid,
        expires_at: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let changed = diesel::sql_query(
            "UPDATE mp_identity.host_app_key AS k
                SET state = 'rotating', expires_at = $3
               FROM mp_identity.host_app AS h
              WHERE h.tenant_id = $1 AND k.host_app_id = h.id AND k.id = $2
                AND k.state = 'active'",
        )
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<SqlUuid, _>(key_id)
        .bind::<Timestamptz, _>(expires_at)
        .execute(conn)?;
        Ok(changed == 1)
    }

    /// Idempotently revoke an owned key regardless of its prior grace deadline.
    fn revoke_key(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        key_id: Uuid,
    ) -> Result<bool, RepositoryError> {
        let changed = diesel::sql_query(
            "UPDATE mp_identity.host_app_key AS k SET state = 'revoked'
               FROM mp_identity.host_app AS h
              WHERE h.tenant_id = $1 AND k.host_app_id = h.id AND k.id = $2
                AND k.state <> 'revoked'",
        )
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<SqlUuid, _>(key_id)
        .execute(conn)?;
        Ok(changed == 1)
    }

    /// List metadata for a host's keys.
    fn list_keys(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
    ) -> Result<Vec<HostKey>, RepositoryError> {
        let keys = TenantTx::run(conn, tenant_id, |conn| {
            Ok(diesel::sql_query(
                "SELECT k.id, k.host_app_id, k.host_key, k.environment::text, k.state, k.expires_at, k.last_used_at
                   FROM mp_identity.host_app_key AS k
                   JOIN mp_identity.host_app AS h ON h.id = k.host_app_id
                  WHERE h.tenant_id = $1 AND h.id = $2
                  ORDER BY k.created_at DESC, k.id DESC",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .load::<HostKey>(conn)?)
        })?;
        tracing::debug!(%tenant_id, %host_app_id, count = keys.len(), "host keys listed");
        Ok(keys)
    }

    /// Grant an administrator assignment to a tenant member.
    fn grant_admin(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        let added = TenantTx::run(conn, tenant_id, |conn| {
            Ok(diesel::sql_query(
                "INSERT INTO mp_identity.host_app_admin (host_app_id, user_id)
                 SELECT h.id, u.id
                   FROM mp_identity.host_app AS h
                   JOIN public.users AS u ON u.id = $3 AND u.tenant_id = h.tenant_id
                  WHERE h.tenant_id = $1 AND h.id = $2
                 ON CONFLICT (host_app_id, user_id) DO NOTHING",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .bind::<BigInt, _>(user_id)
            .execute(conn)?
                == 1)
        })?;
        tracing::debug!(%tenant_id, %host_app_id, added, "host admin grant finished");
        Ok(added)
    }

    /// Return the host's tenant-owned administrators.
    fn admin_ids(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
    ) -> Result<Vec<i64>, RepositoryError> {
        let admins = TenantTx::run(conn, tenant_id, |conn| {
            let rows = diesel::sql_query(
                "SELECT a.user_id
                   FROM mp_identity.host_app_admin AS a
                   JOIN mp_identity.host_app AS h ON h.id = a.host_app_id
                   JOIN public.users AS u ON u.id = a.user_id AND u.tenant_id = h.tenant_id
                  WHERE h.tenant_id = $1 AND h.id = $2 ORDER BY a.user_id",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .load::<AdminId>(conn)?;
            Ok(rows.into_iter().map(|row| row.user_id).collect::<Vec<_>>())
        })?;
        tracing::debug!(%tenant_id, %host_app_id, count = admins.len(), "host admins listed");
        Ok(admins)
    }

    /// Remove a tenant-scoped administrator assignment.
    fn revoke_admin(
        &self,
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        let removed = TenantTx::run(conn, tenant_id, |conn| {
            Ok(diesel::sql_query(
                "DELETE FROM mp_identity.host_app_admin AS a
                  USING mp_identity.host_app AS h
                  WHERE a.host_app_id = h.id AND h.tenant_id = $1 AND h.id = $2 AND a.user_id = $3",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .bind::<BigInt, _>(user_id)
            .execute(conn)?
                == 1)
        })?;
        tracing::debug!(%tenant_id, %host_app_id, removed, "host admin revoke finished");
        Ok(removed)
    }

    /// Resolve one eligible signing key with the distribution role.
    fn find_signing_key(
        &self,
        conn: &mut PgConnection,
        host_key: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<HostSigningKey>, RepositoryError> {
        let key = diesel::sql_query("SELECT * FROM mp_dist.lookup_host_signing_key($1, $2)")
            .bind::<Text, _>(RedactedBind(host_key))
            .bind::<Timestamptz, _>(now)
            .get_result::<HostSigningKey>(conn)
            .optional()?;
        tracing::debug!(found = key.is_some(), "host signing key lookup finished");
        Ok(key)
    }
}
