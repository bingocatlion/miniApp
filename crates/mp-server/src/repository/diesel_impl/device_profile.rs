//! Native SQL persistence for server-scoped device profile metadata.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use uuid::Uuid;

use super::TenantTx;
use crate::db::{DbConnection, DbPool};
use crate::repository::{
    DeviceProfileEntity, DeviceProfileRepository, DeviceProfileScope, NewDeviceProfileEntity,
    RepositoryError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceProfileSqlDialect {
    Postgres,
    MySql,
    Sqlite,
}

/// SQL-backed profile repository. It is independent from push-token and admin
/// device tables and only accepts the complete server-issued scope.
pub struct DieselDeviceProfileRepository {
    pool: DbPool,
    dialect: DeviceProfileSqlDialect,
}

impl DieselDeviceProfileRepository {
    /// Construct a PostgreSQL repository.
    pub fn new(pool: DbPool) -> Self {
        Self::new_with_dialect(pool, DeviceProfileSqlDialect::Postgres)
    }

    /// Construct a MySQL repository.
    pub fn new_mysql(pool: DbPool) -> Self {
        Self::new_with_dialect(pool, DeviceProfileSqlDialect::MySql)
    }

    /// Construct a SQLite repository.
    pub fn new_sqlite(pool: DbPool) -> Self {
        Self::new_with_dialect(pool, DeviceProfileSqlDialect::Sqlite)
    }

    fn new_with_dialect(pool: DbPool, dialect: DeviceProfileSqlDialect) -> Self {
        Self { pool, dialect }
    }
}

#[async_trait]
impl DeviceProfileRepository for DieselDeviceProfileRepository {
    /// Writes and reads back one version within the caller's server-issued scope.
    async fn upsert(
        &self,
        profile: NewDeviceProfileEntity,
    ) -> Result<DeviceProfileEntity, RepositoryError> {
        profile.validate().map_err(RepositoryError::Validation)?;
        let scope = profile.scope.clone();
        let capabilities = serde_json::to_string(&profile.capabilities)?;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            tracing::debug!(app_id = scope.app_id, "writing scoped device profile");
            with_profile_scope(&mut connection, dialect, scope.tenant_id, |connection| {
                diesel::sql_query(upsert_sql(dialect))
                    .bind::<Text, _>(scope.tenant_id.to_string())
                    .bind::<BigInt, _>(scope.app_id)
                    .bind::<BigInt, _>(scope.user_id)
                    .bind::<BigInt, _>(scope.device_id)
                    .bind::<Text, _>(profile.platform)
                    .bind::<Text, _>(profile.device_model)
                    .bind::<Text, _>(profile.system_version)
                    .bind::<Text, _>(profile.app_version)
                    .bind::<Text, _>(profile.locale)
                    .bind::<Text, _>(capabilities)
                    .execute(connection)?;
                load_exact(connection, dialect, &scope)?.ok_or_else(|| {
                    RepositoryError::NotFound("device profile was not found after upsert".into())
                })
            })
            .inspect(|record| {
                tracing::debug!(
                    app_id = scope.app_id,
                    version = record.version,
                    "device profile written"
                );
            })
        })
        .await
        .map_err(join_error)?
    }

    /// Reads one device profile inside its server-issued scope.
    async fn find_exact(
        &self,
        scope: &DeviceProfileScope,
    ) -> Result<Option<DeviceProfileEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        let scope = scope.clone();
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            with_profile_scope(&mut connection, dialect, scope.tenant_id, |connection| {
                load_exact(connection, dialect, &scope)
            })
            .inspect(|record| {
                tracing::debug!(
                    app_id = scope.app_id,
                    found = record.is_some(),
                    "scoped device profile lookup"
                );
            })
        })
        .await
        .map_err(join_error)?
    }
}

/// Keeps PostgreSQL RLS pinned for the whole operation and other dialects on one transaction.
fn with_profile_scope<T>(
    connection: &mut DbConnection,
    dialect: DeviceProfileSqlDialect,
    tenant_id: Uuid,
    operation: impl FnOnce(&mut DbConnection) -> Result<T, RepositoryError>,
) -> Result<T, RepositoryError> {
    match dialect {
        DeviceProfileSqlDialect::Postgres => TenantTx::run(connection, tenant_id, operation),
        _ => connection.transaction(operation),
    }
}

#[derive(Debug, diesel::QueryableByName)]
struct DeviceProfileRow {
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = Text)]
    platform: String,
    #[diesel(sql_type = Text)]
    device_model: String,
    #[diesel(sql_type = Text)]
    system_version: String,
    #[diesel(sql_type = Text)]
    app_version: String,
    #[diesel(sql_type = Text)]
    locale: String,
    #[diesel(sql_type = Text)]
    capabilities: String,
    #[diesel(sql_type = Text)]
    created_at: String,
    #[diesel(sql_type = Text)]
    last_seen_at: String,
    #[diesel(sql_type = BigInt)]
    version: i64,
}

/// Returns the native upsert for the selected SQL dialect.
fn upsert_sql(dialect: DeviceProfileSqlDialect) -> &'static str {
    match dialect {
        DeviceProfileSqlDialect::Postgres => {
            "INSERT INTO ab_im.device_profile_records AS existing
                 (tenant_id, app_id, user_id, device_id, platform, device_model, system_version,
                  app_version, locale, capabilities)
             VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, $9, $10)
             ON CONFLICT (tenant_id, app_id, user_id, device_id) DO UPDATE
               SET platform = EXCLUDED.platform, device_model = EXCLUDED.device_model,
                   system_version = EXCLUDED.system_version, app_version = EXCLUDED.app_version,
                   locale = EXCLUDED.locale, capabilities = EXCLUDED.capabilities,
                   last_seen_at = CURRENT_TIMESTAMP, version = existing.version + 1"
        }
        DeviceProfileSqlDialect::MySql => {
            "INSERT INTO device_profile_records (tenant_id, app_id, user_id, device_id, platform, device_model, system_version, app_version, locale, capabilities) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE platform = VALUES(platform), device_model = VALUES(device_model), system_version = VALUES(system_version), app_version = VALUES(app_version), locale = VALUES(locale), capabilities = VALUES(capabilities), last_seen_at = CURRENT_TIMESTAMP(6), version = version + 1"
        }
        DeviceProfileSqlDialect::Sqlite => {
            "INSERT INTO device_profile_records (tenant_id, app_id, user_id, device_id, platform, device_model, system_version, app_version, locale, capabilities) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(tenant_id, app_id, user_id, device_id) DO UPDATE SET platform = excluded.platform, device_model = excluded.device_model, system_version = excluded.system_version, app_version = excluded.app_version, locale = excluded.locale, capabilities = excluded.capabilities, last_seen_at = CURRENT_TIMESTAMP, version = device_profile_records.version + 1"
        }
    }
}

fn load_exact(
    connection: &mut crate::db::DbConnection,
    dialect: DeviceProfileSqlDialect,
    scope: &DeviceProfileScope,
) -> Result<Option<DeviceProfileEntity>, RepositoryError> {
    let sql = format!(
        "{} WHERE tenant_id = {} AND app_id = {} AND user_id = {} AND device_id = {}",
        select_sql(dialect),
        tenant_placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
        placeholder(dialect, 4),
    );
    diesel::sql_query(sql)
        .bind::<Text, _>(scope.tenant_id.to_string())
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .get_result::<DeviceProfileRow>(connection)
        .optional()?
        .map(row_to_entity)
        .transpose()
}

/// Projects profile fields in the same format across SQL dialects.
fn select_sql(dialect: DeviceProfileSqlDialect) -> &'static str {
    match dialect {
        DeviceProfileSqlDialect::Postgres => "SELECT tenant_id::text AS tenant_id, app_id, user_id, device_id, platform, device_model, system_version, app_version, locale, capabilities, to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, to_char(last_seen_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS last_seen_at, version FROM ab_im.device_profile_records",
        DeviceProfileSqlDialect::MySql => "SELECT tenant_id, app_id, user_id, device_id, platform, device_model, system_version, app_version, locale, capabilities, CAST(created_at AS CHAR) AS created_at, CAST(last_seen_at AS CHAR) AS last_seen_at, version FROM device_profile_records",
        DeviceProfileSqlDialect::Sqlite => "SELECT tenant_id, app_id, user_id, device_id, platform, device_model, system_version, app_version, locale, capabilities, created_at, last_seen_at, version FROM device_profile_records",
    }
}

fn placeholder(dialect: DeviceProfileSqlDialect, position: usize) -> String {
    match dialect {
        DeviceProfileSqlDialect::Postgres => format!("${position}"),
        DeviceProfileSqlDialect::MySql | DeviceProfileSqlDialect::Sqlite => "?".into(),
    }
}

fn tenant_placeholder(dialect: DeviceProfileSqlDialect, position: usize) -> String {
    match dialect {
        DeviceProfileSqlDialect::Postgres => format!("${position}::uuid"),
        DeviceProfileSqlDialect::MySql | DeviceProfileSqlDialect::Sqlite => "?".into(),
    }
}

fn row_to_entity(row: DeviceProfileRow) -> Result<DeviceProfileEntity, RepositoryError> {
    let scope = DeviceProfileScope {
        tenant_id: row
            .tenant_id
            .parse::<Uuid>()
            .map_err(|error| RepositoryError::Serialization(error.to_string()))?,
        app_id: row.app_id,
        user_id: row.user_id,
        device_id: row.device_id,
    };
    scope.validate().map_err(RepositoryError::Serialization)?;
    Ok(DeviceProfileEntity {
        scope,
        platform: row.platform,
        device_model: row.device_model,
        system_version: row.system_version,
        app_version: row.app_version,
        locale: row.locale,
        capabilities: serde_json::from_str(&row.capabilities)?,
        created_at: parse_time(&row.created_at)?,
        last_seen_at: parse_time(&row.last_seen_at)?,
        version: row.version,
    })
}

fn parse_time(value: &str) -> Result<DateTime<Utc>, RepositoryError> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f")
                .map(|time| time.and_utc())
        })
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
                .map(|time| time.and_utc())
        })
        .map_err(|error| RepositoryError::Serialization(error.to_string()))
}

fn join_error(error: tokio::task::JoinError) -> RepositoryError {
    RepositoryError::Internal(error.to_string())
}
