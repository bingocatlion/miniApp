//! Diesel ModerationKeyword Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;
use uuid::Uuid;

use crate::db::DbPool;
use crate::repository::chat_channel_entities::{
    ModerationKeywordEntity, NewModerationKeywordEntity, UpdateModerationKeywordEntity,
};
use crate::repository::chat_channel_traits::ModerationKeywordRepository;
use crate::repository::RepositoryError;
use crate::schema::moderation_keywords;

#[derive(Debug, Clone, Queryable)]
struct ModerationKeywordRow {
    id: i64,
    tenant_id: Uuid,
    keyword: String,
    enabled: bool,
    version: i64,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = moderation_keywords)]
struct NewModerationKeywordRow {
    tenant_id: Uuid,
    keyword: String,
    enabled: bool,
    version: i64,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, AsChangeset, Default)]
#[diesel(table_name = moderation_keywords)]
struct UpdateModerationKeywordRow {
    keyword: Option<String>,
    enabled: Option<bool>,
    version: Option<i64>,
    updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

fn normalize_keyword(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

fn to_entity(row: ModerationKeywordRow) -> ModerationKeywordEntity {
    ModerationKeywordEntity {
        id: row.id,
        tenant_id: row.tenant_id,
        keyword: row.keyword,
        enabled: row.enabled,
        version: row.version,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

pub struct DieselModerationKeywordRepository {
    pool: DbPool,
}

impl DieselModerationKeywordRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ModerationKeywordRepository for DieselModerationKeywordRepository {
    async fn list_by_tenant(
        &self,
        tenant_id_value: Uuid,
    ) -> Result<Vec<ModerationKeywordEntity>, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let db_tenant_id = crate::db_types::as_db_uuid(tenant_id_value);
            let rows = moderation_keywords::table
                .filter(moderation_keywords::tenant_id.eq(db_tenant_id))
                .order((
                    moderation_keywords::keyword.asc(),
                    moderation_keywords::id.asc(),
                ))
                .load::<ModerationKeywordRow>(&mut conn)?;
            Ok(rows.into_iter().map(to_entity).collect())
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn create(
        &self,
        entity: NewModerationKeywordEntity,
    ) -> Result<ModerationKeywordEntity, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let normalized = normalize_keyword(&entity.keyword);
            if normalized.is_empty() {
                return Err(RepositoryError::Validation(
                    "moderation keyword cannot be empty".to_string(),
                ));
            }

            let db_tenant_id = crate::db_types::as_db_uuid(entity.tenant_id);
            let exists = moderation_keywords::table
                .filter(moderation_keywords::tenant_id.eq(db_tenant_id))
                .select((moderation_keywords::id, moderation_keywords::keyword))
                .load::<(i64, String)>(&mut conn)?
                .into_iter()
                .any(|(_, keyword)| keyword.eq_ignore_ascii_case(&normalized));
            if exists {
                return Err(RepositoryError::AlreadyExists(format!(
                    "moderation keyword '{}' already exists",
                    normalized
                )));
            }

            let now = Utc::now();
            let new_row = NewModerationKeywordRow {
                tenant_id: entity.tenant_id,
                keyword: normalized,
                enabled: true,
                version: 1,
                created_at: now,
                updated_at: now,
            };

            let inserted = diesel::insert_into(moderation_keywords::table)
                .values(new_row)
                .get_result::<ModerationKeywordRow>(&mut conn)?;

            Ok(to_entity(inserted))
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn update(
        &self,
        tenant_id_value: Uuid,
        id_value: i64,
        update: UpdateModerationKeywordEntity,
    ) -> Result<ModerationKeywordEntity, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let db_tenant_id = crate::db_types::as_db_uuid(tenant_id_value);

            let current = moderation_keywords::table
                .filter(moderation_keywords::tenant_id.eq(db_tenant_id))
                .filter(moderation_keywords::id.eq(id_value))
                .first::<ModerationKeywordRow>(&mut conn)
                .optional()?
                .ok_or_else(|| {
                    RepositoryError::NotFound(format!("keyword {} not found", id_value))
                })?;

            let normalized_keyword = if let Some(keyword) = update.keyword.as_ref() {
                let normalized = normalize_keyword(keyword);
                if normalized.is_empty() {
                    return Err(RepositoryError::Validation(
                        "moderation keyword cannot be empty".to_string(),
                    ));
                }

                let exists = moderation_keywords::table
                    .filter(moderation_keywords::tenant_id.eq(db_tenant_id))
                    .select((moderation_keywords::id, moderation_keywords::keyword))
                    .load::<(i64, String)>(&mut conn)?
                    .into_iter()
                    .any(|(id, value)| id != id_value && value.eq_ignore_ascii_case(&normalized));
                if exists {
                    return Err(RepositoryError::AlreadyExists(format!(
                        "moderation keyword '{}' already exists",
                        normalized
                    )));
                }
                Some(normalized)
            } else {
                None
            };

            if normalized_keyword.is_none() && update.enabled.is_none() {
                return Ok(to_entity(current));
            }

            let changes = UpdateModerationKeywordRow {
                keyword: normalized_keyword,
                enabled: update.enabled,
                version: Some(current.version.saturating_add(1)),
                updated_at: Some(Utc::now()),
            };

            {
                let row = diesel::update(
                    moderation_keywords::table
                        .filter(moderation_keywords::tenant_id.eq(db_tenant_id))
                        .filter(moderation_keywords::id.eq(id_value)),
                )
                .set(changes)
                .get_result::<ModerationKeywordRow>(&mut conn)
                .optional()?
                .ok_or_else(|| {
                    RepositoryError::NotFound(format!("keyword {} not found", id_value))
                })?;
                Ok(to_entity(row))
            }
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn delete(&self, tenant_id_value: Uuid, id_value: i64) -> Result<(), RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let db_tenant_id = crate::db_types::as_db_uuid(tenant_id_value);
            let affected = diesel::delete(
                moderation_keywords::table
                    .filter(moderation_keywords::tenant_id.eq(db_tenant_id))
                    .filter(moderation_keywords::id.eq(id_value)),
            )
            .execute(&mut conn)?;
            if affected == 0 {
                return Err(RepositoryError::NotFound(format!(
                    "keyword {} not found",
                    id_value
                )));
            }
            Ok(())
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }
}
