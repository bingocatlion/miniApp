//! Diesel tenant app mapping repository.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text, Uuid as SqlUuid};
use uuid::Uuid;

use super::tenant_tx::resolve_app_tenant;
use super::TenantTx;
use crate::db::DbPool;
use crate::repository::{
    log_tenant_app_mapping_repository_slow_operation,
    tenant_app_mapping_repository_slow_query_threshold, PagedResult, Pagination, RepositoryError,
    TenantAppMappingEntity, TenantAppMappingFilter, TenantAppMappingRepository,
};

#[derive(QueryableByName)]
struct HostForIm {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
}

#[derive(QueryableByName)]
struct HostProtocolApp {
    #[diesel(sql_type = BigInt)]
    app_id: i64,
}

/// Returns or creates the active host's protocol app binding for this environment.
pub fn enable_host_im(
    conn: &mut PgConnection,
    host_ref: &str,
    environment: &str,
) -> Result<i64, RepositoryError> {
    if !matches!(environment, "sandbox" | "production") {
        return Err(RepositoryError::Validation(
            "invalid host environment".into(),
        ));
    }
    tracing::debug!(host_ref, environment, "enabling host IM");
    conn.transaction(|tx| {
        TenantTx::enter_worker_role(tx, "identity")?;
        // Serialize CLI and seed enrollment for this host, and hold the active row until commit.
        let host = diesel::sql_query(
            "SELECT id, tenant_id FROM mp_identity.host_app
             WHERE host_ref = $1 AND state = 'active' FOR NO KEY UPDATE",
        )
        .bind::<Text, _>(host_ref)
        .get_result::<HostForIm>(tx)
        .optional()?
        .ok_or_else(|| RepositoryError::NotFound("active host app was not found".into()))?;
        tx.batch_execute("SET LOCAL ROLE ab_im_app")?;
        TenantTx::run(tx, host.tenant_id, |db| {
            let existing = diesel::sql_query(
                "SELECT app_id FROM ab_im.tenant_app_id_mappings
                 WHERE tenant_id = $1 AND ab_app_id = $2 AND environment = $3::mp_platform.environment",
            )
            .bind::<SqlUuid, _>(host.tenant_id)
            .bind::<SqlUuid, _>(host.id)
            .bind::<Text, _>(environment)
            .get_result::<HostProtocolApp>(db)
            .optional()?;
            if let Some(existing) = existing {
                if existing.app_id <= 0 {
                    return Err(RepositoryError::Validation("invalid existing IM app ID".into()));
                }
                tracing::debug!(host_ref, environment, app_id = existing.app_id, "reused host IM binding");
                return Ok(existing.app_id);
            }

            loop {
                let allocated = diesel::sql_query(
                    "INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
                     VALUES ($1, nextval('ab_im.host_app_protocol_id_seq'), $2, $3::mp_platform.environment)
                     ON CONFLICT (app_id) DO NOTHING
                     RETURNING app_id",
                )
                .bind::<SqlUuid, _>(host.tenant_id)
                .bind::<SqlUuid, _>(host.id)
                .bind::<Text, _>(environment)
                .get_result::<HostProtocolApp>(db)
                .optional()?;
                if let Some(allocated) = allocated {
                    tracing::info!(host_ref, environment, app_id = allocated.app_id, "enabled host IM");
                    return Ok(allocated.app_id);
                }
            }
        })
    })
}

#[derive(Debug, diesel::QueryableByName)]
struct TenantAppMappingSqlRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    tenant_id: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    tenant_name: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    tenant_domain: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    tenant_status: Option<String>,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    app_id: i64,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    label: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Text)]
    created_at: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    updated_at: String,
}

/// Diesel-backed tenant app mapping repository.
pub struct DieselTenantAppMappingRepository {
    pool: DbPool,
}

impl DieselTenantAppMappingRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_tenant_app_mapping_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            tenant_app_mapping_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl TenantAppMappingRepository for DieselTenantAppMappingRepository {
    async fn list(
        &self,
        filter: TenantAppMappingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<TenantAppMappingEntity>, RepositoryError> {
        self.observe_slow_query("tenant_app_mapping_repository.diesel.list", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let query = "SELECT CAST(m.tenant_id AS TEXT) AS tenant_id,\
                    t.name AS tenant_name,\
                    t.domain AS tenant_domain,\
                    t.status AS tenant_status,\
                    m.app_id AS app_id,\
                    m.label AS label,\
                    CAST(m.created_at AS TEXT) AS created_at,\
                    CAST(m.updated_at AS TEXT) AS updated_at \
                 FROM tenant_app_id_mappings m \
                 INNER JOIN tenants t ON t.id = m.tenant_id \
                 ORDER BY m.updated_at DESC";
                let rows = diesel::sql_query(query).load::<TenantAppMappingSqlRow>(&mut conn)?;

                let mut items = rows
                    .into_iter()
                    .map(row_to_entity)
                    .collect::<Result<Vec<_>, _>>()?;
                apply_mapping_filter(&mut items, filter);
                let total = items.len() as i64;
                let items = items
                    .into_iter()
                    .skip(pagination.offset() as usize)
                    .take(pagination.page_size as usize)
                    .collect::<Vec<_>>();

                Ok(PagedResult::new(items, total, &pagination))
            })
            .await
            .map_err(|err| RepositoryError::Internal(err.to_string()))?
        })
        .await
    }

    /// Resolves the app through the existing narrow lookup granted to the IM application role.
    async fn is_bound_to_tenant(
        &self,
        tenant_id: Uuid,
        app_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "tenant_app_mapping_repository.diesel.is_bound_to_tenant",
            async {
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    Ok(resolve_app_tenant(&mut conn, app_id)? == Some(tenant_id))
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn upsert(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        label: Option<String>,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query("tenant_app_mapping_repository.diesel.upsert", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                upsert_tenant_app_mapping(&mut conn, tenant_id, app_id, label)?;
                Ok(())
            })
            .await
            .map_err(|err| RepositoryError::Internal(err.to_string()))?
        })
        .await
    }

    async fn delete(&self, tenant_id: Uuid, app_id: i64) -> Result<usize, RepositoryError> {
        self.observe_slow_query("tenant_app_mapping_repository.diesel.delete", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                use crate::schema::tenant_app_id_mappings;

                let mut conn = pool.get()?;
                let affected = diesel::delete(
                    tenant_app_id_mappings::table
                        .filter(
                            tenant_app_id_mappings::tenant_id
                                .eq(crate::db_types::as_db_uuid(tenant_id)),
                        )
                        .filter(tenant_app_id_mappings::app_id.eq(app_id)),
                )
                .execute(&mut conn)?;
                Ok(affected)
            })
            .await
            .map_err(|err| RepositoryError::Internal(err.to_string()))?
        })
        .await
    }

    async fn list_negative_app_ids(&self) -> Result<Vec<i64>, RepositoryError> {
        self.observe_slow_query(
            "tenant_app_mapping_repository.diesel.list_negative_app_ids",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    use crate::schema::tenant_app_id_mappings;

                    let mut conn = pool.get()?;
                    let app_ids = tenant_app_id_mappings::table
                        .select(tenant_app_id_mappings::app_id)
                        .filter(tenant_app_id_mappings::app_id.lt(0))
                        .load::<i64>(&mut conn)?;
                    Ok(dedupe_nonzero_app_ids(app_ids))
                })
                .await
                .map_err(|err| RepositoryError::Internal(err.to_string()))?
            },
        )
        .await
    }
}

pub(crate) fn apply_mapping_filter(
    items: &mut Vec<TenantAppMappingEntity>,
    filter: TenantAppMappingFilter,
) {
    if let Some(tenant_id) = filter.tenant_id {
        items.retain(|item| item.tenant_id == tenant_id);
    }
    if let Some(app_id) = filter.app_id {
        items.retain(|item| item.app_id == app_id);
    }
    if let Some(search) = filter.search {
        let keyword = search.to_ascii_lowercase();
        items.retain(|item| {
            item.tenant_name.to_ascii_lowercase().contains(&keyword)
                || item.tenant_domain.to_ascii_lowercase().contains(&keyword)
                || item
                    .label
                    .as_deref()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .contains(&keyword)
        });
    }
}

pub(crate) fn dedupe_nonzero_app_ids<I>(app_ids: I) -> Vec<i64>
where
    I: IntoIterator<Item = i64>,
{
    app_ids.into_iter().fold(Vec::new(), |mut ids, app_id| {
        if app_id != 0 && !ids.contains(&app_id) {
            ids.push(app_id);
        }
        ids
    })
}

pub(crate) fn parse_mapping_time(value: &str) -> Result<DateTime<Utc>, RepositoryError> {
    if let Ok(parsed) = DateTime::parse_from_rfc3339(value) {
        return Ok(parsed.with_timezone(&Utc));
    }
    if let Ok(parsed) = DateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f%#z") {
        return Ok(parsed.with_timezone(&Utc));
    }
    if let Ok(parsed) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f") {
        return Ok(DateTime::from_naive_utc_and_offset(parsed, Utc));
    }
    let parsed =
        chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").map_err(|err| {
            RepositoryError::Serialization(format!("invalid tenant app mapping time: {err}"))
        })?;
    Ok(DateTime::from_naive_utc_and_offset(parsed, Utc))
}

fn row_to_entity(row: TenantAppMappingSqlRow) -> Result<TenantAppMappingEntity, RepositoryError> {
    Ok(TenantAppMappingEntity {
        tenant_id: Uuid::parse_str(&row.tenant_id)
            .map_err(|err| RepositoryError::Serialization(err.to_string()))?,
        tenant_name: row.tenant_name,
        tenant_domain: row.tenant_domain,
        tenant_status: row.tenant_status.unwrap_or_else(|| "active".to_string()),
        app_id: row.app_id,
        label: row.label,
        created_at: parse_mapping_time(&row.created_at)?,
        updated_at: parse_mapping_time(&row.updated_at)?,
    })
}

/// Interim mp-platform app id of a protocol app_id registered without a Core provisioning event (S4-C03).
/// Same derivation as SQL `ab_im.legacy_ab_app_id(tenant, app)`: first 16 bytes of
/// sha256("ab-im-legacy-app:<tenant>:<app_id>").
pub fn legacy_ab_app_id(tenant_id: Uuid, app_id: i64) -> Uuid {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("ab-im-legacy-app:{tenant_id}:{app_id}").as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    Uuid::from_bytes(bytes)
}

fn upsert_tenant_app_mapping(
    conn: &mut crate::db::DbConnection,
    tenant_id: Uuid,
    app_id: i64,
    label: Option<String>,
) -> Result<(), RepositoryError> {
    use diesel::sql_types::{BigInt, Nullable, Text};

    #[cfg(feature = "diesel-backend")]
    {
        // S4-C03: every app_id is bound to one mp-platform app + environment. Admin/seed upserts predate Core app
        // provisioning events, so a new row gets the interim deterministic binding (legacy_ab_app_id, production);
        // an existing binding is never rewritten by a label update.
        diesel::sql_query(
            "INSERT INTO tenant_app_id_mappings (tenant_id, app_id, label, created_at, updated_at, ab_app_id /* ab_im column */, environment) \
             VALUES ($1, $2, $3, NOW(), NOW(), $4, 'production') \
             ON CONFLICT (tenant_id, app_id) DO UPDATE SET label = EXCLUDED.label, updated_at = NOW()",
        )
        .bind::<diesel::sql_types::Uuid, _>(tenant_id)
        .bind::<BigInt, _>(app_id)
        .bind::<Nullable<Text>, _>(label)
        .bind::<diesel::sql_types::Uuid, _>(legacy_ab_app_id(tenant_id, app_id))
        .execute(conn)?;
        return Ok(());
    }

    #[allow(unreachable_code)]
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_mapping_time;

    #[test]
    fn parse_mapping_time_accepts_postgres_timestamptz_text_offsets() {
        for value in [
            "2026-07-25 15:38:03.487774+00",
            "2026-07-25 15:38:03.487774+00:00",
        ] {
            let parsed = parse_mapping_time(value).unwrap_or_else(|err| {
                panic!("must parse PostgreSQL TIMESTAMPTZ text {value}: {err}")
            });
            assert_eq!(parsed.timestamp(), 1_784_993_883);
            assert_eq!(parsed.timestamp_subsec_micros(), 487_774);
        }
    }

    #[test]
    fn parse_mapping_time_accepts_mysql_datetime_fractional_seconds() {
        let parsed = parse_mapping_time("2026-07-25 15:38:03.487774")
            .expect("must parse MySQL DATETIME(6) text");
        assert_eq!(parsed.timestamp(), 1_784_993_883);
        assert_eq!(parsed.timestamp_subsec_micros(), 487_774);
    }
}
