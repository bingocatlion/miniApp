//! SQL implementation of refresh sessions and the SQLite authorization outbox.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text, Uuid as SqlUuid};
use uuid::Uuid;

use super::{host_app::RedactedBind, SystemScope, TenantTx};

use crate::db::DbPool;
use crate::repository::{
    auth_refresh_session_repository_slow_query_threshold,
    log_auth_refresh_session_repository_slow_operation, AuthRefreshSessionEntity,
    AuthRefreshSessionFilter, AuthRefreshSessionRepository, AuthSessionOutboxEntity,
    AuthSessionOutboxEventKind, AuthSessionOutboxPayload, AuthSessionOutboxRepository,
    AuthSessionOutboxStatus, AuthSessionScope, DevicePushTokenScope, NewAuthRefreshSessionEntity,
    PagedResult, Pagination, RepositoryError,
};

#[derive(Debug, diesel::QueryableByName)]
struct RefreshRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    token_hash: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    tenant_id: String,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    app_id: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    user_id: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    device_id: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    protocol_session_id: i64,
    #[diesel(sql_type = diesel::sql_types::Text)]
    auth_session_id: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    token_prefix: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    client_ip: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    user_agent: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    platform_id: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Text)]
    created_at: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    last_seen_at: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    expires_at: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    revoked_at: Option<String>,
}

#[derive(Debug, diesel::QueryableByName)]
struct OutboxRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    event_id: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    tenant_id: String,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    app_id: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    user_id: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    device_id: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    protocol_session_id: i64,
    #[diesel(sql_type = diesel::sql_types::Text)]
    auth_session_id: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    event_kind: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    payload_reason: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    status: String,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    retry_count: i32,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    next_attempt_at_ms: i64,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    lease_owner: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    lease_token: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
    lease_expires_at_ms: Option<i64>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    last_error: Option<String>,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    created_at_ms: i64,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
    delivered_at_ms: Option<i64>,
}

#[derive(Debug, diesel::QueryableByName)]
struct IndexCountRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct RefreshTenant {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
}

#[derive(QueryableByName)]
struct RefreshKey {
    #[diesel(embed)]
    tenant: RefreshTenant,
    #[diesel(sql_type = Text)]
    token_hash: String,
}

/// SQL dialect selected by the configured runtime database backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthRefreshSessionSqlDialect {
    Postgres,
    MySql,
    Sqlite,
}

/// SQL-backed refresh session repository.
pub struct DieselAuthRefreshSessionRepository {
    pool: DbPool,
    dialect: AuthRefreshSessionSqlDialect,
}

impl DieselAuthRefreshSessionRepository {
    pub fn new(pool: DbPool) -> Self {
        Self::new_with_dialect(pool, AuthRefreshSessionSqlDialect::Postgres)
    }
    pub fn new_mysql(pool: DbPool) -> Self {
        Self::new_with_dialect(pool, AuthRefreshSessionSqlDialect::MySql)
    }
    pub fn new_sqlite(pool: DbPool) -> Self {
        Self::new_with_dialect(pool, AuthRefreshSessionSqlDialect::Sqlite)
    }
    fn new_with_dialect(pool: DbPool, dialect: AuthRefreshSessionSqlDialect) -> Self {
        Self { pool, dialect }
    }
    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        operation: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started = std::time::Instant::now();
        let result = operation.await;
        log_auth_refresh_session_repository_slow_operation(
            "diesel",
            op_name,
            started.elapsed(),
            auth_refresh_session_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl AuthRefreshSessionRepository for DieselAuthRefreshSessionRepository {
    async fn upsert(
        &self,
        session: NewAuthRefreshSessionEntity,
    ) -> Result<AuthRefreshSessionEntity, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.diesel.upsert",
            async move {
                let pool = self.pool.clone();
                let dialect = self.dialect;
                tokio::task::spawn_blocking(move || {
                    let mut c = pool.get()?;
                    ensure_schema(&mut c, dialect)?;
                    let hash = session.token_hash.clone();
                    let tenant = session.tenant_id;
                    in_refresh_tenant(&mut c, dialect, tenant, |c| {
                        upsert(c, dialect, session)?;
                        let row = if dialect == AuthRefreshSessionSqlDialect::Postgres {
                            load_refresh_key(c, tenant, &hash, None)?
                        } else {
                            load_all(c, dialect)?
                                .into_iter()
                                .find(|row| row.token_hash == hash)
                        };
                        row.map(refresh_entity).transpose()?.ok_or_else(|| {
                            RepositoryError::NotFound(
                                "refresh session was not found after upsert".into(),
                            )
                        })
                    })
                })
                .await
                .map_err(join_error)?
            },
        )
        .await
    }
    async fn touch(&self, token_hash: &str) -> Result<bool, RepositoryError> {
        self.simple_bool(
            "auth_refresh_session_repository.diesel.touch",
            token_hash.to_string(),
            touch_sql,
        )
        .await
    }
    async fn revoke_by_hash(&self, token_hash: &str) -> Result<bool, RepositoryError> {
        self.simple_bool(
            "auth_refresh_session_repository.diesel.revoke_by_hash",
            token_hash.to_string(),
            revoke_hash_sql,
        )
        .await
    }
    async fn revoke_for_user(&self, user_id: i64) -> Result<usize, RepositoryError> {
        self.observe_slow_query(
            "auth_refresh_session_repository.diesel.revoke_for_user",
            async move {
                let pool = self.pool.clone();
                let dialect = self.dialect;
                tokio::task::spawn_blocking(move || {
                    let mut c = pool.get()?;
                    ensure_schema(&mut c, dialect)?;
                    if dialect == AuthRefreshSessionSqlDialect::Postgres {
                        let Some(tenant) = locate_refresh_user(&mut c, user_id)? else {
                            return Ok(0);
                        };
                        TenantTx::run(&mut c, tenant, |c| {
                            Ok(diesel::sql_query(revoke_user_sql(dialect))
                                .bind::<BigInt, _>(user_id)
                                .bind::<SqlUuid, _>(tenant)
                                .execute(c)?)
                        })
                    } else {
                        Ok(diesel::sql_query(revoke_user_sql(dialect))
                            .bind::<BigInt, _>(user_id)
                            .execute(&mut c)?)
                    }
                })
                .await
                .map_err(join_error)?
            },
        )
        .await
    }
    async fn find_active_by_scope(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        let scope = scope.clone();
        tokio::task::spawn_blocking(move || {
            let mut c = pool.get()?;
            ensure_schema(&mut c, dialect)?;
            in_refresh_tenant(&mut c, dialect, scope.tenant_id, |c| {
                load_scope(c, dialect, &scope, true)
            })
        })
        .await
        .map_err(join_error)?
    }
    async fn validate_active(&self, scope: &AuthSessionScope) -> Result<bool, RepositoryError> {
        Ok(self.find_active_by_scope(scope).await?.is_some())
    }

    /// Checks the active-device index without loading other accounts' refresh sessions.
    async fn has_active_device_owner(
        &self,
        scope: &DevicePushTokenScope,
    ) -> Result<bool, RepositoryError> {
        use diesel::sql_types::{BigInt, Bool, Text};

        #[derive(QueryableByName)]
        struct DeviceOwnerStatus {
            #[diesel(sql_type = Bool)]
            active: bool,
        }

        scope.validate().map_err(RepositoryError::Validation)?;
        if self.dialect != AuthRefreshSessionSqlDialect::Postgres {
            return Err(RepositoryError::Configuration(
                "active device owner SQL lookup requires PostgreSQL".into(),
            ));
        }
        let pool = self.pool.clone();
        let scope = scope.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            TenantTx::run(&mut connection, scope.tenant_id, |conn| {
                let status: DeviceOwnerStatus = diesel::sql_query(
                    "SELECT EXISTS(SELECT 1 FROM public.auth_refresh_sessions
                 WHERE tenant_id = $1::uuid AND app_id = $2 AND device_id = $3 AND user_id = $4
                   AND revoked_at IS NULL AND expires_at > now()) AS active",
                )
                .bind::<Text, _>(scope.tenant_id.to_string())
                .bind::<BigInt, _>(scope.app_id)
                .bind::<BigInt, _>(scope.device_id)
                .bind::<BigInt, _>(scope.user_id)
                .get_result(conn)?;
                Ok(status.active)
            })
        })
        .await
        .map_err(join_error)?
    }
    async fn revoke_current_session(
        &self,
        scope: &AuthSessionScope,
        _reason: &str,
    ) -> Result<bool, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        let scope = scope.clone();
        tokio::task::spawn_blocking(move || {
            let mut c = pool.get()?;
            ensure_schema(&mut c, dialect)?;
            in_refresh_tenant(&mut c, dialect, scope.tenant_id, |c| {
                revoke_scope(c, dialect, &scope)
            })
        })
        .await
        .map_err(join_error)?
    }
    async fn get_by_token_prefix(
        &self,
        prefix: &str,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        let pool = self.pool.clone();
        let dialect = self.dialect;
        let prefix = prefix.to_string();
        self.observe_slow_query(
            "auth_refresh_session_repository.diesel.get_by_token_prefix",
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut c = pool.get()?;
                    ensure_schema(&mut c, dialect)?;
                    if dialect == AuthRefreshSessionSqlDialect::Postgres {
                        let Some(key) = locate_refresh(&mut c, &prefix, true)? else {
                            return Ok(None);
                        };
                        return TenantTx::run(&mut c, key.tenant.tenant_id, |c| {
                            load_refresh_key(
                                c,
                                key.tenant.tenant_id,
                                &key.token_hash,
                                Some(&prefix),
                            )?
                            .map(refresh_entity)
                            .transpose()
                        });
                    }
                    let mut v = load_all(&mut c, dialect)?
                        .into_iter()
                        .filter(|r| r.token_prefix == prefix || r.token_hash.starts_with(&prefix))
                        .map(refresh_entity)
                        .collect::<Result<Vec<_>, _>>()?;
                    if v.len() > 1 {
                        return Err(RepositoryError::Query(
                            "refresh session identifier is ambiguous".to_string(),
                        ));
                    }
                    Ok(v.pop())
                })
                .await
                .map_err(join_error)?
            },
        )
        .await
    }
    async fn list(
        &self,
        filter: AuthRefreshSessionFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<AuthRefreshSessionEntity>, RepositoryError> {
        let pool = self.pool.clone();
        let dialect = self.dialect;
        self.observe_slow_query("auth_refresh_session_repository.diesel.list", async move {
            tokio::task::spawn_blocking(move || {
                let mut c = pool.get()?;
                ensure_schema(&mut c, dialect)?;
                let rows = match (dialect, filter.tenant_id) {
                    (AuthRefreshSessionSqlDialect::Postgres, Some(tenant)) => {
                        TenantTx::run(&mut c, tenant, |c| {
                            Ok(diesel::sql_query(format!(
                                "{} WHERE tenant_id=$1 ORDER BY last_seen_at DESC",
                                select_sql(dialect)
                            ))
                            .bind::<SqlUuid, _>(tenant)
                            .load::<RefreshRow>(c)?)
                        })?
                    }
                    (AuthRefreshSessionSqlDialect::Postgres, None) => {
                        TenantTx::run_system(&mut c, SystemScope::OpsReadonly, |c| {
                            load_all(c, dialect)
                        })?
                    }
                    _ => load_all(&mut c, dialect)?,
                };
                let mut v = rows
                    .into_iter()
                    .map(refresh_entity)
                    .collect::<Result<Vec<_>, _>>()?;
                apply_filter(&mut v, filter);
                v.sort_by_key(|item| std::cmp::Reverse(item.last_seen_at));
                let page = pagination.page.max(1);
                let size = pagination.page_size.max(1);
                let total = v.len() as i64;
                let items = v
                    .into_iter()
                    .skip(((page - 1) * size) as usize)
                    .take(size as usize)
                    .collect();
                Ok(PagedResult::new(items, total, &Pagination::new(page, size)))
            })
            .await
            .map_err(join_error)?
        })
        .await
    }
}

impl DieselAuthRefreshSessionRepository {
    async fn simple_bool(
        &self,
        name: &'static str,
        value: String,
        sql: fn(AuthRefreshSessionSqlDialect) -> &'static str,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query(name, async move {
            let pool = self.pool.clone();
            let dialect = self.dialect;
            tokio::task::spawn_blocking(move || {
                let mut c = pool.get()?;
                ensure_schema(&mut c, dialect)?;
                if dialect == AuthRefreshSessionSqlDialect::Postgres {
                    let Some(key) = locate_refresh(&mut c, &value, false)? else {
                        return Ok(false);
                    };
                    TenantTx::run(&mut c, key.tenant.tenant_id, |c| {
                        Ok(diesel::sql_query(sql(dialect))
                            .bind::<Text, _>(RedactedBind(value.as_str()))
                            .bind::<SqlUuid, _>(key.tenant.tenant_id)
                            .execute(c)?
                            > 0)
                    })
                } else {
                    Ok(diesel::sql_query(sql(dialect))
                        .bind::<Text, _>(value)
                        .execute(&mut c)?
                        > 0)
                }
            })
            .await
            .map_err(join_error)?
        })
        .await
    }
}

#[async_trait]
impl AuthSessionOutboxRepository for DieselAuthRefreshSessionRepository {
    async fn revoke_current_session_with_outbox(
        &self,
        scope: &AuthSessionScope,
        reason: &str,
    ) -> Result<bool, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        let pool = self.pool.clone();
        let dialect = self.dialect;
        let scope = scope.clone();
        let reason = bounded(reason, 512);
        tokio::task::spawn_blocking(move || {
            let mut c = pool.get()?;
            ensure_schema(&mut c, dialect)?;
            let revoke = |c: &mut PgConnection| {
                if !revoke_scope(c, dialect, &scope)? {
                    return Ok(false);
                };
                for kind in [
                    AuthSessionOutboxEventKind::DeviceLogout,
                    AuthSessionOutboxEventKind::AuthorizationSessionRevoked,
                ] {
                    insert_intent(c, dialect, &scope, kind, &reason)?
                }
                Ok(true)
            };
            if dialect == AuthRefreshSessionSqlDialect::Postgres {
                TenantTx::run(&mut c, scope.tenant_id, revoke)
            } else {
                c.transaction(|c| revoke(c))
            }
        })
        .await
        .map_err(join_error)?
    }
    async fn list_by_authorization_session(
        &self,
        app_id: i64,
        auth_session_id: uuid::Uuid,
    ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
        let pool = self.pool.clone();
        let dialect = self.dialect;
        tokio::task::spawn_blocking(move || {
            let mut c = pool.get()?;
            ensure_schema(&mut c, dialect)?;
            if dialect == AuthRefreshSessionSqlDialect::Postgres {
                let Some(tenant) = locate_outbox(&mut c, app_id, auth_session_id, false)? else {
                    return Ok(Vec::new());
                };
                TenantTx::run(&mut c, tenant, |c| {
                    load_outbox(c, dialect, app_id, auth_session_id, Some(tenant))
                })
            } else {
                load_outbox(&mut c, dialect, app_id, auth_session_id, None)
            }
        })
        .await
        .map_err(join_error)?
    }
    async fn claim_due(
        &self,
        owner: &str,
        now: DateTime<Utc>,
        lease: std::time::Duration,
        limit: usize,
    ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
        if owner.trim().is_empty() || limit == 0 {
            return Err(RepositoryError::Validation(
                "lease owner and limit are required".to_string(),
            ));
        };
        let pool = self.pool.clone();
        let dialect = self.dialect;
        let owner = owner.to_string();
        tokio::task::spawn_blocking(move || {
            let mut c = pool.get()?;
            ensure_schema(&mut c, dialect)?;
            match dialect {
                AuthRefreshSessionSqlDialect::Postgres => {
                    TenantTx::run_system(&mut c, SystemScope::Worker("platform"), |c| {
                        claim_postgres(c, &owner, now, lease, limit)
                    })
                }
                AuthRefreshSessionSqlDialect::Sqlite => {
                    immediate(&mut c, |c| claim(c, dialect, &owner, now, lease, limit))
                }
                AuthRefreshSessionSqlDialect::MySql => {
                    c.transaction(|c| claim(c, dialect, &owner, now, lease, limit))
                }
            }
        })
        .await
        .map_err(join_error)?
    }
    async fn mark_delivery_failed(
        &self,
        app: i64,
        event: uuid::Uuid,
        owner: &str,
        token: &str,
        error: &str,
        next: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        update_lease(
            &self.pool,
            self.dialect,
            app,
            event,
            owner,
            token,
            Some((bounded(error, 1024), millis(next))),
            false,
        )
        .await
    }
    async fn mark_delivered(
        &self,
        app: i64,
        event: uuid::Uuid,
        owner: &str,
        token: &str,
    ) -> Result<(), RepositoryError> {
        update_lease(
            &self.pool,
            self.dialect,
            app,
            event,
            owner,
            token,
            None,
            true,
        )
        .await
    }
}

// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
async fn update_lease(
    pool: &DbPool,
    dialect: AuthRefreshSessionSqlDialect,
    app: i64,
    event: uuid::Uuid,
    owner: &str,
    token: &str,
    failure: Option<(String, i64)>,
    delivered: bool,
) -> Result<(), RepositoryError> {
    if app <= 0 || event.is_nil() || owner.trim().is_empty() || token.trim().is_empty() {
        return Err(RepositoryError::Validation(
            "invalid outbox lease capability".to_string(),
        ));
    };
    let pool = pool.clone();
    let owner = owner.to_string();
    let token = token.to_string();
    tokio::task::spawn_blocking(move || {
        use diesel::sql_types::{BigInt, Nullable, Text};

        let mut c = pool.get()?;
        ensure_schema(&mut c, dialect)?;
        let write = |c: &mut PgConnection, tenant: Option<Uuid>| {
            let n = if delivered {
                let query = diesel::sql_query(outbox_mark_delivered_sql(dialect))
                    .bind::<BigInt, _>(millis(Utc::now()))
                    .bind::<BigInt, _>(app)
                    .bind::<Text, _>(event.to_string())
                    .bind::<Text, _>(owner)
                    .bind::<Text, _>(RedactedBind(token.as_str()));
                match tenant {
                    Some(tenant) => query.bind::<SqlUuid, _>(tenant).execute(c)?,
                    None => query.execute(c)?,
                }
            } else {
                let (error, next) = failure.expect("failure data");
                let query = diesel::sql_query(outbox_mark_failed_sql(dialect))
                    .bind::<BigInt, _>(next)
                    .bind::<Nullable<Text>, _>(Some(error))
                    .bind::<BigInt, _>(app)
                    .bind::<Text, _>(event.to_string())
                    .bind::<Text, _>(owner)
                    .bind::<Text, _>(RedactedBind(token.as_str()));
                match tenant {
                    Some(tenant) => query.bind::<SqlUuid, _>(tenant).execute(c)?,
                    None => query.execute(c)?,
                }
            };
            if n == 1 {
                Ok(())
            } else {
                Err(RepositoryError::NotFound(
                    "leased authorization-session outbox event was not found".into(),
                ))
            }
        };
        if dialect == AuthRefreshSessionSqlDialect::Postgres {
            let tenant = locate_outbox(&mut c, app, event, true)?.ok_or_else(|| {
                RepositoryError::NotFound(
                    "leased authorization-session outbox event was not found".into(),
                )
            })?;
            TenantTx::run(&mut c, tenant, |c| write(c, Some(tenant)))
        } else {
            write(&mut c, None)
        }
    })
    .await
    .map_err(join_error)?
}

fn ensure_schema(
    c: &mut crate::db::DbConnection,
    d: AuthRefreshSessionSqlDialect,
) -> Result<(), RepositoryError> {
    if d == AuthRefreshSessionSqlDialect::Postgres && postgres_refresh_schema_exists(c)? {
        return Ok(());
    }
    if d == AuthRefreshSessionSqlDialect::Sqlite {
        diesel::sql_query("PRAGMA busy_timeout = 5000").execute(c)?;
    }
    diesel::sql_query(refresh_table_sql(d)).execute(c)?;
    if d == AuthRefreshSessionSqlDialect::MySql {
        ensure_mysql_refresh_indexes(c)?;
    } else {
        for sql in refresh_indexes(d) {
            diesel::sql_query(sql).execute(c)?;
        }
    }
    Ok(())
}

/// Uses the migrated identity tables without executing DDL under a serving role.
fn postgres_refresh_schema_exists(
    c: &mut crate::db::DbConnection,
) -> Result<bool, RepositoryError> {
    use diesel::dsl::sql;
    use diesel::sql_types::Bool;

    Ok(diesel::select(sql::<Bool>(
        "pg_catalog.to_regclass('public.auth_refresh_sessions') IS NOT NULL
         AND pg_catalog.to_regclass('public.idx_auth_refresh_sessions_app_auth') IS NOT NULL
         AND pg_catalog.to_regclass('public.idx_auth_refresh_sessions_scope') IS NOT NULL",
    ))
    .get_result(c)?)
}

fn refresh_table_sql(d: AuthRefreshSessionSqlDialect) -> &'static str {
    match d{AuthRefreshSessionSqlDialect::Postgres=>"CREATE TABLE IF NOT EXISTS public.auth_refresh_sessions (token_hash VARCHAR(128) PRIMARY KEY,tenant_id UUID NOT NULL,app_id BIGINT NOT NULL,user_id BIGINT NOT NULL,device_id BIGINT NOT NULL,protocol_session_id BIGINT NOT NULL,auth_session_id UUID NOT NULL,token_prefix VARCHAR(32) NOT NULL,client_ip VARCHAR(128),user_agent TEXT,platform_id VARCHAR(128),created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),expires_at TIMESTAMPTZ NOT NULL,revoked_at TIMESTAMPTZ)",AuthRefreshSessionSqlDialect::MySql=>"CREATE TABLE IF NOT EXISTS auth_refresh_sessions (token_hash VARCHAR(128) PRIMARY KEY,tenant_id CHAR(36) NOT NULL,app_id BIGINT NOT NULL,user_id BIGINT NOT NULL,device_id BIGINT NOT NULL,protocol_session_id BIGINT NOT NULL,auth_session_id CHAR(36) NOT NULL,token_prefix VARCHAR(32) NOT NULL,client_ip VARCHAR(128),user_agent TEXT,platform_id VARCHAR(128),created_at DATETIME(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6),last_seen_at DATETIME(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6),expires_at DATETIME(6) NOT NULL,revoked_at DATETIME(6))",AuthRefreshSessionSqlDialect::Sqlite=>"CREATE TABLE IF NOT EXISTS auth_refresh_sessions (token_hash TEXT PRIMARY KEY,tenant_id TEXT NOT NULL,app_id BIGINT NOT NULL,user_id BIGINT NOT NULL,device_id BIGINT NOT NULL,protocol_session_id BIGINT NOT NULL,auth_session_id TEXT NOT NULL,token_prefix TEXT NOT NULL,client_ip TEXT,user_agent TEXT,platform_id TEXT,created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,last_seen_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,expires_at TEXT NOT NULL,revoked_at TEXT)"}
}
fn refresh_indexes(d: AuthRefreshSessionSqlDialect) -> [&'static str; 2] {
    if d == AuthRefreshSessionSqlDialect::Postgres {
        [
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_auth_refresh_sessions_app_auth ON public.auth_refresh_sessions (app_id, auth_session_id)",
            "CREATE INDEX IF NOT EXISTS idx_auth_refresh_sessions_scope ON public.auth_refresh_sessions (tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id)",
        ]
    } else {
        [
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_auth_refresh_sessions_app_auth ON auth_refresh_sessions (app_id, auth_session_id)",
            "CREATE INDEX IF NOT EXISTS idx_auth_refresh_sessions_scope ON auth_refresh_sessions (tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id)",
        ]
    }
}

fn ensure_mysql_refresh_indexes(c: &mut crate::db::DbConnection) -> Result<(), RepositoryError> {
    use diesel::sql_types::Text;

    for (name, sql) in [
        (
            "idx_auth_refresh_sessions_app_auth",
            "CREATE UNIQUE INDEX idx_auth_refresh_sessions_app_auth ON auth_refresh_sessions (app_id, auth_session_id)",
        ),
        (
            "idx_auth_refresh_sessions_scope",
            "CREATE INDEX idx_auth_refresh_sessions_scope ON auth_refresh_sessions (tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id)",
        ),
    ] {
        let count = diesel::sql_query(
            "SELECT COUNT(*) AS count FROM information_schema.statistics WHERE table_schema = DATABASE() AND table_name = 'auth_refresh_sessions' AND index_name = ?",
        )
        .bind::<Text, _>(name)
        .get_result::<IndexCountRow>(c)?
        .count;
        if count == 0 {
            diesel::sql_query(sql).execute(c)?;
        }
    }
    Ok(())
}
fn select_sql(d: AuthRefreshSessionSqlDialect) -> &'static str {
    match d{AuthRefreshSessionSqlDialect::MySql=>"SELECT token_hash,CAST(tenant_id AS CHAR) tenant_id,app_id,user_id,device_id,protocol_session_id,CAST(auth_session_id AS CHAR) auth_session_id,token_prefix,client_ip,user_agent,platform_id,CAST(created_at AS CHAR) created_at,CAST(last_seen_at AS CHAR) last_seen_at,CAST(expires_at AS CHAR) expires_at,CAST(revoked_at AS CHAR) revoked_at FROM auth_refresh_sessions",AuthRefreshSessionSqlDialect::Postgres=>"SELECT token_hash,CAST(tenant_id AS TEXT) tenant_id,app_id,user_id,device_id,protocol_session_id,CAST(auth_session_id AS TEXT) auth_session_id,token_prefix,client_ip,user_agent,platform_id,CAST(created_at AS TEXT) created_at,CAST(last_seen_at AS TEXT) last_seen_at,CAST(expires_at AS TEXT) expires_at,CAST(revoked_at AS TEXT) revoked_at FROM public.auth_refresh_sessions",AuthRefreshSessionSqlDialect::Sqlite=>"SELECT token_hash,tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id,token_prefix,client_ip,user_agent,platform_id,created_at,last_seen_at,expires_at,revoked_at FROM auth_refresh_sessions"}
}
fn upsert_sql(d: AuthRefreshSessionSqlDialect) -> &'static str {
    match d{AuthRefreshSessionSqlDialect::Postgres=>"INSERT INTO public.auth_refresh_sessions (token_hash,tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id,token_prefix,client_ip,user_agent,platform_id,expires_at) VALUES ($1,$2::uuid,$3,$4,$5,$6,$7::uuid,$8,$9,$10,$11,$12::timestamptz) ON CONFLICT(token_hash) DO UPDATE SET app_id=EXCLUDED.app_id,user_id=EXCLUDED.user_id,device_id=EXCLUDED.device_id,protocol_session_id=EXCLUDED.protocol_session_id,auth_session_id=EXCLUDED.auth_session_id,token_prefix=EXCLUDED.token_prefix,client_ip=EXCLUDED.client_ip,user_agent=EXCLUDED.user_agent,platform_id=EXCLUDED.platform_id,last_seen_at=NOW(),expires_at=EXCLUDED.expires_at,revoked_at=NULL WHERE auth_refresh_sessions.tenant_id=EXCLUDED.tenant_id",AuthRefreshSessionSqlDialect::MySql=>"INSERT INTO auth_refresh_sessions (token_hash,tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id,token_prefix,client_ip,user_agent,platform_id,expires_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?) ON DUPLICATE KEY UPDATE tenant_id=VALUES(tenant_id),app_id=VALUES(app_id),user_id=VALUES(user_id),device_id=VALUES(device_id),protocol_session_id=VALUES(protocol_session_id),auth_session_id=VALUES(auth_session_id),token_prefix=VALUES(token_prefix),client_ip=VALUES(client_ip),user_agent=VALUES(user_agent),platform_id=VALUES(platform_id),last_seen_at=CURRENT_TIMESTAMP(6),expires_at=VALUES(expires_at),revoked_at=NULL",AuthRefreshSessionSqlDialect::Sqlite=>"INSERT INTO auth_refresh_sessions (token_hash,tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id,token_prefix,client_ip,user_agent,platform_id,expires_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(token_hash) DO UPDATE SET tenant_id=excluded.tenant_id,app_id=excluded.app_id,user_id=excluded.user_id,device_id=excluded.device_id,protocol_session_id=excluded.protocol_session_id,auth_session_id=excluded.auth_session_id,token_prefix=excluded.token_prefix,client_ip=excluded.client_ip,user_agent=excluded.user_agent,platform_id=excluded.platform_id,last_seen_at=CURRENT_TIMESTAMP,expires_at=excluded.expires_at,revoked_at=NULL"}
}
fn touch_sql(d: AuthRefreshSessionSqlDialect) -> &'static str {
    match d{AuthRefreshSessionSqlDialect::Postgres=>"UPDATE public.auth_refresh_sessions SET last_seen_at=NOW() WHERE token_hash=$1 AND tenant_id=$2 AND revoked_at IS NULL AND expires_at>NOW()",AuthRefreshSessionSqlDialect::MySql=>"UPDATE auth_refresh_sessions SET last_seen_at=CURRENT_TIMESTAMP(6) WHERE token_hash=? AND revoked_at IS NULL AND expires_at>CURRENT_TIMESTAMP(6)",AuthRefreshSessionSqlDialect::Sqlite=>"UPDATE auth_refresh_sessions SET last_seen_at=CURRENT_TIMESTAMP WHERE token_hash=? AND revoked_at IS NULL AND expires_at>CURRENT_TIMESTAMP"}
}
fn revoke_hash_sql(d: AuthRefreshSessionSqlDialect) -> &'static str {
    match d{AuthRefreshSessionSqlDialect::Postgres=>"UPDATE public.auth_refresh_sessions SET revoked_at=NOW() WHERE token_hash=$1 AND tenant_id=$2 AND revoked_at IS NULL",AuthRefreshSessionSqlDialect::MySql=>"UPDATE auth_refresh_sessions SET revoked_at=CURRENT_TIMESTAMP(6) WHERE token_hash=? AND revoked_at IS NULL",AuthRefreshSessionSqlDialect::Sqlite=>"UPDATE auth_refresh_sessions SET revoked_at=CURRENT_TIMESTAMP WHERE token_hash=? AND revoked_at IS NULL"}
}
fn revoke_user_sql(d: AuthRefreshSessionSqlDialect) -> &'static str {
    match d{AuthRefreshSessionSqlDialect::Postgres=>"UPDATE public.auth_refresh_sessions SET revoked_at=NOW() WHERE user_id=$1 AND tenant_id=$2 AND revoked_at IS NULL",AuthRefreshSessionSqlDialect::MySql=>"UPDATE auth_refresh_sessions SET revoked_at=CURRENT_TIMESTAMP(6) WHERE user_id=? AND revoked_at IS NULL",AuthRefreshSessionSqlDialect::Sqlite=>"UPDATE auth_refresh_sessions SET revoked_at=CURRENT_TIMESTAMP WHERE user_id=? AND revoked_at IS NULL"}
}

/// Opens an identity tenant transaction for PostgreSQL without changing other dialects' SQL paths.
fn in_refresh_tenant<T>(
    conn: &mut PgConnection,
    dialect: AuthRefreshSessionSqlDialect,
    tenant: Uuid,
    work: impl FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
) -> Result<T, RepositoryError> {
    if dialect == AuthRefreshSessionSqlDialect::Postgres {
        TenantTx::run(conn, tenant, work)
    } else {
        work(conn)
    }
}

/// Resolves at most one refresh credential using the restricted identity lookup role.
fn locate_refresh(
    conn: &mut PgConnection,
    value: &str,
    match_prefix: bool,
) -> Result<Option<RefreshKey>, RepositoryError> {
    TenantTx::run_system(conn, SystemScope::IdentityLookup, |conn| {
        let mut keys = diesel::sql_query("SELECT * FROM mp_identity.locate_legacy_refresh($1,$2)")
            .bind::<Text, _>(RedactedBind(value))
            .bind::<Bool, _>(match_prefix)
            .load::<RefreshKey>(conn)?;
        if keys.len() > 1 {
            return Err(RepositoryError::Query(
                "refresh session identifier is ambiguous".into(),
            ));
        }
        Ok(keys.pop())
    })
}

/// Locates the tenant of the legacy account, rejecting ambiguous orphan sessions.
fn locate_refresh_user(
    conn: &mut PgConnection,
    user: i64,
) -> Result<Option<Uuid>, RepositoryError> {
    TenantTx::run_system(conn, SystemScope::IdentityLookup, |conn| {
        let mut tenants =
            diesel::sql_query("SELECT * FROM mp_identity.locate_legacy_refresh_user($1)")
                .bind::<BigInt, _>(user)
                .load::<RefreshTenant>(conn)?;
        if tenants.len() > 1 {
            return Err(RepositoryError::Query(
                "refresh session account is ambiguous".into(),
            ));
        }
        Ok(tenants.pop().map(|tenant| tenant.tenant_id))
    })
}

/// Reads the resolved row and rechecks a prefix if the caller used a prefix lookup.
fn load_refresh_key(
    conn: &mut PgConnection,
    tenant: Uuid,
    hash: &str,
    prefix: Option<&str>,
) -> Result<Option<RefreshRow>, RepositoryError> {
    let sql = format!(
        "{} WHERE tenant_id=$1 AND token_hash=$2
         AND ($3::text IS NULL OR token_prefix=$3 OR left(token_hash, length($3))=$3)",
        select_sql(AuthRefreshSessionSqlDialect::Postgres)
    );
    Ok(diesel::sql_query(sql)
        .bind::<SqlUuid, _>(tenant)
        .bind::<Text, _>(RedactedBind(hash))
        .bind::<Nullable<Text>, _>(prefix.map(RedactedBind))
        .get_result(conn)
        .optional()?)
}

fn load_all(
    c: &mut crate::db::DbConnection,
    d: AuthRefreshSessionSqlDialect,
) -> Result<Vec<RefreshRow>, RepositoryError> {
    Ok(diesel::sql_query(format!("{} ORDER BY last_seen_at DESC", select_sql(d))).load(c)?)
}
fn upsert(
    c: &mut crate::db::DbConnection,
    d: AuthRefreshSessionSqlDialect,
    s: NewAuthRefreshSessionEntity,
) -> Result<(), RepositoryError> {
    use diesel::sql_types::{BigInt, Nullable, Text};
    diesel::sql_query(upsert_sql(d))
        .bind::<Text, _>(s.token_hash)
        .bind::<Text, _>(s.tenant_id.to_string())
        .bind::<BigInt, _>(s.app_id)
        .bind::<BigInt, _>(s.user_id)
        .bind::<BigInt, _>(s.device_id)
        .bind::<BigInt, _>(s.protocol_session_id)
        .bind::<Text, _>(s.auth_session_id.to_string())
        .bind::<Text, _>(s.token_prefix)
        .bind::<Nullable<Text>, _>(s.ip)
        .bind::<Nullable<Text>, _>(s.user_agent)
        .bind::<Nullable<Text>, _>(s.platform_id)
        .bind::<Text, _>(s.expires_at.to_rfc3339())
        .execute(c)?;
    Ok(())
}
fn load_scope(
    c: &mut crate::db::DbConnection,
    d: AuthRefreshSessionSqlDialect,
    s: &AuthSessionScope,
    active: bool,
) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
    use diesel::sql_types::{BigInt, Text};
    let now = if d == AuthRefreshSessionSqlDialect::Sqlite {
        "CURRENT_TIMESTAMP"
    } else if d == AuthRefreshSessionSqlDialect::MySql {
        "CURRENT_TIMESTAMP(6)"
    } else {
        "NOW()"
    };
    let suffix = if active {
        format!(" AND revoked_at IS NULL AND expires_at>{now}")
    } else {
        "".to_string()
    };
    let sql = scope_select_sql(d, &suffix);
    let mut rows = diesel::sql_query(sql)
        .bind::<Text, _>(s.tenant_id.to_string())
        .bind::<BigInt, _>(s.app_id)
        .bind::<BigInt, _>(s.user_id)
        .bind::<BigInt, _>(s.device_id)
        .bind::<BigInt, _>(s.protocol_session_id)
        .bind::<Text, _>(s.auth_session_id.to_string())
        .load::<RefreshRow>(c)?;
    rows.pop().map(refresh_entity).transpose()
}
fn revoke_scope(
    c: &mut crate::db::DbConnection,
    d: AuthRefreshSessionSqlDialect,
    s: &AuthSessionScope,
) -> Result<bool, RepositoryError> {
    use diesel::sql_types::{BigInt, Text};
    let now = if d == AuthRefreshSessionSqlDialect::Sqlite {
        "CURRENT_TIMESTAMP"
    } else if d == AuthRefreshSessionSqlDialect::MySql {
        "CURRENT_TIMESTAMP(6)"
    } else {
        "NOW()"
    };
    let sql = scope_revoke_sql(d, now);
    Ok(diesel::sql_query(sql)
        .bind::<Text, _>(s.tenant_id.to_string())
        .bind::<BigInt, _>(s.app_id)
        .bind::<BigInt, _>(s.user_id)
        .bind::<BigInt, _>(s.device_id)
        .bind::<BigInt, _>(s.protocol_session_id)
        .bind::<Text, _>(s.auth_session_id.to_string())
        .execute(c)?
        > 0)
}

fn scope_select_sql(dialect: AuthRefreshSessionSqlDialect, suffix: &str) -> String {
    let placeholders = if dialect == AuthRefreshSessionSqlDialect::Postgres {
        ["$1::uuid", "$2", "$3", "$4", "$5", "$6::uuid"]
    } else {
        ["?", "?", "?", "?", "?", "?"]
    };
    format!(
        "{} WHERE tenant_id={} AND app_id={} AND user_id={} AND device_id={} AND protocol_session_id={} AND auth_session_id={}{} LIMIT 1",
        select_sql(dialect),
        placeholders[0], placeholders[1], placeholders[2], placeholders[3], placeholders[4], placeholders[5], suffix,
    )
}

fn scope_revoke_sql(dialect: AuthRefreshSessionSqlDialect, now: &str) -> String {
    let (table, placeholders) = if dialect == AuthRefreshSessionSqlDialect::Postgres {
        (
            "public.auth_refresh_sessions",
            ["$1::uuid", "$2", "$3", "$4", "$5", "$6::uuid"],
        )
    } else {
        ("auth_refresh_sessions", ["?", "?", "?", "?", "?", "?"])
    };
    format!(
        "UPDATE {table} SET revoked_at={now} WHERE tenant_id={} AND app_id={} AND user_id={} AND device_id={} AND protocol_session_id={} AND auth_session_id={} AND revoked_at IS NULL AND expires_at>{now}",
        placeholders[0], placeholders[1], placeholders[2], placeholders[3], placeholders[4], placeholders[5],
    )
}
fn refresh_entity(r: RefreshRow) -> Result<AuthRefreshSessionEntity, RepositoryError> {
    Ok(AuthRefreshSessionEntity {
        tenant_id: parse_uuid(&r.tenant_id)?,
        app_id: r.app_id,
        user_id: r.user_id,
        device_id: r.device_id,
        protocol_session_id: r.protocol_session_id,
        auth_session_id: parse_uuid(&r.auth_session_id)?,
        token_hash: r.token_hash,
        token_prefix: r.token_prefix,
        user_agent: r.user_agent,
        platform_id: r.platform_id,
        ip: r.client_ip,
        created_at: time(&r.created_at)?,
        last_seen_at: time(&r.last_seen_at)?,
        expires_at: time(&r.expires_at)?,
        revoked_at: r.revoked_at.as_deref().map(time).transpose()?,
    })
}
fn apply_filter(v: &mut Vec<AuthRefreshSessionEntity>, f: AuthRefreshSessionFilter) {
    if let Some(x) = f.tenant_id {
        v.retain(|e| e.tenant_id == x)
    }
    if let Some(x) = f.app_id {
        v.retain(|e| e.app_id == x)
    }
    if let Some(x) = f.user_id {
        v.retain(|e| e.user_id == x)
    }
    if let Some(x) = f.device_id {
        v.retain(|e| e.device_id == x)
    }
    if let Some(x) = f.revoked {
        v.retain(|e| e.revoked_at.is_some() == x)
    }
    if let Some(x) = f.active {
        let n = Utc::now();
        v.retain(|e| (e.revoked_at.is_none() && e.expires_at > n) == x)
    }
}
fn insert_intent(
    c: &mut crate::db::DbConnection,
    d: AuthRefreshSessionSqlDialect,
    s: &AuthSessionScope,
    k: AuthSessionOutboxEventKind,
    reason: &str,
) -> Result<(), RepositoryError> {
    use diesel::sql_types::{BigInt, Text};
    let n = millis(Utc::now());
    diesel::sql_query(outbox_insert_sql(d))
        .bind::<Text, _>(uuid::Uuid::new_v4().to_string())
        .bind::<Text, _>(s.tenant_id.to_string())
        .bind::<BigInt, _>(s.app_id)
        .bind::<BigInt, _>(s.user_id)
        .bind::<BigInt, _>(s.device_id)
        .bind::<BigInt, _>(s.protocol_session_id)
        .bind::<Text, _>(s.auth_session_id.to_string())
        .bind::<Text, _>(k.as_str())
        .bind::<Text, _>(reason)
        .bind::<BigInt, _>(n)
        .bind::<BigInt, _>(n)
        .execute(c)?;
    Ok(())
}
const POSTGRES_OUTBOX_COLUMNS: &str = "event_id::text AS event_id, tenant_id::text AS tenant_id,
    app_id, user_id, device_id, protocol_session_id, auth_session_id::text AS auth_session_id,
    event_kind, payload_reason, status, retry_count, next_attempt_at_ms, lease_owner,
    lease_token::text AS lease_token, lease_expires_at_ms, last_error, created_at_ms, delivered_at_ms";

/// Reuses the PostgreSQL projection for both tenant reads and claims from the worker routine.
fn outbox_select_sql(d: AuthRefreshSessionSqlDialect) -> String {
    let columns = match d {
        AuthRefreshSessionSqlDialect::Postgres => POSTGRES_OUTBOX_COLUMNS,
        _ => "event_id,tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id,event_kind,payload_reason,status,retry_count,next_attempt_at_ms,lease_owner,lease_token,lease_expires_at_ms,last_error,created_at_ms,delivered_at_ms",
    };
    format!("SELECT {columns} FROM {}", outbox_table(d))
}

fn outbox_placeholder(d: AuthRefreshSessionSqlDialect, index: usize) -> String {
    match d {
        AuthRefreshSessionSqlDialect::Postgres => format!("${index}"),
        AuthRefreshSessionSqlDialect::MySql | AuthRefreshSessionSqlDialect::Sqlite => {
            "?".to_string()
        }
    }
}

fn outbox_uuid_placeholder(d: AuthRefreshSessionSqlDialect, index: usize) -> String {
    let placeholder = outbox_placeholder(d, index);
    if d == AuthRefreshSessionSqlDialect::Postgres {
        format!("{placeholder}::uuid")
    } else {
        placeholder
    }
}

fn outbox_insert_sql(d: AuthRefreshSessionSqlDialect) -> &'static str {
    match d {
        AuthRefreshSessionSqlDialect::Postgres => "INSERT INTO public.auth_session_outbox (event_id,tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id,event_kind,payload_reason,status,retry_count,next_attempt_at_ms,created_at_ms) VALUES ($1::uuid,$2::uuid,$3,$4,$5,$6,$7::uuid,$8,$9,'pending',0,$10,$11)",
        AuthRefreshSessionSqlDialect::MySql | AuthRefreshSessionSqlDialect::Sqlite => "INSERT INTO auth_session_outbox (event_id,tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id,event_kind,payload_reason,status,retry_count,next_attempt_at_ms,created_at_ms) VALUES (?,?,?,?,?,?,?,?,?,'pending',0,?,?)",
    }
}

fn outbox_claim_select_sql(d: AuthRefreshSessionSqlDialect) -> Option<String> {
    match d {
        AuthRefreshSessionSqlDialect::Sqlite => None,
        AuthRefreshSessionSqlDialect::Postgres | AuthRefreshSessionSqlDialect::MySql => {
            let first = outbox_placeholder(d, 1);
            let second = outbox_placeholder(d, 2);
            let limit = outbox_placeholder(d, 3);
            Some(format!(
                "{} WHERE (status='pending' AND next_attempt_at_ms<={first}) OR (status='leased' AND lease_expires_at_ms<={second}) ORDER BY created_at_ms LIMIT {limit} FOR UPDATE SKIP LOCKED",
                outbox_select_sql(d)
            ))
        }
    }
}

/// Returns the migrated PostgreSQL table and the legacy dialects' native table name.
fn outbox_table(d: AuthRefreshSessionSqlDialect) -> &'static str {
    match d {
        AuthRefreshSessionSqlDialect::Postgres => "public.auth_session_outbox",
        AuthRefreshSessionSqlDialect::MySql | AuthRefreshSessionSqlDialect::Sqlite => {
            "auth_session_outbox"
        }
    }
}

fn outbox_claim_update_sql(d: AuthRefreshSessionSqlDialect) -> String {
    let table = outbox_table(d);
    let placeholders = (1..=7)
        .map(|index| outbox_placeholder(d, index))
        .collect::<Vec<_>>();
    format!(
        "UPDATE {table} SET status='leased',lease_owner={},lease_token={},lease_expires_at_ms={} WHERE app_id={} AND event_id={} AND ((status='pending' AND next_attempt_at_ms<={}) OR (status='leased' AND lease_expires_at_ms<={}))",
        placeholders[0], outbox_uuid_placeholder(d, 2), placeholders[2], placeholders[3], outbox_uuid_placeholder(d, 5), placeholders[5], placeholders[6]
    )
}

fn outbox_mark_delivered_sql(d: AuthRefreshSessionSqlDialect) -> String {
    let table = outbox_table(d);
    let placeholders = (1..=5)
        .map(|index| outbox_placeholder(d, index))
        .collect::<Vec<_>>();
    let tenant_predicate = if d == AuthRefreshSessionSqlDialect::Postgres {
        " AND tenant_id=$6"
    } else {
        ""
    };
    format!(
        "UPDATE {table} SET status='delivered', delivered_at_ms={}, lease_owner=NULL, lease_token=NULL, lease_expires_at_ms=NULL WHERE app_id={} AND event_id={} AND status='leased' AND lease_owner={} AND lease_token={}{tenant_predicate}",
        placeholders[0], placeholders[1], outbox_uuid_placeholder(d, 3), placeholders[3], outbox_uuid_placeholder(d, 5)
    )
}

fn outbox_mark_failed_sql(d: AuthRefreshSessionSqlDialect) -> String {
    let table = outbox_table(d);
    let placeholders = (1..=6)
        .map(|index| outbox_placeholder(d, index))
        .collect::<Vec<_>>();
    let tenant_predicate = if d == AuthRefreshSessionSqlDialect::Postgres {
        " AND tenant_id=$7"
    } else {
        ""
    };
    format!(
        "UPDATE {table} SET status='pending', retry_count=retry_count+1, next_attempt_at_ms={}, lease_owner=NULL, lease_token=NULL, lease_expires_at_ms=NULL, last_error={} WHERE app_id={} AND event_id={} AND status='leased' AND lease_owner={} AND lease_token={}{tenant_predicate}",
        placeholders[0], placeholders[1], placeholders[2], outbox_uuid_placeholder(d, 4), placeholders[4], outbox_uuid_placeholder(d, 6)
    )
}

/// Resolves a single tenant from an exact application and event or authorization-session key.
fn locate_outbox(
    conn: &mut PgConnection,
    app: i64,
    id: Uuid,
    event: bool,
) -> Result<Option<Uuid>, RepositoryError> {
    TenantTx::run_system(conn, SystemScope::IdentityLookup, |conn| {
        let mut tenants =
            diesel::sql_query("SELECT * FROM mp_identity.locate_auth_session_outbox($1,$2,$3)")
                .bind::<BigInt, _>(app)
                .bind::<SqlUuid, _>(id)
                .bind::<Bool, _>(event)
                .load::<RefreshTenant>(conn)?;
        if tenants.len() > 1 {
            return Err(RepositoryError::Query(
                "authorization-session outbox scope is ambiguous".into(),
            ));
        }
        Ok(tenants.pop().map(|row| row.tenant_id))
    })
}

/// Reads pending or delivered intents under the resolved tenant scope.
fn load_outbox(
    c: &mut crate::db::DbConnection,
    d: AuthRefreshSessionSqlDialect,
    app: i64,
    auth: uuid::Uuid,
    tenant: Option<Uuid>,
) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
    use diesel::sql_types::{BigInt, Text};
    let app_placeholder = outbox_placeholder(d, 1);
    let auth_placeholder = outbox_placeholder(d, 2);
    let tenant_predicate = if tenant.is_some() {
        " AND tenant_id=$3"
    } else {
        ""
    };
    let query = diesel::sql_query(format!(
        "{} WHERE app_id={app_placeholder} AND auth_session_id={auth_placeholder}{}{tenant_predicate} ORDER BY event_kind",
        outbox_select_sql(d),
        if d == AuthRefreshSessionSqlDialect::Postgres {
            "::uuid"
        } else {
            ""
        }
    ))
    .bind::<BigInt, _>(app)
    .bind::<Text, _>(auth.to_string());
    let rows = match tenant {
        Some(tenant) => query.bind::<SqlUuid, _>(tenant).load::<OutboxRow>(c)?,
        None => query.load::<OutboxRow>(c)?,
    };
    rows.into_iter().map(outbox_entity).collect()
}

/// Claims and decodes a batch before the platform worker's bounded transaction can commit.
fn claim_postgres(
    conn: &mut PgConnection,
    owner: &str,
    now: DateTime<Utc>,
    lease: std::time::Duration,
    limit: usize,
) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
    let now = millis(now);
    let expiry = now.saturating_add(lease.as_millis().min(i64::MAX as u128) as i64);
    diesel::sql_query(format!(
        "SELECT {POSTGRES_OUTBOX_COLUMNS} FROM mp_identity.claim_auth_session_outbox($1,$2,$3,$4)"
    ))
    .bind::<Text, _>(owner)
    .bind::<BigInt, _>(now)
    .bind::<BigInt, _>(expiry)
    .bind::<BigInt, _>(limit.min(i64::MAX as usize) as i64)
    .load::<OutboxRow>(conn)?
    .into_iter()
    .map(outbox_entity)
    .collect()
}

fn claim(
    c: &mut crate::db::DbConnection,
    d: AuthRefreshSessionSqlDialect,
    owner: &str,
    now: DateTime<Utc>,
    lease: std::time::Duration,
    limit: usize,
) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
    use diesel::sql_types::{BigInt, Text};
    let now = millis(now);
    let expiry = now.saturating_add(lease.as_millis().min(i64::MAX as u128) as i64);
    let rows = match d {
        AuthRefreshSessionSqlDialect::Sqlite => diesel::sql_query(format!(
            "{} WHERE (status='pending' AND next_attempt_at_ms<=?) OR (status='leased' AND lease_expires_at_ms<=?) ORDER BY created_at_ms LIMIT ?",
            outbox_select_sql(d)
        ))
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(limit.min(i64::MAX as usize) as i64)
        .load::<OutboxRow>(c)?,
        AuthRefreshSessionSqlDialect::Postgres | AuthRefreshSessionSqlDialect::MySql => diesel::sql_query(
            outbox_claim_select_sql(d).expect("SQL dialect requires claim selection"),
        )
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(limit.min(i64::MAX as usize) as i64)
        .load::<OutboxRow>(c)?,
    };
    let mut claimed = Vec::new();
    for r in rows {
        let token = uuid::Uuid::new_v4();
        let updated = diesel::sql_query(outbox_claim_update_sql(d))
            .bind::<Text, _>(owner)
            .bind::<Text, _>(token.to_string())
            .bind::<BigInt, _>(expiry)
            .bind::<BigInt, _>(r.app_id)
            .bind::<Text, _>(r.event_id.clone())
            .bind::<BigInt, _>(now)
            .bind::<BigInt, _>(now)
            .execute(c)?;
        if updated == 1 {
            let mut e = outbox_entity(r)?;
            e.status = AuthSessionOutboxStatus::Leased;
            e.lease_owner = Some(owner.to_string());
            e.lease_token = Some(token);
            e.lease_expires_at = Some(from_millis(expiry)?);
            claimed.push(e)
        }
    }
    Ok(claimed)
}
fn outbox_entity(r: OutboxRow) -> Result<AuthSessionOutboxEntity, RepositoryError> {
    let k = AuthSessionOutboxEventKind::parse(&r.event_kind)?;
    Ok(AuthSessionOutboxEntity {
        event_id: parse_uuid(&r.event_id)?,
        tenant_id: parse_uuid(&r.tenant_id)?,
        app_id: r.app_id,
        user_id: r.user_id,
        device_id: r.device_id,
        protocol_session_id: r.protocol_session_id,
        auth_session_id: parse_uuid(&r.auth_session_id)?,
        event_kind: k,
        payload: AuthSessionOutboxPayload::for_event(k, &r.payload_reason),
        status: AuthSessionOutboxStatus::parse(&r.status)?,
        retry_count: u32::try_from(r.retry_count)
            .map_err(|_| RepositoryError::Serialization("negative retry count".to_string()))?,
        next_attempt_at: from_millis(r.next_attempt_at_ms)?,
        lease_owner: r.lease_owner,
        lease_token: r.lease_token.as_deref().map(parse_uuid).transpose()?,
        lease_expires_at: r.lease_expires_at_ms.map(from_millis).transpose()?,
        last_error: r.last_error,
        created_at: from_millis(r.created_at_ms)?,
        delivered_at: r.delivered_at_ms.map(from_millis).transpose()?,
    })
}
fn immediate<T>(
    c: &mut crate::db::DbConnection,
    op: impl Fn(&mut crate::db::DbConnection) -> Result<T, RepositoryError>,
) -> Result<T, RepositoryError> {
    for i in 0..8 {
        match diesel::sql_query("BEGIN IMMEDIATE").execute(c) {
            Ok(_) => match op(c) {
                Ok(v) => {
                    diesel::sql_query("COMMIT").execute(c)?;
                    return Ok(v);
                }
                Err(e) => {
                    let _ = diesel::sql_query("ROLLBACK").execute(c);
                    return Err(e);
                }
            },
            Err(e) if busy(&e) && i < 7 => {
                std::thread::sleep(std::time::Duration::from_millis(10 * (i + 1)))
            }
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}
fn busy(e: &diesel::result::Error) -> bool {
    let e = e.to_string().to_lowercase();
    e.contains("locked") || e.contains("busy")
}
fn parse_uuid(s: &str) -> Result<uuid::Uuid, RepositoryError> {
    s.parse()
        .map_err(|e: uuid::Error| RepositoryError::Serialization(e.to_string()))
}
fn millis(t: DateTime<Utc>) -> i64 {
    t.timestamp_millis()
}
fn from_millis(v: i64) -> Result<DateTime<Utc>, RepositoryError> {
    DateTime::from_timestamp_millis(v)
        .ok_or_else(|| RepositoryError::Serialization("invalid epoch milliseconds".to_string()))
}
fn bounded(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}
fn time(s: &str) -> Result<DateTime<Utc>, RepositoryError> {
    DateTime::parse_from_rfc3339(s)
        .map(|v| v.with_timezone(&Utc))
        // PostgreSQL TIMESTAMPTZ::text uses a space separator and can abbreviate
        // a zero offset as `+00`; keep the original instant when normalizing to UTC.
        .or_else(|_| {
            DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f%#z").map(|v| v.with_timezone(&Utc))
        })
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").map(|v| v.and_utc())
        })
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").map(|v| v.and_utc())
        })
        .map_err(|e| RepositoryError::Serialization(e.to_string()))
}
fn join_error(e: tokio::task::JoinError) -> RepositoryError {
    RepositoryError::Internal(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_outbox_sql_uses_native_transactional_claim_syntax() {
        let claim = outbox_claim_select_sql(AuthRefreshSessionSqlDialect::Postgres)
            .expect("PostgreSQL must provide a transactional claim query");
        let insert = outbox_insert_sql(AuthRefreshSessionSqlDialect::Postgres);

        assert!(claim.contains("FOR UPDATE SKIP LOCKED"));
        assert!(claim.contains("$1"));
        assert!(claim.contains("$3"));
        assert!(insert.contains("$1::uuid"));
        assert!(insert.contains("$7::uuid"));
    }

    #[test]
    fn mysql_outbox_sql_uses_native_transactional_claim_syntax() {
        let claim = outbox_claim_select_sql(AuthRefreshSessionSqlDialect::MySql)
            .expect("MySQL must provide a transactional claim query");
        let insert = outbox_insert_sql(AuthRefreshSessionSqlDialect::MySql);

        assert!(claim.contains("FOR UPDATE SKIP LOCKED"));
        assert!(!claim.contains("$1"));
        assert!(claim.contains("LIMIT ?"));
        assert!(!insert.contains("::uuid"));
    }

    #[test]
    fn sqlite_outbox_claim_stays_on_immediate_transaction_path() {
        assert!(outbox_claim_select_sql(AuthRefreshSessionSqlDialect::Sqlite).is_none());
    }

    #[test]
    fn non_postgres_scope_sql_uses_unnumbered_placeholders() {
        for dialect in [
            AuthRefreshSessionSqlDialect::MySql,
            AuthRefreshSessionSqlDialect::Sqlite,
        ] {
            let select = scope_select_sql(dialect, "");
            let revoke = scope_revoke_sql(dialect, "CURRENT_TIMESTAMP");
            assert!(
                !select.contains("?1"),
                "invalid {dialect:?} select: {select}"
            );
            assert!(
                !revoke.contains("?1"),
                "invalid {dialect:?} revoke: {revoke}"
            );
        }
    }

    #[test]
    fn postgres_timestamptz_text_is_parsed_without_losing_utc_offset() {
        let parsed = time("2026-07-15 14:30:00.123456+00").expect("parse PostgreSQL timestamptz");

        assert_eq!(parsed.to_rfc3339(), "2026-07-15T14:30:00.123456+00:00");
    }
}
