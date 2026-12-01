//! Native PostgreSQL storage for the device-token endpoint aggregate.

use chrono::{DateTime, SubsecRound, Utc};
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::{Array, BigInt, Binary, Bool, Integer, Nullable, Text, Uuid as SqlUuid};
use std::collections::BTreeSet;
use std::time::Duration;
use uuid::Uuid;

use super::endpoint_contract::{
    DeviceTokenEndpoint, DeviceTokenEndpointKey, DeviceTokenEndpointKeyVersionScope,
    DeviceTokenEndpointOutboxEntity, DeviceTokenEndpointOutboxKind,
    DeviceTokenEndpointOutboxStatus, DeviceTokenEndpointOwnerScope, DeviceTokenKeyRetirementAudit,
    DeviceTokenKeyRetirementFreeze, DeviceTokenOwnerRelation, EndpointStoreError,
    ReencryptDeviceTokenEndpoint, RegisterDeviceTokenEndpoint,
};

type PgPool = Pool<ConnectionManager<PgConnection>>;

impl From<diesel::result::Error> for EndpointStoreError {
    fn from(err: diesel::result::Error) -> Self {
        match err {
            diesel::result::Error::NotFound => {
                EndpointStoreError::NotFound("Record not found".to_string())
            }
            diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::UniqueViolation,
                info,
            ) => EndpointStoreError::AlreadyExists(info.message().to_string()),
            _ => EndpointStoreError::Query(err.to_string()),
        }
    }
}

impl From<diesel::r2d2::PoolError> for EndpointStoreError {
    fn from(err: diesel::r2d2::PoolError) -> Self {
        EndpointStoreError::Connection(err.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceTokenEndpointSqlDialect {
    Postgres,
    MySql,
    Sqlite,
}

/// SQL-native persistence for the public device-token endpoint aggregate.
pub struct PostgresDeviceTokenEndpoints {
    pool: PgPool,
    dialect: DeviceTokenEndpointSqlDialect,
    outbox_hosts: Option<Vec<(Uuid, i64)>>,
}

impl PostgresDeviceTokenEndpoints {
    /// Construct a repository backed by PostgreSQL.
    pub fn new(pool: PgPool) -> Self {
        Self::new_with_dialect(pool, DeviceTokenEndpointSqlDialect::Postgres)
    }

    fn new_with_dialect(pool: PgPool, dialect: DeviceTokenEndpointSqlDialect) -> Self {
        Self {
            pool,
            dialect,
            outbox_hosts: None,
        }
    }

    /// Limits outbox leases to the tenant/app pairs served by this gateway.
    pub fn with_outbox_hosts(mut self, hosts: Vec<(Uuid, i64)>) -> Self {
        self.outbox_hosts = Some(hosts);
        self
    }
}

impl PostgresDeviceTokenEndpoints {
    /// Registers an endpoint and its versioned mutation intent.
    pub async fn register(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
        request.validate().map_err(EndpointStoreError::Validation)?;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            transaction(&mut connection, dialect, |connection| {
                acquire_endpoint_lock(connection, dialect, &request.key)?;
                ensure_new_key_versions_are_writable(
                    connection,
                    dialect,
                    &request.key,
                    request.token_key_version,
                    request.secret_key_version,
                )?;
                let existing = load_endpoint(connection, dialect, &request.key)?;
                persist_registration(connection, dialect, request, existing, 1)
            })
        })
        .await
        .map_err(join_error)?
    }

    /// Applies same-device rotation under the authenticated application's tenant transaction.
    pub async fn register_for_device(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
        if self.dialect != DeviceTokenEndpointSqlDialect::Postgres {
            return Err(EndpointStoreError::Configuration(
                "atomic device-token replacement is unavailable for this database backend".into(),
            ));
        }
        request.validate().map_err(EndpointStoreError::Validation)?;
        if request
            .owner_snapshot
            .iter()
            .any(|owner| owner.device_id != request.caller.device_id)
        {
            return Err(EndpointStoreError::Validation(
                "device-token owner device mismatch".into(),
            ));
        }
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, DeviceTokenEndpointSqlDialect::Postgres)?;
            crate::tenancy::run_for_app(
                &mut connection,
                request.key.app_id,
                |app_id| {
                    EndpointStoreError::Validation(format!(
                        "app_id {app_id} is not bound to a tenant"
                    ))
                },
                |tx, tenant_id| {
                    if request.key.tenant_id != tenant_id {
                        return Err(EndpointStoreError::Validation(
                            "device-token app scope mismatch".into(),
                        ));
                    }
                    register_device_slot(tx, request)
                },
            )
        })
        .await
        .map_err(join_error)?
    }

    /// Replaces stored endpoint material with matching endpoint and key versions.
    pub async fn reencrypt(
        &self,
        request: ReencryptDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
        request.validate().map_err(EndpointStoreError::Validation)?;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            transaction(&mut connection, dialect, |connection| {
                acquire_endpoint_lock(connection, dialect, &request.key)?;
                ensure_new_key_versions_are_writable(
                    connection,
                    dialect,
                    &request.key,
                    request.token_key_version,
                    request.secret_key_version,
                )?;
                let current =
                    load_endpoint(connection, dialect, &request.key)?.ok_or_else(|| {
                        EndpointStoreError::NotFound("device-token endpoint was not found".into())
                    })?;
                if current.version != request.expected_version
                    || current.token_key_version != request.expected_token_key_version
                    || current.secret_key_version != request.expected_secret_key_version
                {
                    return Err(EndpointStoreError::Validation(
                        "endpoint or material version conflict".into(),
                    ));
                }
                let version = current.version.checked_add(1).ok_or_else(|| {
                    EndpointStoreError::Internal("endpoint version overflow".into())
                })?;
                let now = endpoint_write_time(Utc::now());
                let affected = diesel::sql_query(update_endpoint_material_sql(dialect))
                    .bind::<Binary, _>(&request.encrypted_token)
                    .bind::<BigInt, _>(i64::from(request.token_key_version))
                    .bind::<Nullable<Binary>, _>(request.encrypted_secret.as_deref())
                    .bind::<Nullable<BigInt>, _>(request.secret_key_version.map(i64::from))
                    .bind::<BigInt, _>(version as i64)
                    .bind::<Text, _>(now.to_rfc3339())
                    .bind::<Text, _>(request.key.tenant_id.to_string())
                    .bind::<BigInt, _>(request.key.app_id)
                    .bind::<Integer, _>(request.key.token_type)
                    .bind::<Bool, _>(request.key.app_sandbox)
                    .bind::<Text, _>(&request.key.token_hash)
                    .bind::<BigInt, _>(current.version as i64)
                    .execute(connection)?;
                if affected != 1 {
                    return Err(EndpointStoreError::Validation(
                        "endpoint or material version conflict".into(),
                    ));
                }
                insert_outbox(
                    connection,
                    dialect,
                    &request.key,
                    version,
                    DeviceTokenEndpointOutboxKind::Reencrypted,
                    now,
                )?;
                Ok(DeviceTokenEndpoint {
                    key: request.key,
                    encrypted_token: request.encrypted_token,
                    token_key_version: request.token_key_version,
                    encrypted_secret: request.encrypted_secret,
                    secret_key_version: request.secret_key_version,
                    no_muted: current.no_muted,
                    owner_snapshot: current.owner_snapshot,
                    version,
                    created_at: current.created_at,
                    updated_at: now,
                })
            })
        })
        .await
        .map_err(join_error)?
    }

    /// Removes the caller relation if the owner snapshot and endpoint version still match.
    pub async fn unregister(
        &self,
        key: &DeviceTokenEndpointKey,
        caller: DeviceTokenOwnerRelation,
        owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
        expected_version: Option<u64>,
    ) -> Result<bool, EndpointStoreError> {
        key.validate().map_err(EndpointStoreError::Validation)?;
        caller.validate().map_err(EndpointStoreError::Validation)?;
        if owner_snapshot.is_empty() || !owner_snapshot.contains(&caller) {
            return Err(EndpointStoreError::Validation(
                "owner snapshot must contain caller relation".into(),
            ));
        }
        for owner in &owner_snapshot {
            owner.validate().map_err(EndpointStoreError::Validation)?;
        }
        let key = key.clone();
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            let unregister = |connection: &mut PgConnection| {
                acquire_endpoint_lock(connection, dialect, &key)?;
                let Some(current) = load_endpoint(connection, dialect, &key)? else {
                    return Ok(false);
                };
                if expected_version.is_some_and(|version| version != current.version) {
                    return Err(EndpointStoreError::Validation(
                        "endpoint version conflict".into(),
                    ));
                }
                if !current.owner_snapshot.contains(&caller) {
                    return Ok(false);
                }
                if current.owner_snapshot != owner_snapshot {
                    return Err(EndpointStoreError::Validation(
                        "owner snapshot conflict".into(),
                    ));
                }
                let mut remaining = current.owner_snapshot;
                remaining.remove(&caller);
                persist_owner_reduction(connection, dialect, &key, current.version, &remaining)?;
                Ok(true)
            };
            if dialect == DeviceTokenEndpointSqlDialect::Postgres {
                return crate::tenancy::run_for_tenant(&mut connection, key.tenant_id, unregister);
            }
            transaction(&mut connection, dialect, unregister)
        })
        .await
        .map_err(join_error)?
    }

    /// Reads one endpoint by tenant, application, provider, environment and token hash.
    pub async fn find(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Option<DeviceTokenEndpoint>, EndpointStoreError> {
        key.validate().map_err(EndpointStoreError::Validation)?;
        let key = key.clone();
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            if dialect == DeviceTokenEndpointSqlDialect::Postgres {
                return crate::tenancy::run_for_tenant(&mut connection, key.tenant_id, |tx| {
                    load_endpoint(tx, dialect, &key)
                });
            }
            load_endpoint(&mut connection, dialect, &key)
        })
        .await
        .map_err(join_error)?
    }

    /// Reads the current endpoints for one tenant, application, account and device.
    pub async fn list_for_owner(
        &self,
        scope: &DeviceTokenEndpointOwnerScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        let scope = *scope;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            if dialect == DeviceTokenEndpointSqlDialect::Postgres {
                return crate::tenancy::run_for_tenant(&mut connection, scope.tenant_id, |tx| {
                    load_owner_endpoints(tx, dialect, scope)
                });
            }
            load_owner_endpoints(&mut connection, dialect, scope)
        })
        .await
        .map_err(join_error)?
    }

    /// Reads endpoint references for one tenant and application key version.
    pub async fn list_for_key_version(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        let scope = *scope;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            diesel::sql_query(format!(
                "{} WHERE tenant_id = {} AND app_id = {} \
                 AND (token_key_version = {} OR secret_key_version = {}) \
                 ORDER BY token_type, app_sandbox, token_hash",
                endpoint_select_sql(dialect),
                tenant_id_placeholder(dialect, 1),
                placeholder(dialect, 2),
                placeholder(dialect, 3),
                placeholder(dialect, 4),
            ))
            .bind::<Text, _>(scope.tenant_id.to_string())
            .bind::<BigInt, _>(scope.app_id)
            .bind::<BigInt, _>(i64::from(scope.key_version))
            .bind::<BigInt, _>(i64::from(scope.key_version))
            .load::<EndpointRow>(&mut connection)?
            .into_iter()
            .map(|row| endpoint_row(&mut connection, dialect, row))
            .collect()
        })
        .await
        .map_err(join_error)?
    }

    /// Records an audited empty key-version reference set within a transaction.
    pub async fn record_empty_key_version_proof(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
        now: DateTime<Utc>,
    ) -> Result<DeviceTokenKeyRetirementAudit, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        let scope = *scope;
        let event_id = Uuid::new_v4();
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            transaction(&mut connection, dialect, |connection| {
                require_active_key_retirement_freeze(connection, dialect, &scope)?;
                let references: i64 = diesel::sql_query(format!(
                    "SELECT COUNT(*) AS count FROM device_token_endpoints \
                     WHERE tenant_id = {} AND app_id = {} \
                     AND (token_key_version = {} OR secret_key_version = {})",
                    tenant_id_placeholder(dialect, 1),
                    placeholder(dialect, 2),
                    placeholder(dialect, 3),
                    placeholder(dialect, 4),
                ))
                .bind::<Text, _>(scope.tenant_id.to_string())
                .bind::<BigInt, _>(scope.app_id)
                .bind::<BigInt, _>(i64::from(scope.key_version))
                .bind::<BigInt, _>(i64::from(scope.key_version))
                .get_result::<CountRow>(connection)
                .map(|row| row.count)
                .map_err(EndpointStoreError::from)?;
                if references != 0 {
                    return Err(EndpointStoreError::Validation(
                        "device-token key version still has endpoint references".into(),
                    ));
                }
                diesel::sql_query(insert_retirement_audit_sql(dialect))
                    .bind::<Text, _>(event_id.to_string())
                    .bind::<Text, _>(scope.tenant_id.to_string())
                    .bind::<BigInt, _>(scope.app_id)
                    .bind::<BigInt, _>(i64::from(scope.key_version))
                    .bind::<BigInt, _>(0_i64)
                    .bind::<Text, _>(now.to_rfc3339())
                    .execute(connection)?;
                Ok(DeviceTokenKeyRetirementAudit {
                    event_id,
                    scope,
                    reference_count: 0,
                    created_at: now,
                })
            })
        })
        .await
        .map_err(join_error)?
    }

    /// Fences endpoint writers before key retirement.
    pub async fn acquire_key_retirement_freeze(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
        owner: &str,
        started_at: DateTime<Utc>,
    ) -> Result<DeviceTokenKeyRetirementFreeze, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        let owner = owner.trim().to_owned();
        let freeze = DeviceTokenKeyRetirementFreeze {
            scope: *scope,
            generation: 1,
            owner: owner.clone(),
            started_at,
        };
        freeze.validate().map_err(EndpointStoreError::Validation)?;
        let scope = *scope;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            transaction(&mut connection, dialect, |connection| {
                let current =
                    diesel::sql_query(select_key_retirement_freeze_generation_sql(dialect))
                        .bind::<Text, _>(scope.tenant_id.to_string())
                        .bind::<BigInt, _>(scope.app_id)
                        .bind::<BigInt, _>(i64::from(scope.key_version))
                        .get_result::<KeyRetirementFreezeRow>(connection)
                        .optional()?;
                let generation = current
                    .map(|row| {
                        u64::try_from(row.generation).map_err(|_| {
                            EndpointStoreError::Serialization(
                                "invalid device-token key retirement freeze generation".into(),
                            )
                        })
                    })
                    .transpose()?
                    .unwrap_or(0)
                    .checked_add(1)
                    .ok_or_else(|| {
                        EndpointStoreError::Internal(
                            "device-token key retirement freeze generation overflow".into(),
                        )
                    })?;
                diesel::sql_query(upsert_key_retirement_freeze_sql(dialect))
                    .bind::<Text, _>(scope.tenant_id.to_string())
                    .bind::<BigInt, _>(scope.app_id)
                    .bind::<BigInt, _>(i64::from(scope.key_version))
                    .bind::<BigInt, _>(i64::try_from(generation).map_err(|_| {
                        EndpointStoreError::Internal(
                            "device-token key retirement freeze generation overflow".into(),
                        )
                    })?)
                    .bind::<Text, _>(&owner)
                    .bind::<Text, _>(started_at.to_rfc3339())
                    .execute(connection)?;
                Ok(DeviceTokenKeyRetirementFreeze {
                    scope,
                    generation,
                    owner,
                    started_at,
                })
            })
        })
        .await
        .map_err(join_error)?
    }

    /// Releases only the matching active writer fence.
    pub async fn release_key_retirement_freeze(
        &self,
        freeze: &DeviceTokenKeyRetirementFreeze,
    ) -> Result<bool, EndpointStoreError> {
        freeze.validate().map_err(EndpointStoreError::Validation)?;
        let freeze = freeze.clone();
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            transaction(&mut connection, dialect, |connection| {
                let affected = diesel::sql_query(release_key_retirement_freeze_sql(dialect))
                    .bind::<Text, _>(freeze.owner)
                    .bind::<Text, _>(freeze.started_at.to_rfc3339())
                    .bind::<BigInt, _>(i64::try_from(freeze.generation).map_err(|_| {
                        EndpointStoreError::Internal(
                            "device-token key retirement freeze generation overflow".into(),
                        )
                    })?)
                    .bind::<Text, _>(freeze.scope.tenant_id.to_string())
                    .bind::<BigInt, _>(freeze.scope.app_id)
                    .bind::<BigInt, _>(i64::from(freeze.scope.key_version))
                    .execute(connection)?;
                Ok(affected == 1)
            })
        })
        .await
        .map_err(join_error)?
    }

    /// Lists recorded key retirement proofs for one scope.
    pub async fn list_key_retirement_audits(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Vec<DeviceTokenKeyRetirementAudit>, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        let scope = *scope;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            diesel::sql_query(list_retirement_audits_sql(dialect))
                .bind::<Text, _>(scope.tenant_id.to_string())
                .bind::<BigInt, _>(scope.app_id)
                .bind::<BigInt, _>(i64::from(scope.key_version))
                .load::<RetirementAuditRow>(&mut connection)?
                .into_iter()
                .map(|row| {
                    let event_id = Uuid::parse_str(&row.event_id).map_err(|_| {
                        EndpointStoreError::Serialization(
                            "invalid device-token retirement audit event id".into(),
                        )
                    })?;
                    let tenant_id = Uuid::parse_str(&row.tenant_id).map_err(|_| {
                        EndpointStoreError::Serialization(
                            "invalid device-token retirement audit tenant id".into(),
                        )
                    })?;
                    let key_version = u32::try_from(row.key_version).map_err(|_| {
                        EndpointStoreError::Serialization(
                            "invalid device-token retirement audit key version".into(),
                        )
                    })?;
                    let reference_count = u64::try_from(row.reference_count).map_err(|_| {
                        EndpointStoreError::Serialization(
                            "invalid device-token retirement audit reference count".into(),
                        )
                    })?;
                    let created_at = parse_time(&row.created_at)?;
                    Ok(DeviceTokenKeyRetirementAudit {
                        event_id,
                        scope: DeviceTokenEndpointKeyVersionScope {
                            tenant_id,
                            app_id: row.app_id,
                            key_version,
                        },
                        reference_count,
                        created_at,
                    })
                })
                .collect()
        })
        .await
        .map_err(join_error)?
    }

    /// Lists the committed mutation intents for one endpoint.
    pub async fn list_outbox(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, EndpointStoreError> {
        key.validate().map_err(EndpointStoreError::Validation)?;
        let key = key.clone();
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            diesel::sql_query(list_outbox_sql(dialect))
                .bind::<Text, _>(key.tenant_id.to_string())
                .bind::<BigInt, _>(key.app_id)
                .bind::<Integer, _>(key.token_type)
                .bind::<Bool, _>(key.app_sandbox)
                .bind::<Text, _>(&key.token_hash)
                .load::<OutboxRow>(&mut connection)?
                .into_iter()
                .map(outbox_row)
                .collect()
        })
        .await
        .map_err(join_error)?
    }

    /// Claims due mutation intents under the IM worker role.
    pub async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, EndpointStoreError> {
        if lease_owner.trim().is_empty() || lease_duration.is_zero() || limit == 0 {
            return Err(EndpointStoreError::Validation(
                "invalid device-token endpoint outbox lease request".into(),
            ));
        }
        let owner = lease_owner.to_owned();
        let pool = self.pool.clone();
        let dialect = self.dialect;
        let hosts = self.outbox_hosts.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            ensure_schema(&mut connection, dialect)?;
            outbox_worker_transaction(&mut connection, dialect, |connection| {
                claim_due_in_transaction(
                    connection,
                    dialect,
                    &owner,
                    now,
                    lease_duration,
                    limit,
                    hosts,
                )
            })
        })
        .await
        .map_err(join_error)?
    }

    /// Returns a failed intent to its retry schedule if the lease is held.
    pub async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), EndpointStoreError> {
        update_outbox_lease(
            &self.pool,
            self.dialect,
            event_id,
            lease_owner,
            lease_token,
            Some((error.chars().take(1024).collect(), next_attempt_at)),
            false,
        )
        .await
    }

    /// Acknowledges an intent if the delivery worker still holds the lease.
    pub async fn mark_delivered(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), EndpointStoreError> {
        update_outbox_lease(
            &self.pool,
            self.dialect,
            event_id,
            lease_owner,
            lease_token,
            None,
            true,
        )
        .await
    }
}

/// Applies a version-fenced registration after the caller has locked the endpoint.
fn persist_registration(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    request: RegisterDeviceTokenEndpoint,
    existing: Option<DeviceTokenEndpoint>,
    initial_version: u64,
) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
    if request
        .expected_version
        .is_some_and(|version| existing.as_ref().is_some_and(|row| row.version != version))
    {
        return Err(EndpointStoreError::Validation(
            "endpoint version conflict".into(),
        ));
    }
    if request.expected_version.is_some() && existing.is_none() {
        return Err(EndpointStoreError::Validation(
            "endpoint version conflict".into(),
        ));
    }

    if let Some(current) = existing.as_ref() {
        if registration_matches(current, &request) {
            return Ok(current.clone());
        }
    }

    let now = endpoint_write_time(Utc::now());
    let version = existing
        .as_ref()
        .map(|endpoint| endpoint.version.checked_add(1))
        .unwrap_or(Some(initial_version))
        .ok_or_else(|| EndpointStoreError::Internal("endpoint version overflow".into()))?;
    let created_at = existing
        .as_ref()
        .map(|endpoint| endpoint.created_at)
        .unwrap_or(now);
    diesel::sql_query(upsert_endpoint_sql(dialect))
        .bind::<Text, _>(request.key.tenant_id.to_string())
        .bind::<BigInt, _>(request.key.app_id)
        .bind::<Integer, _>(request.key.token_type)
        .bind::<Bool, _>(request.key.app_sandbox)
        .bind::<Text, _>(&request.key.token_hash)
        .bind::<Binary, _>(&request.encrypted_token)
        .bind::<BigInt, _>(i64::from(request.token_key_version))
        .bind::<Nullable<Binary>, _>(request.encrypted_secret.as_deref())
        .bind::<Nullable<BigInt>, _>(request.secret_key_version.map(i64::from))
        .bind::<Bool, _>(request.no_muted)
        .bind::<BigInt, _>(version as i64)
        .bind::<Text, _>(created_at.to_rfc3339())
        .bind::<Text, _>(now.to_rfc3339())
        .execute(connection)?;
    replace_owners(connection, dialect, &request.key, &request.owner_snapshot)?;
    insert_outbox(
        connection,
        dialect,
        &request.key,
        version,
        if existing.is_some() {
            DeviceTokenEndpointOutboxKind::OwnerSetReplaced
        } else {
            DeviceTokenEndpointOutboxKind::Registered
        },
        now,
    )?;
    Ok(DeviceTokenEndpoint {
        key: request.key,
        encrypted_token: request.encrypted_token,
        token_key_version: request.token_key_version,
        encrypted_secret: request.encrypted_secret,
        secret_key_version: request.secret_key_version,
        no_muted: request.no_muted,
        owner_snapshot: request.owner_snapshot,
        version,
        created_at,
        updated_at: now,
    })
}

/// Normalizes one sampled time for the endpoint row, outbox and returned aggregate.
fn endpoint_write_time(now: DateTime<Utc>) -> DateTime<Utc> {
    now.trunc_subsecs(6)
}

/// Compares the sealed registration state while leaving the immutable endpoint key in the caller.
fn registration_matches(
    current: &DeviceTokenEndpoint,
    request: &RegisterDeviceTokenEndpoint,
) -> bool {
    current.encrypted_token == request.encrypted_token
        && current.token_key_version == request.token_key_version
        && current.encrypted_secret == request.encrypted_secret
        && current.secret_key_version == request.secret_key_version
        && current.no_muted == request.no_muted
        && current.owner_snapshot == request.owner_snapshot
}

/// Updates an endpoint and its invalidation intent when a subset of owners is removed.
fn persist_owner_reduction(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    key: &DeviceTokenEndpointKey,
    current_version: u64,
    remaining: &BTreeSet<DeviceTokenOwnerRelation>,
) -> Result<(), EndpointStoreError> {
    let version = current_version
        .checked_add(1)
        .ok_or_else(|| EndpointStoreError::Internal("endpoint version overflow".into()))?;
    let now = Utc::now();
    let endpoint_removed = remaining.is_empty();
    diesel::sql_query(delete_owners_sql(dialect))
        .bind::<Text, _>(key.tenant_id.to_string())
        .bind::<BigInt, _>(key.app_id)
        .bind::<Integer, _>(key.token_type)
        .bind::<Bool, _>(key.app_sandbox)
        .bind::<Text, _>(&key.token_hash)
        .execute(connection)?;
    let kind = if endpoint_removed {
        diesel::sql_query(delete_endpoint_sql(dialect))
            .bind::<Text, _>(key.tenant_id.to_string())
            .bind::<BigInt, _>(key.app_id)
            .bind::<Integer, _>(key.token_type)
            .bind::<Bool, _>(key.app_sandbox)
            .bind::<Text, _>(&key.token_hash)
            .execute(connection)?;
        DeviceTokenEndpointOutboxKind::EndpointRemoved
    } else {
        diesel::sql_query(update_endpoint_version_sql(dialect))
            .bind::<BigInt, _>(version as i64)
            .bind::<Text, _>(now.to_rfc3339())
            .bind::<Text, _>(key.tenant_id.to_string())
            .bind::<BigInt, _>(key.app_id)
            .bind::<Integer, _>(key.token_type)
            .bind::<Bool, _>(key.app_sandbox)
            .bind::<Text, _>(&key.token_hash)
            .execute(connection)?;
        insert_owners(connection, dialect, key, remaining)?;
        DeviceTokenEndpointOutboxKind::OwnerRemoved
    };
    insert_outbox(connection, dialect, key, version, kind, now)?;
    if endpoint_removed {
        release_removed_endpoint_lock(connection, dialect, key)?;
    }
    Ok(())
}

/// Removes the serialization row after an endpoint has ceased to exist.
fn release_removed_endpoint_lock(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    key: &DeviceTokenEndpointKey,
) -> Result<(), EndpointStoreError> {
    diesel::sql_query(delete_endpoint_lock_sql(dialect))
        .bind::<Text, _>(key.tenant_id.to_string())
        .bind::<BigInt, _>(key.app_id)
        .bind::<Integer, _>(key.token_type)
        .bind::<Bool, _>(key.app_sandbox)
        .bind::<Text, _>(&key.token_hash)
        .execute(connection)?;
    Ok(())
}

#[derive(QueryableByName)]
struct DeviceSlotToken {
    #[diesel(sql_type = Text)]
    token_hash: String,
}

#[derive(QueryableByName)]
struct EndpointGeneration {
    #[diesel(sql_type = BigInt)]
    version: i64,
}

/// Rotates one tenant/app/device/provider slot and its invalidations in one transaction.
fn register_device_slot(
    tx: &mut PgConnection,
    request: RegisterDeviceTokenEndpoint,
) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
    let dialect = DeviceTokenEndpointSqlDialect::Postgres;
    let key = request.key.clone();
    let device_id = request.caller.device_id;
    let slot = format!(
        "im:device-token:{}:{}:{device_id}:{}:{}",
        key.tenant_id, key.app_id, key.token_type, key.app_sandbox
    );
    diesel::sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind::<Text, _>(slot)
        .execute(tx)?;
    let mut hashes: BTreeSet<_> = diesel::sql_query(
        "SELECT DISTINCT token_hash FROM device_token_endpoint_owners
          WHERE tenant_id = $1 AND app_id = $2 AND device_id = $3
            AND token_type = $4 AND app_sandbox = $5",
    )
    .bind::<diesel::sql_types::Uuid, _>(key.tenant_id)
    .bind::<BigInt, _>(key.app_id)
    .bind::<BigInt, _>(device_id)
    .bind::<Integer, _>(key.token_type)
    .bind::<Bool, _>(key.app_sandbox)
    .load::<DeviceSlotToken>(tx)?
    .into_iter()
    .map(|row| row.token_hash)
    .collect();
    hashes.insert(key.token_hash.clone());
    let keys: Vec<_> = hashes
        .into_iter()
        .map(|token_hash| DeviceTokenEndpointKey {
            token_hash,
            ..key.clone()
        })
        .collect();
    for key in &keys {
        acquire_endpoint_lock(tx, dialect, key)?;
    }

    let existing = load_endpoint(tx, dialect, &key)?;
    if let Some(current) = &existing {
        if current
            .owner_snapshot
            .iter()
            .any(|owner| owner.device_id != device_id)
        {
            return Err(EndpointStoreError::Validation(
                "device-token endpoint belongs to a different device".into(),
            ));
        }
        if request.expected_version.is_none() && !registration_matches(current, &request) {
            return Err(EndpointStoreError::Validation(
                "endpoint version conflict".into(),
            ));
        }
    }
    ensure_new_key_versions_are_writable(
        tx,
        dialect,
        &key,
        request.token_key_version,
        request.secret_key_version,
    )?;
    let initial_version = if existing.is_none() {
        next_device_endpoint_version(tx, &key)?
    } else {
        1
    };
    let registered = persist_registration(tx, dialect, request, existing, initial_version)?;
    for prior_key in keys.into_iter().filter(|prior| prior != &key) {
        let Some(prior) = load_endpoint(tx, dialect, &prior_key)? else {
            release_removed_endpoint_lock(tx, dialect, &prior_key)?;
            continue;
        };
        let mut remaining = prior.owner_snapshot;
        let before = remaining.len();
        remaining.retain(|owner| owner.device_id != device_id);
        if remaining.len() != before {
            persist_owner_reduction(tx, dialect, &prior_key, prior.version, &remaining)?;
        }
    }
    tracing::debug!(
        app_id = key.app_id,
        token_type = key.token_type,
        version = registered.version,
        "registered current IM device token"
    );
    Ok(registered)
}

/// Reuses the durable invalidation stream to fence a re-created physical endpoint.
fn next_device_endpoint_version(
    tx: &mut PgConnection,
    key: &DeviceTokenEndpointKey,
) -> Result<u64, EndpointStoreError> {
    let version = diesel::sql_query(
        "SELECT coalesce(max(version), 0) AS version FROM device_token_endpoint_outbox
          WHERE tenant_id = $1 AND app_id = $2 AND token_type = $3
            AND app_sandbox = $4 AND token_hash = $5",
    )
    .bind::<diesel::sql_types::Uuid, _>(key.tenant_id)
    .bind::<BigInt, _>(key.app_id)
    .bind::<Integer, _>(key.token_type)
    .bind::<Bool, _>(key.app_sandbox)
    .bind::<Text, _>(&key.token_hash)
    .get_result::<EndpointGeneration>(tx)?
    .version;
    version
        .checked_add(1)
        .map(|value| value as u64)
        .ok_or_else(|| EndpointStoreError::Internal("endpoint version overflow".into()))
}

/// Reads the physical endpoints for exactly one tenant, app, account and device.
fn load_owner_endpoints(
    conn: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    scope: DeviceTokenEndpointOwnerScope,
) -> Result<Vec<DeviceTokenEndpoint>, EndpointStoreError> {
    diesel::sql_query(format!(
        "SELECT {}, app_id, token_type, app_sandbox, token_hash \
         FROM device_token_endpoint_owners \
         WHERE tenant_id = {} AND app_id = {} AND user_id = {} AND device_id = {} \
         ORDER BY token_type, app_sandbox, token_hash",
        tenant_id_text_select(dialect),
        tenant_id_placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
        placeholder(dialect, 4),
    ))
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.owner.user_id)
    .bind::<BigInt, _>(scope.owner.device_id)
    .load::<EndpointKeyRow>(conn)?
    .into_iter()
    .map(|row| {
        let key = endpoint_key_row(row)?;
        load_endpoint(conn, dialect, &key)?.ok_or_else(|| {
            EndpointStoreError::Serialization("owner lookup references a missing endpoint".into())
        })
    })
    .collect()
}

fn claim_due_in_transaction(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    lease_owner: &str,
    now: DateTime<Utc>,
    lease_duration: Duration,
    limit: usize,
    hosts: Option<Vec<(Uuid, i64)>>,
) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, EndpointStoreError> {
    let lease_expires_at = now
        .checked_add_signed(
            chrono::Duration::from_std(lease_duration)
                .map_err(|error| EndpointStoreError::Validation(error.to_string()))?,
        )
        .ok_or_else(|| EndpointStoreError::Validation("outbox lease overflow".into()))?;
    let now_value = now.to_rfc3339();
    let query = diesel::sql_query(outbox_claim_select_sql(dialect, hosts.is_some()))
        .bind::<Text, _>(&now_value)
        .bind::<Text, _>(&now_value)
        .bind::<BigInt, _>(limit.min(i64::MAX as usize) as i64);
    let rows = match hosts {
        Some(hosts) => {
            let (tenants, apps): (Vec<_>, Vec<_>) = hosts.into_iter().unzip();
            query
                .bind::<Array<SqlUuid>, _>(tenants)
                .bind::<Array<BigInt>, _>(apps)
                .load::<OutboxRow>(connection)?
        }
        None => query.load::<OutboxRow>(connection)?,
    };
    let mut claimed = Vec::with_capacity(rows.len());
    for row in rows {
        let token = Uuid::new_v4();
        let updated = diesel::sql_query(outbox_claim_update_sql(dialect))
            .bind::<Text, _>(lease_owner)
            .bind::<Text, _>(token.to_string())
            .bind::<Text, _>(lease_expires_at.to_rfc3339())
            .bind::<Text, _>(row.event_id.clone())
            .bind::<Text, _>(&now_value)
            .bind::<Text, _>(&now_value)
            .execute(connection)?;
        if updated == 1 {
            let mut entity = outbox_row(row)?;
            entity.status = DeviceTokenEndpointOutboxStatus::Leased;
            entity.lease_owner = Some(lease_owner.to_owned());
            entity.lease_token = Some(token);
            entity.lease_expires_at = Some(lease_expires_at);
            claimed.push(entity);
        }
    }
    Ok(claimed)
}

async fn update_outbox_lease(
    pool: &PgPool,
    dialect: DeviceTokenEndpointSqlDialect,
    event_id: Uuid,
    lease_owner: &str,
    lease_token: &str,
    failure: Option<(String, DateTime<Utc>)>,
    delivered: bool,
) -> Result<(), EndpointStoreError> {
    if event_id.is_nil() || lease_owner.trim().is_empty() || lease_token.trim().is_empty() {
        return Err(EndpointStoreError::Validation(
            "invalid device-token endpoint outbox lease capability".into(),
        ));
    }
    let pool = pool.clone();
    let owner = lease_owner.to_owned();
    let token = lease_token.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut connection = pool.get()?;
        ensure_schema(&mut connection, dialect)?;
        outbox_worker_transaction(&mut connection, dialect, |connection| {
            let affected = if delivered {
                diesel::sql_query(outbox_mark_delivered_sql(dialect))
                    .bind::<Text, _>(Utc::now().to_rfc3339())
                    .bind::<Text, _>(event_id.to_string())
                    .bind::<Text, _>(&owner)
                    .bind::<Text, _>(&token)
                    .execute(connection)?
            } else {
                let (error, next_attempt_at) = failure.expect("failure payload");
                diesel::sql_query(outbox_mark_failed_sql(dialect))
                    .bind::<Text, _>(next_attempt_at.to_rfc3339())
                    .bind::<Nullable<Text>, _>(Some(error))
                    .bind::<Text, _>(event_id.to_string())
                    .bind::<Text, _>(&owner)
                    .bind::<Text, _>(&token)
                    .execute(connection)?
            };
            if affected != 1 {
                return Err(EndpointStoreError::NotFound(
                    "leased device-token endpoint outbox event was not found".into(),
                ));
            }
            Ok(())
        })
    })
    .await
    .map_err(join_error)?
}

#[derive(Debug, QueryableByName)]
struct EndpointRow {
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = Integer)]
    token_type: i32,
    #[diesel(sql_type = Bool)]
    app_sandbox: bool,
    #[diesel(sql_type = Text)]
    token_hash: String,
    #[diesel(sql_type = Binary)]
    encrypted_token: Vec<u8>,
    #[diesel(sql_type = BigInt)]
    token_key_version: i64,
    #[diesel(sql_type = Nullable<Binary>)]
    encrypted_secret: Option<Vec<u8>>,
    #[diesel(sql_type = Nullable<BigInt>)]
    secret_key_version: Option<i64>,
    #[diesel(sql_type = Bool)]
    no_muted: bool,
    #[diesel(sql_type = BigInt)]
    version: i64,
    #[diesel(sql_type = Text)]
    created_at: String,
    #[diesel(sql_type = Text)]
    updated_at: String,
}

#[derive(Debug, QueryableByName)]
struct EndpointKeyRow {
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = Integer)]
    token_type: i32,
    #[diesel(sql_type = Bool)]
    app_sandbox: bool,
    #[diesel(sql_type = Text)]
    token_hash: String,
}

#[derive(Debug, QueryableByName)]
struct OwnerRow {
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
}

#[derive(Debug, QueryableByName)]
struct OutboxRow {
    #[diesel(sql_type = Text)]
    event_id: String,
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = Integer)]
    token_type: i32,
    #[diesel(sql_type = Bool)]
    app_sandbox: bool,
    #[diesel(sql_type = Text)]
    token_hash: String,
    #[diesel(sql_type = BigInt)]
    version: i64,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Text)]
    created_at: String,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = BigInt)]
    retry_count: i64,
    #[diesel(sql_type = Text)]
    next_attempt_at: String,
    #[diesel(sql_type = Nullable<Text>)]
    lease_owner: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    lease_token: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    lease_expires_at: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    last_error: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    delivered_at: Option<String>,
}

#[derive(Debug, QueryableByName)]
struct EndpointLockRow {
    #[diesel(sql_type = Integer)]
    present: i32,
}

#[derive(Debug, QueryableByName)]
struct RetirementAuditRow {
    #[diesel(sql_type = Text)]
    event_id: String,
    #[diesel(sql_type = Text)]
    tenant_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    key_version: i64,
    #[diesel(sql_type = BigInt)]
    reference_count: i64,
    #[diesel(sql_type = Text)]
    created_at: String,
}

#[derive(Debug, QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(Debug, QueryableByName)]
struct KeyRetirementFreezeRow {
    #[diesel(sql_type = BigInt)]
    generation: i64,
}

/// Advisory lock key serialising the runtime endpoint DDL (D-S2-04).
const ENDPOINT_SCHEMA_LOCK_KEY: i64 = 7_202_610_270_031;

#[derive(diesel::QueryableByName)]
struct SchemaPresentRow {
    #[diesel(sql_type = diesel::sql_types::Bool)]
    present: bool,
}

/// Runtime schema bootstrap for databases built without the diesel migrations.
///
/// D-S2-04 (S4-C12, P2-IM): concurrent first use used to race on `CREATE TABLE/INDEX IF NOT EXISTS`
/// (pg_type/pg_class unique violations). On PostgreSQL the bootstrap is skipped when the newest endpoint table
/// already resolves (migrated databases: ab_im via search_path), and otherwise runs in one transaction under a
/// transaction-scoped advisory lock, so concurrent callers serialise and the second one sees the tables.
fn ensure_schema(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
) -> Result<(), EndpointStoreError> {
    if dialect == DeviceTokenEndpointSqlDialect::Postgres {
        let present = diesel::sql_query(
            "SELECT to_regclass('device_token_key_retirement_freeze') IS NOT NULL AS present",
        )
        .get_result::<SchemaPresentRow>(connection)?
        .present;
        if present {
            return Ok(());
        }
        return connection.transaction::<(), EndpointStoreError, _>(|conn| {
            diesel::sql_query("SELECT pg_advisory_xact_lock($1)")
                .bind::<diesel::sql_types::BigInt, _>(ENDPOINT_SCHEMA_LOCK_KEY)
                .execute(conn)?;
            ensure_schema_statements(conn, dialect)
        });
    }
    ensure_schema_statements(connection, dialect)
}

fn ensure_schema_statements(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
) -> Result<(), EndpointStoreError> {
    if dialect == DeviceTokenEndpointSqlDialect::Sqlite {
        diesel::sql_query("PRAGMA busy_timeout = 1000").execute(connection)?;
        diesel::sql_query("PRAGMA foreign_keys = ON").execute(connection)?;
    }
    diesel::sql_query(create_endpoint_table_sql(dialect)).execute(connection)?;
    if dialect != DeviceTokenEndpointSqlDialect::MySql {
        diesel::sql_query(create_token_key_version_index_sql(dialect)).execute(connection)?;
        diesel::sql_query(create_secret_key_version_index_sql(dialect)).execute(connection)?;
    }
    diesel::sql_query(create_lock_table_sql(dialect)).execute(connection)?;
    diesel::sql_query(create_owner_table_sql(dialect)).execute(connection)?;
    if dialect != DeviceTokenEndpointSqlDialect::MySql {
        diesel::sql_query(create_owner_lookup_index_sql(dialect)).execute(connection)?;
    }
    diesel::sql_query(create_outbox_table_sql(dialect)).execute(connection)?;
    diesel::sql_query(create_retirement_audit_table_sql(dialect)).execute(connection)?;
    diesel::sql_query(create_key_retirement_freeze_table_sql(dialect)).execute(connection)?;
    if dialect != DeviceTokenEndpointSqlDialect::MySql {
        diesel::sql_query(create_outbox_index_sql(dialect)).execute(connection)?;
        diesel::sql_query(create_retirement_audit_index_sql(dialect)).execute(connection)?;
    }
    Ok(())
}

/// Runs global outbox leasing and acknowledgement with a transaction-local worker role.
fn outbox_worker_transaction<T>(
    conn: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    operation: impl FnOnce(&mut PgConnection) -> Result<T, EndpointStoreError>,
) -> Result<T, EndpointStoreError> {
    transaction(conn, dialect, |conn| {
        if dialect == DeviceTokenEndpointSqlDialect::Postgres {
            crate::tenancy::enter_im_worker_role(conn)?;
        }
        operation(conn)
    })
}

fn transaction<T>(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    operation: impl FnOnce(&mut PgConnection) -> Result<T, EndpointStoreError>,
) -> Result<T, EndpointStoreError> {
    connection.batch_execute(match dialect {
        DeviceTokenEndpointSqlDialect::Postgres | DeviceTokenEndpointSqlDialect::MySql => {
            "START TRANSACTION"
        }
        DeviceTokenEndpointSqlDialect::Sqlite => "BEGIN IMMEDIATE",
    })?;
    match operation(connection) {
        Ok(value) => {
            connection.batch_execute("COMMIT")?;
            Ok(value)
        }
        Err(error) => {
            let _ = connection.batch_execute("ROLLBACK");
            Err(error)
        }
    }
}

fn acquire_endpoint_lock(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    key: &DeviceTokenEndpointKey,
) -> Result<(), EndpointStoreError> {
    diesel::sql_query(upsert_endpoint_lock_sql(dialect))
        .bind::<Text, _>(key.tenant_id.to_string())
        .bind::<BigInt, _>(key.app_id)
        .bind::<Integer, _>(key.token_type)
        .bind::<Bool, _>(key.app_sandbox)
        .bind::<Text, _>(&key.token_hash)
        .execute(connection)?;
    let lock_clause = if dialect == DeviceTokenEndpointSqlDialect::Sqlite {
        ""
    } else {
        " FOR UPDATE"
    };
    let lock = diesel::sql_query(format!(
        "SELECT 1 AS present FROM device_token_endpoint_locks WHERE {}{lock_clause}",
        endpoint_condition(dialect, 1),
    ))
    .bind::<Text, _>(key.tenant_id.to_string())
    .bind::<BigInt, _>(key.app_id)
    .bind::<Integer, _>(key.token_type)
    .bind::<Bool, _>(key.app_sandbox)
    .bind::<Text, _>(&key.token_hash)
    .get_result::<EndpointLockRow>(connection)?;
    if lock.present != 1 {
        return Err(EndpointStoreError::Internal(
            "endpoint lock row is unavailable".into(),
        ));
    }
    Ok(())
}

fn ensure_new_key_versions_are_writable(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    key: &DeviceTokenEndpointKey,
    token_key_version: u32,
    secret_key_version: Option<u32>,
) -> Result<(), EndpointStoreError> {
    let mut versions = vec![token_key_version];
    if let Some(version) = secret_key_version {
        if version != token_key_version {
            versions.push(version);
        }
    }
    for key_version in versions {
        let scope = DeviceTokenEndpointKeyVersionScope {
            tenant_id: key.tenant_id,
            app_id: key.app_id,
            key_version,
        };
        if key_version_is_frozen(connection, dialect, &scope)? {
            return Err(EndpointStoreError::Validation(
                "device-token key version is frozen for new writers".into(),
            ));
        }
    }
    Ok(())
}

fn key_version_is_frozen(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    scope: &DeviceTokenEndpointKeyVersionScope,
) -> Result<bool, EndpointStoreError> {
    let row = diesel::sql_query(select_active_key_retirement_freeze_sql(dialect))
        .bind::<Text, _>(scope.tenant_id.to_string())
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(i64::from(scope.key_version))
        .get_result::<KeyRetirementFreezeRow>(connection)
        .optional()?;
    Ok(row.is_some())
}

fn require_active_key_retirement_freeze(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    scope: &DeviceTokenEndpointKeyVersionScope,
) -> Result<(), EndpointStoreError> {
    if key_version_is_frozen(connection, dialect, scope)? {
        return Ok(());
    }
    Err(EndpointStoreError::Validation(
        "device-token key retirement writer freeze is required".into(),
    ))
}

fn load_endpoint(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    key: &DeviceTokenEndpointKey,
) -> Result<Option<DeviceTokenEndpoint>, EndpointStoreError> {
    let row = diesel::sql_query(format!(
        "{} WHERE {}",
        endpoint_select_sql(dialect),
        endpoint_condition(dialect, 1)
    ))
    .bind::<Text, _>(key.tenant_id.to_string())
    .bind::<BigInt, _>(key.app_id)
    .bind::<Integer, _>(key.token_type)
    .bind::<Bool, _>(key.app_sandbox)
    .bind::<Text, _>(&key.token_hash)
    .get_result::<EndpointRow>(connection)
    .optional()?;
    row.map(|row| endpoint_row(connection, dialect, row))
        .transpose()
}

fn endpoint_row(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    row: EndpointRow,
) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
    let key = DeviceTokenEndpointKey {
        tenant_id: row
            .tenant_id
            .parse()
            .map_err(|error: uuid::Error| EndpointStoreError::Serialization(error.to_string()))?,
        app_id: row.app_id,
        token_type: row.token_type,
        app_sandbox: row.app_sandbox,
        token_hash: row.token_hash,
    };
    key.validate().map_err(EndpointStoreError::Serialization)?;
    let version = u64::try_from(row.version)
        .map_err(|_| EndpointStoreError::Serialization("invalid endpoint version".into()))?;
    let token_key_version = u32::try_from(row.token_key_version)
        .map_err(|_| EndpointStoreError::Serialization("invalid token key version".into()))?;
    if token_key_version == 0 {
        return Err(EndpointStoreError::Serialization(
            "token key version must be positive".into(),
        ));
    }
    let secret_key_version = row
        .secret_key_version
        .map(u32::try_from)
        .transpose()
        .map_err(|_| EndpointStoreError::Serialization("invalid secret key version".into()))?;
    if secret_key_version == Some(0) {
        return Err(EndpointStoreError::Serialization(
            "secret key version must be positive".into(),
        ));
    }
    if row.encrypted_secret.is_some() != secret_key_version.is_some() {
        return Err(EndpointStoreError::Serialization(
            "encrypted secret and secret key version must agree".into(),
        ));
    }
    let owner_snapshot = diesel::sql_query(format!(
        "SELECT user_id, device_id FROM device_token_endpoint_owners WHERE {} ORDER BY user_id, device_id",
        endpoint_condition(dialect, 1),
    ))
    .bind::<Text, _>(key.tenant_id.to_string())
    .bind::<BigInt, _>(key.app_id)
    .bind::<Integer, _>(key.token_type)
    .bind::<Bool, _>(key.app_sandbox)
    .bind::<Text, _>(&key.token_hash)
    .load::<OwnerRow>(connection)?
    .into_iter()
    .map(|owner| {
        let owner = DeviceTokenOwnerRelation {
            user_id: owner.user_id,
            device_id: owner.device_id,
        };
        owner.validate().map_err(EndpointStoreError::Serialization)?;
        Ok(owner)
    })
    .collect::<Result<BTreeSet<_>, EndpointStoreError>>()?;
    Ok(DeviceTokenEndpoint {
        key,
        encrypted_token: row.encrypted_token,
        token_key_version,
        encrypted_secret: row.encrypted_secret,
        secret_key_version,
        no_muted: row.no_muted,
        owner_snapshot,
        version,
        created_at: parse_time(&row.created_at)?,
        updated_at: parse_time(&row.updated_at)?,
    })
}

fn endpoint_key_row(row: EndpointKeyRow) -> Result<DeviceTokenEndpointKey, EndpointStoreError> {
    let key = DeviceTokenEndpointKey {
        tenant_id: row
            .tenant_id
            .parse()
            .map_err(|error: uuid::Error| EndpointStoreError::Serialization(error.to_string()))?,
        app_id: row.app_id,
        token_type: row.token_type,
        app_sandbox: row.app_sandbox,
        token_hash: row.token_hash,
    };
    key.validate().map_err(EndpointStoreError::Serialization)?;
    Ok(key)
}

fn replace_owners(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    key: &DeviceTokenEndpointKey,
    owners: &BTreeSet<DeviceTokenOwnerRelation>,
) -> Result<(), EndpointStoreError> {
    diesel::sql_query(delete_owners_sql(dialect))
        .bind::<Text, _>(key.tenant_id.to_string())
        .bind::<BigInt, _>(key.app_id)
        .bind::<Integer, _>(key.token_type)
        .bind::<Bool, _>(key.app_sandbox)
        .bind::<Text, _>(&key.token_hash)
        .execute(connection)?;
    insert_owners(connection, dialect, key, owners)
}

fn insert_owners(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    key: &DeviceTokenEndpointKey,
    owners: &BTreeSet<DeviceTokenOwnerRelation>,
) -> Result<(), EndpointStoreError> {
    for owner in owners {
        diesel::sql_query(insert_owner_sql(dialect))
            .bind::<Text, _>(key.tenant_id.to_string())
            .bind::<BigInt, _>(key.app_id)
            .bind::<Integer, _>(key.token_type)
            .bind::<Bool, _>(key.app_sandbox)
            .bind::<Text, _>(&key.token_hash)
            .bind::<BigInt, _>(owner.user_id)
            .bind::<BigInt, _>(owner.device_id)
            .execute(connection)?;
    }
    Ok(())
}

fn insert_outbox(
    connection: &mut PgConnection,
    dialect: DeviceTokenEndpointSqlDialect,
    key: &DeviceTokenEndpointKey,
    version: u64,
    kind: DeviceTokenEndpointOutboxKind,
    created_at: DateTime<Utc>,
) -> Result<(), EndpointStoreError> {
    diesel::sql_query(insert_outbox_sql(dialect))
        .bind::<Text, _>(Uuid::new_v4().to_string())
        .bind::<Text, _>(key.tenant_id.to_string())
        .bind::<BigInt, _>(key.app_id)
        .bind::<Integer, _>(key.token_type)
        .bind::<Bool, _>(key.app_sandbox)
        .bind::<Text, _>(&key.token_hash)
        .bind::<BigInt, _>(version as i64)
        .bind::<Text, _>(outbox_kind_name(kind))
        .bind::<Text, _>(created_at.to_rfc3339())
        .bind::<Text, _>(DeviceTokenEndpointOutboxStatus::Pending.as_str())
        .bind::<BigInt, _>(0_i64)
        .bind::<Text, _>(created_at.to_rfc3339())
        .execute(connection)?;
    Ok(())
}

fn create_endpoint_table_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoints (\
             tenant_id UUID NOT NULL, app_id BIGINT NOT NULL, token_type INTEGER NOT NULL,\
             app_sandbox BOOLEAN NOT NULL, token_hash TEXT NOT NULL, encrypted_token BYTEA NOT NULL,\
             token_key_version BIGINT NOT NULL, encrypted_secret BYTEA, secret_key_version BIGINT,\
             no_muted BOOLEAN NOT NULL, version BIGINT NOT NULL,\
             created_at TIMESTAMPTZ NOT NULL, updated_at TIMESTAMPTZ NOT NULL,\
             PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash),\
             CHECK (app_id > 0), CHECK (token_type > 0), CHECK (token_key_version > 0),\
             CHECK (secret_key_version IS NULL OR secret_key_version > 0), CHECK (version > 0),\
             CHECK ((encrypted_secret IS NULL) = (secret_key_version IS NULL)))"
        }
        DeviceTokenEndpointSqlDialect::MySql => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoints (\
             tenant_id CHAR(36) NOT NULL, app_id BIGINT NOT NULL, token_type INTEGER NOT NULL,\
             app_sandbox BOOLEAN NOT NULL, token_hash VARCHAR(255) NOT NULL, encrypted_token BLOB NOT NULL,\
             token_key_version BIGINT NOT NULL, encrypted_secret BLOB, secret_key_version BIGINT,\
             no_muted BOOLEAN NOT NULL, version BIGINT NOT NULL,\
             created_at DATETIME(6) NOT NULL, updated_at DATETIME(6) NOT NULL,\
             PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash),\
             INDEX idx_device_token_endpoints_token_key_version (tenant_id, app_id, token_key_version),\
             INDEX idx_device_token_endpoints_secret_key_version (tenant_id, app_id, secret_key_version),\
             CHECK (app_id > 0), CHECK (token_type > 0), CHECK (token_key_version > 0),\
             CHECK (secret_key_version IS NULL OR secret_key_version > 0), CHECK (version > 0),\
             CHECK ((encrypted_secret IS NULL) = (secret_key_version IS NULL)))"
        }
        DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoints (\
             tenant_id TEXT NOT NULL, app_id INTEGER NOT NULL, token_type INTEGER NOT NULL,\
             app_sandbox BOOLEAN NOT NULL, token_hash TEXT NOT NULL, encrypted_token BLOB NOT NULL,\
             token_key_version INTEGER NOT NULL, encrypted_secret BLOB, secret_key_version INTEGER,\
             no_muted BOOLEAN NOT NULL, version INTEGER NOT NULL,\
             created_at TEXT NOT NULL, updated_at TEXT NOT NULL,\
             PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash),\
             CHECK (app_id > 0), CHECK (token_type > 0), CHECK (token_key_version > 0),\
             CHECK (secret_key_version IS NULL OR secret_key_version > 0), CHECK (version > 0),\
             CHECK ((encrypted_secret IS NULL) = (secret_key_version IS NULL)))"
        }
    }
}

fn create_lock_table_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoint_locks (\
             tenant_id UUID NOT NULL, app_id BIGINT NOT NULL, token_type INTEGER NOT NULL,\
             app_sandbox BOOLEAN NOT NULL, token_hash TEXT NOT NULL,\
             PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash))"
        }
        DeviceTokenEndpointSqlDialect::MySql => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoint_locks (\
             tenant_id CHAR(36) NOT NULL, app_id BIGINT NOT NULL, token_type INTEGER NOT NULL,\
             app_sandbox BOOLEAN NOT NULL, token_hash VARCHAR(255) NOT NULL,\
             PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash))"
        }
        DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoint_locks (\
             tenant_id TEXT NOT NULL, app_id INTEGER NOT NULL, token_type INTEGER NOT NULL,\
             app_sandbox BOOLEAN NOT NULL, token_hash TEXT NOT NULL,\
             PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash))"
        }
    }
}

fn create_owner_table_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoint_owners (\
             tenant_id UUID NOT NULL, app_id BIGINT NOT NULL, token_type INTEGER NOT NULL,\
             app_sandbox BOOLEAN NOT NULL, token_hash TEXT NOT NULL, user_id BIGINT NOT NULL,\
             device_id BIGINT NOT NULL,\
             PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash, user_id, device_id),\
             FOREIGN KEY (tenant_id, app_id, token_type, app_sandbox, token_hash) \
               REFERENCES device_token_endpoints (tenant_id, app_id, token_type, app_sandbox, token_hash) \
               ON DELETE CASCADE, CHECK (user_id > 0), CHECK (device_id > 0))"
        }
        DeviceTokenEndpointSqlDialect::MySql => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoint_owners (\
             tenant_id CHAR(36) NOT NULL, app_id BIGINT NOT NULL, token_type INTEGER NOT NULL,\
             app_sandbox BOOLEAN NOT NULL, token_hash VARCHAR(255) NOT NULL, user_id BIGINT NOT NULL,\
             device_id BIGINT NOT NULL,\
             PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash, user_id, device_id),\
             INDEX idx_device_token_endpoint_owners_lookup \
               (tenant_id, app_id, user_id, device_id, token_type, app_sandbox, token_hash),\
             CONSTRAINT fk_device_token_endpoint_owner_endpoint \
               FOREIGN KEY (tenant_id, app_id, token_type, app_sandbox, token_hash) \
               REFERENCES device_token_endpoints (tenant_id, app_id, token_type, app_sandbox, token_hash) \
               ON DELETE CASCADE, CHECK (user_id > 0), CHECK (device_id > 0))"
        }
        DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoint_owners (\
             tenant_id TEXT NOT NULL, app_id INTEGER NOT NULL, token_type INTEGER NOT NULL,\
             app_sandbox BOOLEAN NOT NULL, token_hash TEXT NOT NULL, user_id INTEGER NOT NULL,\
             device_id INTEGER NOT NULL,\
             PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash, user_id, device_id),\
             FOREIGN KEY (tenant_id, app_id, token_type, app_sandbox, token_hash) \
               REFERENCES device_token_endpoints (tenant_id, app_id, token_type, app_sandbox, token_hash) \
               ON DELETE CASCADE, CHECK (user_id > 0), CHECK (device_id > 0))"
        }
    }
}

fn create_outbox_table_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoint_outbox (\
             event_id UUID PRIMARY KEY, tenant_id UUID NOT NULL, app_id BIGINT NOT NULL,\
             token_type INTEGER NOT NULL, app_sandbox BOOLEAN NOT NULL, token_hash TEXT NOT NULL,\
             version BIGINT NOT NULL, kind VARCHAR(32) NOT NULL, created_at TIMESTAMPTZ NOT NULL,\
             status VARCHAR(16) NOT NULL DEFAULT 'pending', retry_count BIGINT NOT NULL DEFAULT 0,\
             next_attempt_at TIMESTAMPTZ NOT NULL, lease_owner TEXT, lease_token UUID,\
             lease_expires_at TIMESTAMPTZ, last_error TEXT, delivered_at TIMESTAMPTZ,\
             CHECK (version > 0))"
        }
        DeviceTokenEndpointSqlDialect::MySql => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoint_outbox (\
             event_id CHAR(36) PRIMARY KEY, tenant_id CHAR(36) NOT NULL, app_id BIGINT NOT NULL,\
             token_type INTEGER NOT NULL, app_sandbox BOOLEAN NOT NULL, token_hash VARCHAR(255) NOT NULL,\
             version BIGINT NOT NULL, kind VARCHAR(32) NOT NULL, created_at DATETIME(6) NOT NULL,\
             status VARCHAR(16) NOT NULL DEFAULT 'pending', retry_count BIGINT NOT NULL DEFAULT 0,\
             next_attempt_at DATETIME(6) NOT NULL, lease_owner VARCHAR(255), lease_token CHAR(36),\
             lease_expires_at DATETIME(6), last_error TEXT, delivered_at DATETIME(6),\
             CHECK (version > 0), INDEX idx_device_token_endpoint_outbox_key \
               (tenant_id, app_id, token_type, app_sandbox, token_hash, created_at))"
        }
        DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE TABLE IF NOT EXISTS device_token_endpoint_outbox (\
             event_id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, app_id INTEGER NOT NULL,\
             token_type INTEGER NOT NULL, app_sandbox BOOLEAN NOT NULL, token_hash TEXT NOT NULL,\
             version INTEGER NOT NULL, kind TEXT NOT NULL, created_at TEXT NOT NULL,\
             status TEXT NOT NULL DEFAULT 'pending', retry_count INTEGER NOT NULL DEFAULT 0,\
             next_attempt_at TEXT NOT NULL, lease_owner TEXT, lease_token TEXT,\
             lease_expires_at TEXT, last_error TEXT, delivered_at TEXT,\
             CHECK (version > 0))"
        }
    }
}

fn create_outbox_index_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres | DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE INDEX IF NOT EXISTS idx_device_token_endpoint_outbox_key ON device_token_endpoint_outbox \
             (tenant_id, app_id, token_type, app_sandbox, token_hash, created_at)"
        }
        DeviceTokenEndpointSqlDialect::MySql => unreachable!("MySQL declares the index inline"),
    }
}

fn create_retirement_audit_table_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => {
            "CREATE TABLE IF NOT EXISTS device_token_key_retirement_audit (\
             event_id UUID PRIMARY KEY, tenant_id UUID NOT NULL, app_id BIGINT NOT NULL,\
             key_version BIGINT NOT NULL, reference_count BIGINT NOT NULL DEFAULT 0,\
             created_at TIMESTAMPTZ NOT NULL, CHECK (app_id > 0), CHECK (key_version > 0),\
             CHECK (reference_count = 0))"
        }
        DeviceTokenEndpointSqlDialect::MySql => {
            "CREATE TABLE IF NOT EXISTS device_token_key_retirement_audit (\
             event_id CHAR(36) PRIMARY KEY, tenant_id CHAR(36) NOT NULL, app_id BIGINT NOT NULL,\
             key_version BIGINT NOT NULL, reference_count BIGINT NOT NULL DEFAULT 0,\
             created_at DATETIME(6) NOT NULL, CHECK (app_id > 0), CHECK (key_version > 0),\
             CHECK (reference_count = 0), INDEX idx_device_token_key_retirement_audit_scope\
               (tenant_id, app_id, key_version, created_at))"
        }
        DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE TABLE IF NOT EXISTS device_token_key_retirement_audit (\
             event_id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, app_id INTEGER NOT NULL,\
             key_version INTEGER NOT NULL, reference_count INTEGER NOT NULL DEFAULT 0,\
             created_at TEXT NOT NULL, CHECK (app_id > 0), CHECK (key_version > 0),\
             CHECK (reference_count = 0))"
        }
    }
}

fn create_retirement_audit_index_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres | DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE INDEX IF NOT EXISTS idx_device_token_key_retirement_audit_scope \
             ON device_token_key_retirement_audit (tenant_id, app_id, key_version, created_at)"
        }
        DeviceTokenEndpointSqlDialect::MySql => unreachable!("MySQL declares the index inline"),
    }
}

fn create_key_retirement_freeze_table_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => {
            "CREATE TABLE IF NOT EXISTS device_token_key_retirement_freeze (\
             tenant_id UUID NOT NULL, app_id BIGINT NOT NULL, key_version BIGINT NOT NULL,\
             generation BIGINT NOT NULL, owner TEXT NOT NULL, started_at TIMESTAMPTZ NOT NULL,\
             active BOOLEAN NOT NULL DEFAULT TRUE, PRIMARY KEY (tenant_id, app_id, key_version),\
             CHECK (app_id > 0), CHECK (key_version > 0), CHECK (generation > 0),\
             CHECK (length(owner) BETWEEN 1 AND 255))"
        }
        DeviceTokenEndpointSqlDialect::MySql => {
            "CREATE TABLE IF NOT EXISTS device_token_key_retirement_freeze (\
             tenant_id CHAR(36) NOT NULL, app_id BIGINT NOT NULL, key_version BIGINT NOT NULL,\
             generation BIGINT NOT NULL, owner VARCHAR(255) NOT NULL, started_at DATETIME(6) NOT NULL,\
             active BOOLEAN NOT NULL DEFAULT TRUE, PRIMARY KEY (tenant_id, app_id, key_version),\
             CHECK (app_id > 0), CHECK (key_version > 0), CHECK (generation > 0))"
        }
        DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE TABLE IF NOT EXISTS device_token_key_retirement_freeze (\
             tenant_id TEXT NOT NULL, app_id INTEGER NOT NULL, key_version INTEGER NOT NULL,\
             generation INTEGER NOT NULL, owner TEXT NOT NULL, started_at TEXT NOT NULL,\
             active INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (tenant_id, app_id, key_version),\
             CHECK (app_id > 0), CHECK (key_version > 0), CHECK (generation > 0),\
             CHECK (length(owner) BETWEEN 1 AND 255), CHECK (active IN (0, 1)))"
        }
    }
}

fn select_key_retirement_freeze_generation_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "SELECT generation FROM device_token_key_retirement_freeze WHERE tenant_id = {} \
         AND app_id = {} AND key_version = {}",
        tenant_id_placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
    )
}

fn select_active_key_retirement_freeze_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    let active = if dialect == DeviceTokenEndpointSqlDialect::Postgres {
        "TRUE"
    } else {
        "1"
    };
    format!(
        "SELECT generation FROM device_token_key_retirement_freeze WHERE tenant_id = {} \
         AND app_id = {} AND key_version = {} AND active = {active}",
        tenant_id_placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
    )
}

fn upsert_key_retirement_freeze_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    let active = if dialect == DeviceTokenEndpointSqlDialect::Postgres {
        "TRUE"
    } else {
        "1"
    };
    let values = format!(
        "({}, {}, {}, {}, {}, {}, {active})",
        tenant_id_placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
        placeholder(dialect, 4),
        placeholder(dialect, 5),
        time_placeholder(dialect, 6),
    );
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres | DeviceTokenEndpointSqlDialect::Sqlite => format!(
            "INSERT INTO device_token_key_retirement_freeze \
             (tenant_id, app_id, key_version, generation, owner, started_at, active) VALUES {values} \
             ON CONFLICT (tenant_id, app_id, key_version) DO UPDATE SET generation = excluded.generation,\
             owner = excluded.owner, started_at = excluded.started_at, active = excluded.active"
        ),
        DeviceTokenEndpointSqlDialect::MySql => format!(
            "INSERT INTO device_token_key_retirement_freeze \
             (tenant_id, app_id, key_version, generation, owner, started_at, active) VALUES {values} \
             ON DUPLICATE KEY UPDATE generation = VALUES(generation), owner = VALUES(owner),\
             started_at = VALUES(started_at), active = VALUES(active)"
        ),
    }
}

fn release_key_retirement_freeze_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "UPDATE device_token_key_retirement_freeze SET active = {} WHERE owner = {} AND started_at = {} \
         AND generation = {} AND tenant_id = {} AND app_id = {} AND key_version = {} AND active = {}",
        if dialect == DeviceTokenEndpointSqlDialect::Postgres { "FALSE" } else { "0" },
        placeholder(dialect, 1),
        time_placeholder(dialect, 2),
        placeholder(dialect, 3),
        tenant_id_placeholder(dialect, 4),
        placeholder(dialect, 5),
        placeholder(dialect, 6),
        if dialect == DeviceTokenEndpointSqlDialect::Postgres { "TRUE" } else { "1" },
    )
}

fn insert_retirement_audit_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "INSERT INTO device_token_key_retirement_audit \
         (event_id, tenant_id, app_id, key_version, reference_count, created_at) \
         VALUES ({}, {}, {}, {}, {}, {})",
        placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
        placeholder(dialect, 4),
        placeholder(dialect, 5),
        placeholder(dialect, 6),
    )
}

fn list_retirement_audits_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    let event_id = match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => "event_id::text",
        DeviceTokenEndpointSqlDialect::MySql => "CAST(event_id AS CHAR)",
        DeviceTokenEndpointSqlDialect::Sqlite => "event_id",
    };
    let tenant_id = match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => "tenant_id::text",
        DeviceTokenEndpointSqlDialect::MySql => "CAST(tenant_id AS CHAR)",
        DeviceTokenEndpointSqlDialect::Sqlite => "tenant_id",
    };
    let created_at = match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => "created_at::text",
        DeviceTokenEndpointSqlDialect::MySql => "CAST(created_at AS CHAR)",
        DeviceTokenEndpointSqlDialect::Sqlite => "created_at",
    };
    format!(
        "SELECT {event_id} AS event_id, {tenant_id} AS tenant_id, app_id, key_version, \
         reference_count, {created_at} AS created_at \
         FROM device_token_key_retirement_audit WHERE tenant_id = {} AND app_id = {} \
         AND key_version = {} ORDER BY created_at",
        tenant_id_placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
    )
}

fn create_owner_lookup_index_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres | DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE INDEX IF NOT EXISTS idx_device_token_endpoint_owners_lookup ON device_token_endpoint_owners \
             (tenant_id, app_id, user_id, device_id, token_type, app_sandbox, token_hash)"
        }
        DeviceTokenEndpointSqlDialect::MySql => unreachable!("MySQL declares the index inline"),
    }
}

fn create_token_key_version_index_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres | DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE INDEX IF NOT EXISTS idx_device_token_endpoints_token_key_version ON device_token_endpoints \
             (tenant_id, app_id, token_key_version)"
        }
        DeviceTokenEndpointSqlDialect::MySql => unreachable!("MySQL declares the index inline"),
    }
}

fn create_secret_key_version_index_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres | DeviceTokenEndpointSqlDialect::Sqlite => {
            "CREATE INDEX IF NOT EXISTS idx_device_token_endpoints_secret_key_version ON device_token_endpoints \
             (tenant_id, app_id, secret_key_version)"
        }
        DeviceTokenEndpointSqlDialect::MySql => unreachable!("MySQL declares the index inline"),
    }
}

fn placeholder(dialect: DeviceTokenEndpointSqlDialect, position: usize) -> String {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => format!("${position}"),
        DeviceTokenEndpointSqlDialect::MySql | DeviceTokenEndpointSqlDialect::Sqlite => "?".into(),
    }
}

fn tenant_id_placeholder(dialect: DeviceTokenEndpointSqlDialect, position: usize) -> String {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => format!("${position}::uuid"),
        DeviceTokenEndpointSqlDialect::MySql | DeviceTokenEndpointSqlDialect::Sqlite => {
            placeholder(dialect, position)
        }
    }
}

fn tenant_id_text_select(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => "tenant_id::text AS tenant_id",
        DeviceTokenEndpointSqlDialect::MySql | DeviceTokenEndpointSqlDialect::Sqlite => "tenant_id",
    }
}

fn time_placeholder(dialect: DeviceTokenEndpointSqlDialect, position: usize) -> String {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => format!("${position}::timestamptz"),
        DeviceTokenEndpointSqlDialect::MySql | DeviceTokenEndpointSqlDialect::Sqlite => {
            placeholder(dialect, position)
        }
    }
}

fn endpoint_condition(dialect: DeviceTokenEndpointSqlDialect, first: usize) -> String {
    format!(
        "tenant_id = {} AND app_id = {} AND token_type = {} AND app_sandbox = {} AND token_hash = {}",
        tenant_id_placeholder(dialect, first),
        placeholder(dialect, first + 1),
        placeholder(dialect, first + 2),
        placeholder(dialect, first + 3),
        placeholder(dialect, first + 4),
    )
}

fn endpoint_select_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => {
            "SELECT tenant_id::text AS tenant_id, app_id, token_type, app_sandbox, token_hash, encrypted_token,\
             token_key_version, encrypted_secret, secret_key_version, no_muted, version, created_at::text AS created_at, updated_at::text AS updated_at \
             FROM device_token_endpoints"
        }
        DeviceTokenEndpointSqlDialect::MySql => {
            "SELECT tenant_id, app_id, token_type, app_sandbox, token_hash, encrypted_token, token_key_version, encrypted_secret, secret_key_version,\
             no_muted, version, CAST(created_at AS CHAR) AS created_at, CAST(updated_at AS CHAR) AS updated_at \
             FROM device_token_endpoints"
        }
        DeviceTokenEndpointSqlDialect::Sqlite => {
            "SELECT tenant_id, app_id, token_type, app_sandbox, token_hash, encrypted_token, token_key_version, encrypted_secret, secret_key_version,\
             no_muted, version, created_at, updated_at FROM device_token_endpoints"
        }
    }
}

fn upsert_endpoint_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    let values = format!(
        "({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {})",
        tenant_id_placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
        placeholder(dialect, 4),
        placeholder(dialect, 5),
        placeholder(dialect, 6),
        placeholder(dialect, 7),
        placeholder(dialect, 8),
        placeholder(dialect, 9),
        placeholder(dialect, 10),
        placeholder(dialect, 11),
        time_placeholder(dialect, 12),
        time_placeholder(dialect, 13),
    );
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres | DeviceTokenEndpointSqlDialect::Sqlite => format!(
            "INSERT INTO device_token_endpoints \
             (tenant_id, app_id, token_type, app_sandbox, token_hash, encrypted_token, token_key_version, encrypted_secret, secret_key_version,\
              no_muted, version, created_at, updated_at) VALUES {values} \
             ON CONFLICT (tenant_id, app_id, token_type, app_sandbox, token_hash) \
             DO UPDATE SET encrypted_token = excluded.encrypted_token, token_key_version = excluded.token_key_version,\
               encrypted_secret = excluded.encrypted_secret, secret_key_version = excluded.secret_key_version, no_muted = excluded.no_muted,\
               version = excluded.version, updated_at = excluded.updated_at"
        ),
        DeviceTokenEndpointSqlDialect::MySql => format!(
            "INSERT INTO device_token_endpoints \
             (tenant_id, app_id, token_type, app_sandbox, token_hash, encrypted_token, token_key_version, encrypted_secret, secret_key_version,\
              no_muted, version, created_at, updated_at) VALUES {values} \
             ON DUPLICATE KEY UPDATE encrypted_token = VALUES(encrypted_token), token_key_version = VALUES(token_key_version),\
               encrypted_secret = VALUES(encrypted_secret), secret_key_version = VALUES(secret_key_version), no_muted = VALUES(no_muted),\
               version = VALUES(version), updated_at = VALUES(updated_at)"
        ),
    }
}

fn upsert_endpoint_lock_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    let values = format!(
        "({}, {}, {}, {}, {})",
        tenant_id_placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
        placeholder(dialect, 4),
        placeholder(dialect, 5),
    );
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres | DeviceTokenEndpointSqlDialect::Sqlite => {
            format!(
                "INSERT INTO device_token_endpoint_locks \
                 (tenant_id, app_id, token_type, app_sandbox, token_hash) VALUES {values} \
                 ON CONFLICT (tenant_id, app_id, token_type, app_sandbox, token_hash) DO NOTHING"
            )
        }
        DeviceTokenEndpointSqlDialect::MySql => format!(
            "INSERT INTO device_token_endpoint_locks \
             (tenant_id, app_id, token_type, app_sandbox, token_hash) VALUES {values} \
             ON DUPLICATE KEY UPDATE token_hash = token_hash"
        ),
    }
}

fn delete_owners_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "DELETE FROM device_token_endpoint_owners WHERE {}",
        endpoint_condition(dialect, 1)
    )
}

fn delete_endpoint_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "DELETE FROM device_token_endpoints WHERE {}",
        endpoint_condition(dialect, 1)
    )
}

fn delete_endpoint_lock_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "DELETE FROM device_token_endpoint_locks WHERE {}",
        endpoint_condition(dialect, 1)
    )
}

fn update_endpoint_version_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "UPDATE device_token_endpoints SET version = {}, updated_at = {} WHERE {}",
        placeholder(dialect, 1),
        time_placeholder(dialect, 2),
        endpoint_condition(dialect, 3),
    )
}

fn update_endpoint_material_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "UPDATE device_token_endpoints SET encrypted_token = {}, token_key_version = {}, encrypted_secret = {}, secret_key_version = {}, version = {}, updated_at = {} WHERE {} AND version = {}",
        placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
        placeholder(dialect, 4),
        placeholder(dialect, 5),
        time_placeholder(dialect, 6),
        endpoint_condition(dialect, 7),
        placeholder(dialect, 12),
    )
}

fn insert_owner_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "INSERT INTO device_token_endpoint_owners \
         (tenant_id, app_id, token_type, app_sandbox, token_hash, user_id, device_id) \
         VALUES ({}, {}, {}, {}, {}, {}, {})",
        tenant_id_placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
        placeholder(dialect, 4),
        placeholder(dialect, 5),
        placeholder(dialect, 6),
        placeholder(dialect, 7),
    )
}

fn insert_outbox_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    let event_id = match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => "$1::uuid".into(),
        DeviceTokenEndpointSqlDialect::MySql | DeviceTokenEndpointSqlDialect::Sqlite => {
            placeholder(dialect, 1)
        }
    };
    format!(
        "INSERT INTO device_token_endpoint_outbox \
         (event_id, tenant_id, app_id, token_type, app_sandbox, token_hash, version, kind, created_at,\
          status, retry_count, next_attempt_at) \
         VALUES ({event_id}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {})",
        tenant_id_placeholder(dialect, 2),
        placeholder(dialect, 3),
        placeholder(dialect, 4),
        placeholder(dialect, 5),
        placeholder(dialect, 6),
        placeholder(dialect, 7),
        placeholder(dialect, 8),
        time_placeholder(dialect, 9),
        placeholder(dialect, 10),
        placeholder(dialect, 11),
        time_placeholder(dialect, 12),
    )
}

fn list_outbox_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    let select = match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => {
            "SELECT event_id::text AS event_id, tenant_id::text AS tenant_id, app_id, token_type,\
             app_sandbox, token_hash, version, kind, created_at::text AS created_at, status, retry_count,\
             next_attempt_at::text AS next_attempt_at, lease_owner, lease_token::text AS lease_token,\
             lease_expires_at::text AS lease_expires_at, last_error, delivered_at::text AS delivered_at \
             FROM device_token_endpoint_outbox"
        }
        DeviceTokenEndpointSqlDialect::MySql => {
            "SELECT event_id, tenant_id, app_id, token_type, app_sandbox, token_hash, version, kind,\
             CAST(created_at AS CHAR) AS created_at, status, retry_count,\
             CAST(next_attempt_at AS CHAR) AS next_attempt_at, lease_owner, lease_token,\
             CAST(lease_expires_at AS CHAR) AS lease_expires_at, last_error,\
             CAST(delivered_at AS CHAR) AS delivered_at FROM device_token_endpoint_outbox"
        }
        DeviceTokenEndpointSqlDialect::Sqlite => {
            "SELECT event_id, tenant_id, app_id, token_type, app_sandbox, token_hash, version, kind,\
             created_at, status, retry_count, next_attempt_at, lease_owner, lease_token,\
             lease_expires_at, last_error, delivered_at FROM device_token_endpoint_outbox"
        }
    };
    format!(
        "{select} WHERE {} ORDER BY created_at, event_id",
        endpoint_condition(dialect, 1)
    )
}

fn outbox_claim_select_sql(dialect: DeviceTokenEndpointSqlDialect, scoped: bool) -> String {
    let now_pending = time_placeholder(dialect, 1);
    let now_leased = time_placeholder(dialect, 2);
    let limit = placeholder(dialect, 3);
    let lock = if dialect == DeviceTokenEndpointSqlDialect::Sqlite {
        ""
    } else {
        " FOR UPDATE SKIP LOCKED"
    };
    let scope = if scoped {
        " AND EXISTS (SELECT 1 FROM unnest($4::uuid[], $5::bigint[]) AS hosts(tenant_id, app_id) \
         WHERE hosts.tenant_id = device_token_endpoint_outbox.tenant_id \
           AND hosts.app_id = device_token_endpoint_outbox.app_id)"
    } else {
        ""
    };
    format!(
        "{} WHERE ((status = 'pending' AND next_attempt_at <= {now_pending}) \
         OR (status = 'leased' AND lease_expires_at <= {now_leased})){scope} \
         ORDER BY created_at, event_id LIMIT {limit}{lock}",
        outbox_select_sql(dialect)
    )
}

fn outbox_claim_update_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "UPDATE device_token_endpoint_outbox SET status = 'leased', lease_owner = {}, \
         lease_token = {}, lease_expires_at = {} \
         WHERE event_id = {} AND ((status = 'pending' AND next_attempt_at <= {}) \
         OR (status = 'leased' AND lease_expires_at <= {}))",
        placeholder(dialect, 1),
        lease_token_placeholder(dialect, 2),
        time_placeholder(dialect, 3),
        outbox_event_id_placeholder(dialect, 4),
        time_placeholder(dialect, 5),
        time_placeholder(dialect, 6),
    )
}

fn outbox_mark_delivered_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "UPDATE device_token_endpoint_outbox SET status = 'delivered', delivered_at = {}, \
         lease_owner = NULL, lease_token = NULL, lease_expires_at = NULL \
         WHERE event_id = {} AND status = 'leased' AND lease_owner = {} AND lease_token = {}",
        time_placeholder(dialect, 1),
        outbox_event_id_placeholder(dialect, 2),
        placeholder(dialect, 3),
        lease_token_placeholder(dialect, 4),
    )
}

fn outbox_mark_failed_sql(dialect: DeviceTokenEndpointSqlDialect) -> String {
    format!(
        "UPDATE device_token_endpoint_outbox SET status = 'pending', retry_count = retry_count + 1, \
         next_attempt_at = {}, lease_owner = NULL, lease_token = NULL, lease_expires_at = NULL, \
         last_error = {} WHERE event_id = {} AND status = 'leased' AND lease_owner = {} AND lease_token = {}",
        time_placeholder(dialect, 1),
        placeholder(dialect, 2),
        outbox_event_id_placeholder(dialect, 3),
        placeholder(dialect, 4),
        lease_token_placeholder(dialect, 5),
    )
}

fn outbox_select_sql(dialect: DeviceTokenEndpointSqlDialect) -> &'static str {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => {
            "SELECT event_id::text AS event_id, tenant_id::text AS tenant_id, app_id, token_type,\
             app_sandbox, token_hash, version, kind, created_at::text AS created_at, status, retry_count,\
             next_attempt_at::text AS next_attempt_at, lease_owner, lease_token::text AS lease_token,\
             lease_expires_at::text AS lease_expires_at, last_error, delivered_at::text AS delivered_at \
             FROM device_token_endpoint_outbox"
        }
        DeviceTokenEndpointSqlDialect::MySql => {
            "SELECT event_id, tenant_id, app_id, token_type, app_sandbox, token_hash, version, kind,\
             CAST(created_at AS CHAR) AS created_at, status, retry_count,\
             CAST(next_attempt_at AS CHAR) AS next_attempt_at, lease_owner, lease_token,\
             CAST(lease_expires_at AS CHAR) AS lease_expires_at, last_error,\
             CAST(delivered_at AS CHAR) AS delivered_at FROM device_token_endpoint_outbox"
        }
        DeviceTokenEndpointSqlDialect::Sqlite => {
            "SELECT event_id, tenant_id, app_id, token_type, app_sandbox, token_hash, version, kind,\
             created_at, status, retry_count, next_attempt_at, lease_owner, lease_token,\
             lease_expires_at, last_error, delivered_at FROM device_token_endpoint_outbox"
        }
    }
}

fn outbox_event_id_placeholder(dialect: DeviceTokenEndpointSqlDialect, index: usize) -> String {
    match dialect {
        DeviceTokenEndpointSqlDialect::Postgres => format!("${index}::uuid"),
        DeviceTokenEndpointSqlDialect::MySql | DeviceTokenEndpointSqlDialect::Sqlite => {
            placeholder(dialect, index)
        }
    }
}

fn lease_token_placeholder(dialect: DeviceTokenEndpointSqlDialect, index: usize) -> String {
    outbox_event_id_placeholder(dialect, index)
}

fn outbox_row(row: OutboxRow) -> Result<DeviceTokenEndpointOutboxEntity, EndpointStoreError> {
    let kind = match row.kind.as_str() {
        "registered" => DeviceTokenEndpointOutboxKind::Registered,
        "owner_set_replaced" => DeviceTokenEndpointOutboxKind::OwnerSetReplaced,
        "owner_removed" => DeviceTokenEndpointOutboxKind::OwnerRemoved,
        "endpoint_removed" => DeviceTokenEndpointOutboxKind::EndpointRemoved,
        "reencrypted" => DeviceTokenEndpointOutboxKind::Reencrypted,
        other => {
            return Err(EndpointStoreError::Serialization(format!(
                "unknown outbox kind: {other}"
            )))
        }
    };
    let version = u64::try_from(row.version)
        .map_err(|_| EndpointStoreError::Serialization("invalid outbox version".into()))?;
    let retry_count = u32::try_from(row.retry_count)
        .map_err(|_| EndpointStoreError::Serialization("invalid outbox retry count".into()))?;
    let key = DeviceTokenEndpointKey {
        tenant_id: row
            .tenant_id
            .parse()
            .map_err(|error: uuid::Error| EndpointStoreError::Serialization(error.to_string()))?,
        app_id: row.app_id,
        token_type: row.token_type,
        app_sandbox: row.app_sandbox,
        token_hash: row.token_hash,
    };
    key.validate().map_err(EndpointStoreError::Serialization)?;
    Ok(DeviceTokenEndpointOutboxEntity {
        event_id: row
            .event_id
            .parse()
            .map_err(|error: uuid::Error| EndpointStoreError::Serialization(error.to_string()))?,
        key,
        version,
        kind,
        status: DeviceTokenEndpointOutboxStatus::parse(&row.status)?,
        retry_count,
        next_attempt_at: parse_time(&row.next_attempt_at)?,
        lease_owner: row.lease_owner,
        lease_token: row
            .lease_token
            .as_deref()
            .map(|value| {
                value.parse().map_err(|error: uuid::Error| {
                    EndpointStoreError::Serialization(error.to_string())
                })
            })
            .transpose()?,
        lease_expires_at: row
            .lease_expires_at
            .as_deref()
            .map(parse_time)
            .transpose()?,
        last_error: row.last_error,
        created_at: parse_time(&row.created_at)?,
        delivered_at: row.delivered_at.as_deref().map(parse_time).transpose()?,
    })
}

fn outbox_kind_name(kind: DeviceTokenEndpointOutboxKind) -> &'static str {
    match kind {
        DeviceTokenEndpointOutboxKind::Registered => "registered",
        DeviceTokenEndpointOutboxKind::OwnerSetReplaced => "owner_set_replaced",
        DeviceTokenEndpointOutboxKind::OwnerRemoved => "owner_removed",
        DeviceTokenEndpointOutboxKind::EndpointRemoved => "endpoint_removed",
        DeviceTokenEndpointOutboxKind::Reencrypted => "reencrypted",
    }
}

fn parse_time(value: &str) -> Result<DateTime<Utc>, EndpointStoreError> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .or_else(|_| {
            DateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f%#z")
                .map(|time| time.with_timezone(&Utc))
        })
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f")
                .map(|time| time.and_utc())
        })
        .map_err(|error| EndpointStoreError::Serialization(error.to_string()))
}

fn join_error(error: tokio::task::JoinError) -> EndpointStoreError {
    EndpointStoreError::Internal(error.to_string())
}

#[cfg(feature = "push-tokens")]
#[async_trait::async_trait]
impl super::token_registration::DeviceTokenMutations for PostgresDeviceTokenEndpoints {
    type Error = EndpointStoreError;

    /// Registers or updates one physical endpoint.
    async fn register(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, Self::Error> {
        Self::register(self, request).await
    }

    /// Atomically replaces older endpoint bindings in the authenticated device slot.
    async fn register_for_device(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, Self::Error> {
        Self::register_for_device(self, request).await
    }

    /// Returns the current endpoint for a complete scoped key.
    async fn find(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Option<DeviceTokenEndpoint>, Self::Error> {
        Self::find(self, key).await
    }

    /// Returns the endpoints for exactly one authenticated owner.
    async fn list_for_owner(
        &self,
        scope: &DeviceTokenEndpointOwnerScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, Self::Error> {
        Self::list_for_owner(self, scope).await
    }

    /// Removes one owner under the snapshot and version fence.
    async fn unregister(
        &self,
        key: &DeviceTokenEndpointKey,
        caller: DeviceTokenOwnerRelation,
        owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
        expected_version: Option<u64>,
    ) -> Result<bool, Self::Error> {
        Self::unregister(self, key, caller, owner_snapshot, expected_version).await
    }
}

#[cfg(feature = "push-tokens")]
#[async_trait::async_trait]
impl super::endpoint_outbox::DeviceTokenOutboxStore for PostgresDeviceTokenEndpoints {
    /// Claims a due batch with a transaction-local worker role.
    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, Self::Error> {
        Self::claim_due(self, lease_owner, now, lease_duration, limit).await
    }

    /// Reschedules work while the dispatcher still holds its lease.
    async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), Self::Error> {
        Self::mark_delivery_failed(
            self,
            event_id,
            lease_owner,
            lease_token,
            error,
            next_attempt_at,
        )
        .await
    }

    /// Acknowledges delivery using the current lease capability.
    async fn mark_delivered(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), Self::Error> {
        Self::mark_delivered(self, event_id, lease_owner, lease_token).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PostgreSQL endpoint times keep six fractional digits even on nanosecond clocks.
    #[test]
    fn should_normalize_endpoint_write_time_to_postgres_precision() {
        let sampled = "2026-12-01T00:54:09.449088942Z".parse().unwrap();
        let stored: DateTime<Utc> = "2026-12-01T00:54:09.449088Z".parse().unwrap();
        assert_eq!(endpoint_write_time(sampled), stored);
    }

    #[test]
    fn should_separate_postgres_outbox_projection_from_source_when_claiming_due() {
        let sql = outbox_claim_select_sql(DeviceTokenEndpointSqlDialect::Postgres, false);

        assert!(
            sql.contains("delivered_at::text AS delivered_at FROM device_token_endpoint_outbox")
        );
    }
}
