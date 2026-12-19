//! The versioned cloud Store for an OAuth-authorized application user.

use diesel::{
    sql_types::{BigInt, Bool, Jsonb, Text, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_contract::{
    OpenStoreSyncPullResponse, OpenStoreSyncPullResponseItems, OpenStoreSyncPushRequestItems,
    OpenStoreSyncPushResponse, OpenStoreSyncPushResponseApplied,
    OpenStoreSyncPushResponseConflicts,
};
use serde_json::Value;
use uuid::Uuid;

use crate::repository::RepositoryError;

pub(crate) const BATCH_LIMIT: usize = 100;
pub(crate) const SCOPE: &str = "store.sync";

/// Coordinates taken from the live user grant, within its tenant transaction.
#[derive(Clone, Copy)]
pub(crate) struct StoreScope {
    pub(crate) tenant: Uuid,
    pub(crate) app: Uuid,
    pub(crate) user: Uuid,
}

#[derive(QueryableByName)]
struct Entry {
    #[diesel(sql_type = Text)]
    key: String,
    #[diesel(sql_type = Jsonb)]
    value: Value,
    #[diesel(sql_type = BigInt)]
    version: i64,
    #[diesel(sql_type = Bool)]
    deleted: bool,
}

#[derive(QueryableByName)]
struct Version {
    #[diesel(sql_type = BigInt)]
    version: i64,
}

#[derive(QueryableByName)]
struct ScopeState {
    #[diesel(sql_type = Bool)]
    active: bool,
}

/// Checks that the scope still permits cloud Store use.
pub(crate) fn enabled(conn: &mut PgConnection) -> Result<bool, RepositoryError> {
    Ok(diesel::sql_query(
        "SELECT EXISTS(SELECT 1 FROM mp_auth.scope_catalog WHERE scope = $1 AND NOT deprecated) AS active",
    )
    .bind::<Text, _>(SCOPE)
    .get_result::<ScopeState>(conn)?
    .active)
}

impl StoreScope {
    /// Reads the latest visible rows and advances only as far as the last returned version.
    pub(crate) fn pull(
        self,
        conn: &mut PgConnection,
        since: i64,
    ) -> Result<OpenStoreSyncPullResponse, RepositoryError> {
        let mut entries = diesel::sql_query(
            "SELECT key, value, version, deleted FROM mp_file.store_kv
              WHERE tenant_id = $1 AND miniapp_id = $2 AND user_id = $3 AND version > $4
              ORDER BY version LIMIT $5",
        )
        .bind::<SqlUuid, _>(self.tenant)
        .bind::<SqlUuid, _>(self.app)
        .bind::<SqlUuid, _>(self.user)
        .bind::<BigInt, _>(since)
        .bind::<BigInt, _>((BATCH_LIMIT + 1) as i64)
        .load::<Entry>(conn)?;
        let has_more = entries.len() > BATCH_LIMIT;
        entries.truncate(BATCH_LIMIT);
        let next_since = entries.last().map_or(since, |entry| entry.version);
        tracing::debug!(app_id = %self.app, since, next_since, rows = entries.len(), has_more, "Open Store page read");
        Ok(OpenStoreSyncPullResponse {
            has_more,
            next_since,
            items: entries
                .into_iter()
                .map(|entry| OpenStoreSyncPullResponseItems {
                    key: entry.key,
                    value: entry.value,
                    version: entry.version,
                    deleted: entry.deleted,
                })
                .collect(),
        })
    }

    /// Serializes writes within this Store so version order is also commit order.
    pub(crate) fn push(
        self,
        conn: &mut PgConnection,
        items: Vec<OpenStoreSyncPushRequestItems>,
    ) -> Result<OpenStoreSyncPushResponse, RepositoryError> {
        diesel::sql_query(
            "SELECT pg_advisory_xact_lock(hashtextextended(jsonb_build_array(
            'mp_file.store_kv'::text, $1::uuid, $2::uuid, $3::uuid)::text, 0))",
        )
        .bind::<SqlUuid, _>(self.tenant)
        .bind::<SqlUuid, _>(self.app)
        .bind::<SqlUuid, _>(self.user)
        .execute(conn)?;

        let mut applied = Vec::new();
        let mut conflicts = Vec::new();
        let submitted = items.len();
        for item in items {
            match self.apply(conn, &item)? {
                Some(version) => applied.push(OpenStoreSyncPushResponseApplied {
                    key: item.key,
                    version,
                }),
                None => {
                    let current = self.current(conn, &item.key)?;
                    let (server_version, server_value) =
                        current.map_or((0, Value::Null), |entry| (entry.version, entry.value));
                    conflicts.push(OpenStoreSyncPushResponseConflicts {
                        key: item.key,
                        server_version,
                        server_value,
                    });
                }
            }
        }
        tracing::debug!(app_id = %self.app, submitted, applied = applied.len(), conflicts = conflicts.len(), "Open Store batch evaluated");
        Ok(OpenStoreSyncPushResponse { applied, conflicts })
    }

    /// Applies only a create at version zero or an update against the current version.
    fn apply(
        self,
        conn: &mut PgConnection,
        item: &OpenStoreSyncPushRequestItems,
    ) -> Result<Option<i64>, RepositoryError> {
        let statement = if item.base_version == 0 {
            "INSERT INTO mp_file.store_kv (tenant_id, miniapp_id, user_id, key, value, version, deleted)
            SELECT $1, $2, $3, $4, $5::jsonb, nextval('mp_file.store_kv_version_seq'), $5::jsonb = 'null'::jsonb
             WHERE $6::bigint = 0
            ON CONFLICT (tenant_id, miniapp_id, user_id, key) DO NOTHING RETURNING version"
        } else {
            "UPDATE mp_file.store_kv SET value = $5::jsonb, version = nextval('mp_file.store_kv_version_seq'),
                deleted = $5::jsonb = 'null'::jsonb
              WHERE tenant_id = $1 AND miniapp_id = $2 AND user_id = $3 AND key = $4 AND version = $6
              RETURNING version"
        };
        Ok(diesel::sql_query(statement)
            .bind::<SqlUuid, _>(self.tenant)
            .bind::<SqlUuid, _>(self.app)
            .bind::<SqlUuid, _>(self.user)
            .bind::<Text, _>(&item.key)
            .bind::<Jsonb, _>(&item.value)
            .bind::<BigInt, _>(item.base_version)
            .get_result::<Version>(conn)
            .optional()?
            .map(|row| row.version))
    }

    /// Returns the scoped row that caused an optimistic conflict, including a tombstone.
    fn current(self, conn: &mut PgConnection, key: &str) -> Result<Option<Entry>, RepositoryError> {
        Ok(diesel::sql_query(
            "SELECT key, value, version, deleted FROM mp_file.store_kv
            WHERE tenant_id = $1 AND miniapp_id = $2 AND user_id = $3 AND key = $4",
        )
        .bind::<SqlUuid, _>(self.tenant)
        .bind::<SqlUuid, _>(self.app)
        .bind::<SqlUuid, _>(self.user)
        .bind::<Text, _>(key)
        .get_result::<Entry>(conn)
        .optional()?)
    }
}
