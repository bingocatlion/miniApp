use crate::audit::{AuditLog, AuditLogError, AuditLogQuery, AuditLogger};
use crate::db::DbPool;
use async_trait::async_trait;
use diesel::prelude::*;
use tokio::task;

use crate::audit::AuditAction;
use crate::schema::audit_logs;
use crate::schema::audit_logs::dsl as audit_dsl;
use chrono::{DateTime, Utc};

#[derive(Insertable)]
#[diesel(table_name = audit_logs)]
struct NewAuditLogDb<'a> {
    id: uuid::Uuid,
    tenant_id: uuid::Uuid,
    platform_id: Option<&'a str>,
    user_id: i64,
    action: &'a str,
    resource_type: &'a str,
    resource_id: Option<&'a str>,
    success: bool,
    ip_address: Option<&'a str>,
    user_agent: Option<&'a str>,
    details: Option<serde_json::Value>,
    error_message: Option<&'a str>,
}

pub struct DatabaseAuditLogger {
    pool: DbPool,
}

impl DatabaseAuditLogger {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl AuditLogger for DatabaseAuditLogger {
    async fn health_check(&self) -> Result<(), AuditLogError> {
        let pool = self.pool.clone();
        task::spawn_blocking(move || {
            pool.get().map_err(|e| {
                AuditLogError::Connection(format!("Audit DB pool health check failed: {}", e))
            })?;
            Ok(())
        })
        .await
        .map_err(|e| AuditLogError::Connection(format!("Health check task failed: {}", e)))?
    }

    async fn write(&self, log: &AuditLog) -> Result<(), AuditLogError> {
        let pool = self.pool.clone();
        let log = log.clone();

        let result = task::spawn_blocking(move || {
            let mut conn = pool
                .get()
                .map_err(|e| AuditLogError::Connection(e.to_string()))?;

            let new_log = NewAuditLogDb {
                id: log.id,
                tenant_id: log.tenant_id,
                platform_id: log.platform_id.as_deref(),
                user_id: log.user_id,
                action: log.action.as_str(),
                resource_type: &log.resource_type,
                resource_id: log.resource_id.as_deref(),
                success: log.success,
                ip_address: log.ip_address.as_deref(),
                user_agent: log.user_agent.as_deref(),
                details: log.details.clone(),
                error_message: log.error_message.as_deref(),
            };

            diesel::insert_into(audit_logs::table)
                .values(new_log)
                .execute(&mut conn)
                .map_err(|e| AuditLogError::Write(e.to_string()))
        })
        .await;

        match result {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(e),
            Err(e) => Err(AuditLogError::Write(format!(
                "Task execution failed: {}",
                e
            ))),
        }
    }

    async fn write_batch(&self, logs: &[AuditLog]) -> Result<(), AuditLogError> {
        let pool = self.pool.clone();
        let logs = logs.to_vec();

        let result = task::spawn_blocking(move || {
            let mut conn = pool
                .get()
                .map_err(|e| AuditLogError::Connection(e.to_string()))?;

            let new_logs: Vec<NewAuditLogDb> = logs
                .iter()
                .map(|log| NewAuditLogDb {
                    id: log.id,
                    tenant_id: log.tenant_id,
                    platform_id: log.platform_id.as_deref(),
                    user_id: log.user_id,
                    action: log.action.as_str(),
                    resource_type: &log.resource_type,
                    resource_id: log.resource_id.as_deref(),
                    success: log.success,
                    ip_address: log.ip_address.as_deref(),
                    user_agent: log.user_agent.as_deref(),
                    details: log.details.clone(),
                    error_message: log.error_message.as_deref(),
                })
                .collect();

            diesel::insert_into(audit_logs::table)
                .values(new_logs)
                .execute(&mut conn)
                .map_err(|e| AuditLogError::Write(e.to_string()))
        })
        .await;

        match result {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(e),
            Err(e) => Err(AuditLogError::Write(format!(
                "Task execution failed: {}",
                e
            ))),
        }
    }

    async fn query(&self, _query: &AuditLogQuery) -> Result<Vec<AuditLog>, AuditLogError> {
        let pool = self.pool.clone();
        let q = _query.clone();

        let result = task::spawn_blocking(move || {
            let mut conn = pool
                .get()
                .map_err(|e| AuditLogError::Connection(e.to_string()))?;

            #[derive(Queryable)]
            struct AuditLogRow {
                id: uuid::Uuid,
                tenant_id: uuid::Uuid,
                platform_id: Option<String>,
                user_id: i64,
                action: String,
                resource_type: String,
                resource_id: Option<String>,
                success: bool,
                ip_address: Option<String>,
                user_agent: Option<String>,
                details: Option<serde_json::Value>,
                error_message: Option<String>,
                created_at: DateTime<Utc>,
            }

            let mut query = audit_dsl::audit_logs.into_boxed();

            if let Some(tenant_id) = q.tenant_id {
                {
                    query = query.filter(audit_dsl::tenant_id.eq(tenant_id));
                }
            }
            if let Some(platform_id) = q.platform_id {
                query = query.filter(audit_dsl::platform_id.eq(platform_id));
            }
            if let Some(user_id) = q.user_id {
                query = query.filter(audit_dsl::user_id.eq(user_id));
            }
            if let Some(action) = q.action {
                query = query.filter(audit_dsl::action.eq(action.as_str()));
            }
            if let Some(resource_type) = q.resource_type {
                query = query.filter(audit_dsl::resource_type.eq(resource_type));
            }
            if let Some(resource_id) = q.resource_id {
                query = query.filter(audit_dsl::resource_id.eq(resource_id));
            }
            if let Some(success) = q.success {
                query = query.filter(audit_dsl::success.eq(success));
            }
            if let Some(start) = q.start_time {
                {
                    query = query.filter(audit_dsl::created_at.ge(start));
                }
            }
            if let Some(end) = q.end_time {
                {
                    query = query.filter(audit_dsl::created_at.le(end));
                }
            }

            // Pagination
            if let Some(page_size) = q.page_size {
                let page = q.page.unwrap_or(1).max(1);
                let limit = page_size as i64;
                let offset = ((page - 1) as i64) * limit;
                query = query.limit(limit).offset(offset);
            }

            let rows: Vec<AuditLogRow> = query
                .order(audit_dsl::created_at.desc())
                .load::<AuditLogRow>(&mut conn)
                .map_err(|e| AuditLogError::Query(e.to_string()))?;

            // map to AuditLog
            let logs = rows
                .into_iter()
                .map(|r| {
                    let action = match r.action.as_str() {
                        "login" => AuditAction::Login,
                        "logout" => AuditAction::Logout,
                        "register" => AuditAction::Register,
                        "create" => AuditAction::Create,
                        "read" => AuditAction::Read,
                        "update" => AuditAction::Update,
                        "delete" => AuditAction::Delete,
                        "permission_change" => AuditAction::PermissionChange,
                        "config_change" => AuditAction::ConfigChange,
                        "export" => AuditAction::Export,
                        "import" => AuditAction::Import,
                        "api_call" => AuditAction::ApiCall,
                        _ => AuditAction::Other,
                    };

                    AuditLog {
                        id: r.id,
                        tenant_id: r.tenant_id,
                        platform_id: r.platform_id,
                        user_id: r.user_id,
                        action,
                        resource_type: r.resource_type,
                        resource_id: r.resource_id,
                        success: r.success,
                        ip_address: r.ip_address,
                        user_agent: r.user_agent,
                        details: r.details,
                        error_message: r.error_message,
                        created_at: r.created_at,
                    }
                })
                .collect();

            Ok(logs)
        })
        .await;

        match result {
            Ok(Ok(logs)) => Ok(logs),
            Ok(Err(e)) => Err(e),
            Err(e) => Err(AuditLogError::Query(format!(
                "Task execution failed: {}",
                e
            ))),
        }
    }

    async fn count(&self, _query: &AuditLogQuery) -> Result<u64, AuditLogError> {
        let pool = self.pool.clone();
        let q = _query.clone();

        let result = task::spawn_blocking(move || {
            let mut conn = pool
                .get()
                .map_err(|e| AuditLogError::Connection(e.to_string()))?;

            let mut query = audit_dsl::audit_logs.into_boxed();

            if let Some(tenant_id) = q.tenant_id {
                {
                    query = query.filter(audit_dsl::tenant_id.eq(tenant_id));
                }
            }
            if let Some(platform_id) = q.platform_id {
                query = query.filter(audit_dsl::platform_id.eq(platform_id));
            }
            if let Some(user_id) = q.user_id {
                query = query.filter(audit_dsl::user_id.eq(user_id));
            }
            if let Some(action) = q.action {
                query = query.filter(audit_dsl::action.eq(action.as_str()));
            }
            if let Some(resource_type) = q.resource_type {
                query = query.filter(audit_dsl::resource_type.eq(resource_type));
            }
            if let Some(resource_id) = q.resource_id {
                query = query.filter(audit_dsl::resource_id.eq(resource_id));
            }
            if let Some(success) = q.success {
                query = query.filter(audit_dsl::success.eq(success));
            }
            if let Some(start) = q.start_time {
                {
                    query = query.filter(audit_dsl::created_at.ge(start));
                }
            }
            if let Some(end) = q.end_time {
                {
                    query = query.filter(audit_dsl::created_at.le(end));
                }
            }

            use diesel::dsl::count_star;
            let cnt: i64 = query
                .select(count_star())
                .first(&mut conn)
                .map_err(|e| AuditLogError::Query(e.to_string()))?;
            Ok(cnt as u64)
        })
        .await;

        match result {
            Ok(Ok(c)) => Ok(c),
            Ok(Err(e)) => Err(e),
            Err(e) => Err(AuditLogError::Query(format!(
                "Task execution failed: {}",
                e
            ))),
        }
    }
}
