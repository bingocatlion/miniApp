//! Diesel MatchmakingTemplate Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;

use crate::db::DbPool;
use crate::repository::chat_channel_entities::{
    MatchmakingTemplateEntity, NewMatchmakingTemplateEntity, UpdateMatchmakingTemplateEntity,
};
use crate::repository::chat_channel_traits::MatchmakingTemplateRepository;
use crate::repository::traits::{PagedResult, Pagination};
use crate::repository::RepositoryError;
use crate::schema::matchmaking_templates;

#[derive(Debug, Clone, Queryable)]
struct MatchmakingTemplateRow {
    pub id: i64,
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub total_seats: i32,
    pub enabled: bool,
    pub source_matchmaking_id: Option<i64>,
    pub metadata: Option<serde_json::Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub app_id: i64,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = matchmaking_templates)]
struct NewMatchmakingTemplateRow {
    pub app_id: i64,
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub total_seats: i32,
    pub enabled: bool,
    pub source_matchmaking_id: Option<i64>,
    pub metadata: Option<serde_json::Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, AsChangeset, Default)]
#[diesel(table_name = matchmaking_templates)]
struct UpdateMatchmakingTemplateRow {
    pub title: Option<String>,
    pub game: Option<String>,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub total_seats: Option<i32>,
    pub enabled: Option<bool>,
    pub source_matchmaking_id: Option<Option<i64>>,
    pub metadata: Option<Option<serde_json::Value>>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

fn normalize_text(raw: &str) -> String {
    raw.trim().to_string()
}

fn normalize_nullable_text(raw: Option<String>) -> Option<String> {
    raw.and_then(|value| {
        let normalized = normalize_text(&value);
        if normalized.is_empty() {
            None
        } else {
            Some(normalized)
        }
    })
}

fn to_entity(row: MatchmakingTemplateRow) -> MatchmakingTemplateEntity {
    MatchmakingTemplateEntity {
        id: row.id,
        title: row.title,
        game: row.game,
        mode: row.mode,
        rank: row.rank,
        total_seats: row.total_seats,
        enabled: row.enabled,
        source_matchmaking_id: row.source_matchmaking_id,
        metadata: row.metadata,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

pub struct DieselMatchmakingTemplateRepository {
    pool: DbPool,
}

impl DieselMatchmakingTemplateRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl MatchmakingTemplateRepository for DieselMatchmakingTemplateRepository {
    async fn find_by_id(
        &self,
        id_value: i64,
    ) -> Result<Option<MatchmakingTemplateEntity>, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let row = matchmaking_templates::table
                .filter(matchmaking_templates::id.eq(id_value))
                .first::<MatchmakingTemplateRow>(&mut conn)
                .optional()?;
            Ok(row.map(to_entity))
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn create(
        &self,
        entity: NewMatchmakingTemplateEntity,
    ) -> Result<MatchmakingTemplateEntity, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let title = normalize_text(&entity.title);
            if title.is_empty() {
                return Err(RepositoryError::Validation(
                    "matchmaking template title cannot be empty".to_string(),
                ));
            }
            let game = normalize_text(&entity.game);
            if game.is_empty() {
                return Err(RepositoryError::Validation(
                    "matchmaking template game cannot be empty".to_string(),
                ));
            }
            if entity.total_seats < 1 {
                return Err(RepositoryError::Validation(
                    "matchmaking template total_seats must be greater than 0".to_string(),
                ));
            }

            let now = Utc::now();
            let row = NewMatchmakingTemplateRow {
                app_id: crate::config::get_default_app_id(),
                title,
                game,
                mode: normalize_nullable_text(entity.mode),
                rank: normalize_nullable_text(entity.rank),
                total_seats: entity.total_seats,
                enabled: entity.enabled,
                source_matchmaking_id: entity.source_matchmaking_id,
                metadata: entity.metadata,
                created_at: now,
                updated_at: now,
            };

            let inserted = diesel::insert_into(matchmaking_templates::table)
                .values(row)
                .get_result::<MatchmakingTemplateRow>(&mut conn)?;

            Ok(to_entity(inserted))
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn update(
        &self,
        id_value: i64,
        update: UpdateMatchmakingTemplateEntity,
    ) -> Result<MatchmakingTemplateEntity, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let current = matchmaking_templates::table
                .filter(matchmaking_templates::id.eq(id_value))
                .first::<MatchmakingTemplateRow>(&mut conn)
                .optional()?
                .ok_or_else(|| {
                    RepositoryError::NotFound(format!("template {} not found", id_value))
                })?;

            let title = match update.title {
                Some(title) => {
                    let normalized = normalize_text(&title);
                    if normalized.is_empty() {
                        return Err(RepositoryError::Validation(
                            "matchmaking template title cannot be empty".to_string(),
                        ));
                    }
                    Some(normalized)
                }
                None => None,
            };
            let game = match update.game {
                Some(game) => {
                    let normalized = normalize_text(&game);
                    if normalized.is_empty() {
                        return Err(RepositoryError::Validation(
                            "matchmaking template game cannot be empty".to_string(),
                        ));
                    }
                    Some(normalized)
                }
                None => None,
            };
            if let Some(total_seats) = update.total_seats {
                if total_seats < 1 {
                    return Err(RepositoryError::Validation(
                        "matchmaking template total_seats must be greater than 0".to_string(),
                    ));
                }
            }

            let changes = UpdateMatchmakingTemplateRow {
                title,
                game,
                mode: normalize_nullable_text(update.mode),
                rank: normalize_nullable_text(update.rank),
                total_seats: update.total_seats,
                enabled: update.enabled,
                source_matchmaking_id: update.source_matchmaking_id,
                metadata: update.metadata,
                updated_at: Some(Utc::now()),
            };

            let no_changes = changes.title.is_none()
                && changes.game.is_none()
                && changes.mode.is_none()
                && changes.rank.is_none()
                && changes.total_seats.is_none()
                && changes.enabled.is_none()
                && changes.source_matchmaking_id.is_none()
                && changes.metadata.is_none();
            if no_changes {
                return Ok(to_entity(current));
            }

            {
                let row = diesel::update(
                    matchmaking_templates::table.filter(matchmaking_templates::id.eq(id_value)),
                )
                .set(changes)
                .get_result::<MatchmakingTemplateRow>(&mut conn)?;
                Ok(to_entity(row))
            }
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn delete(&self, id_value: i64) -> Result<(), RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let affected = diesel::delete(
                matchmaking_templates::table.filter(matchmaking_templates::id.eq(id_value)),
            )
            .execute(&mut conn)?;
            if affected == 0 {
                return Err(RepositoryError::NotFound(format!(
                    "template {} not found",
                    id_value
                )));
            }
            Ok(())
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn list(
        &self,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingTemplateEntity>, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let offset = ((page - 1) * page_size) as i64;

            let total = matchmaking_templates::table
                .count()
                .get_result::<i64>(&mut conn)?;
            let rows = matchmaking_templates::table
                .order((
                    matchmaking_templates::updated_at.desc(),
                    matchmaking_templates::id.desc(),
                ))
                .offset(offset)
                .limit(page_size as i64)
                .load::<MatchmakingTemplateRow>(&mut conn)?;

            Ok(PagedResult {
                items: rows.into_iter().map(to_entity).collect(),
                total,
                page,
                page_size,
            })
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }
}
