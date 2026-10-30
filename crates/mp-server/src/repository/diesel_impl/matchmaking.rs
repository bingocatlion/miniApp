//! Diesel Matchmaking Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;

use super::like_utils::escape_like_contains_pattern;
use crate::db::DbPool;
use crate::repository::chat_channel_entities::{
    MatchmakingEntity, MatchmakingFilter, MatchmakingStatus, NewMatchmakingEntity,
    UpdateMatchmakingEntity,
};
use crate::repository::chat_channel_traits::MatchmakingRepository;
use crate::repository::traits::{PagedResult, Pagination};
use crate::repository::RepositoryError;
use crate::schema::matchmaking;

#[derive(Debug, Clone, Queryable)]
struct MatchmakingRow {
    pub id: i64,
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub start_time: Option<chrono::DateTime<chrono::Utc>>,
    pub total_seats: i32,
    pub filled_seats: i32,
    pub chat_id: i64,
    pub message_id: i64,
    pub status: String,
    pub creator_id: i64,
    pub template_id: Option<i64>,
    pub metadata: Option<serde_json::Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub app_id: i64,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = matchmaking)]
struct NewMatchmakingRow {
    pub app_id: i64,
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub start_time: Option<chrono::DateTime<chrono::Utc>>,
    pub total_seats: i32,
    pub filled_seats: i32,
    pub chat_id: i64,
    pub message_id: i64,
    pub status: String,
    pub creator_id: i64,
    pub template_id: Option<i64>,
    pub metadata: Option<serde_json::Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, AsChangeset, Default)]
#[diesel(table_name = matchmaking)]
struct UpdateMatchmakingRow {
    pub title: Option<String>,
    pub filled_seats: Option<i32>,
    pub status: Option<String>,
    pub start_time: Option<chrono::DateTime<chrono::Utc>>,
    pub metadata: Option<serde_json::Value>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

fn status_to_db(status: MatchmakingStatus) -> String {
    status.to_string()
}

fn status_from_db(raw: &str) -> Result<MatchmakingStatus, RepositoryError> {
    match raw {
        "waiting" => Ok(MatchmakingStatus::Waiting),
        "in_progress" => Ok(MatchmakingStatus::InProgress),
        "finished" => Ok(MatchmakingStatus::Finished),
        "cancelled" => Ok(MatchmakingStatus::Cancelled),
        _ => Err(RepositoryError::Serialization(format!(
            "invalid matchmaking status in db: {}",
            raw
        ))),
    }
}

fn to_entity(row: MatchmakingRow) -> Result<MatchmakingEntity, RepositoryError> {
    Ok(MatchmakingEntity {
        id: row.id,
        title: row.title,
        game: row.game,
        mode: row.mode,
        rank: row.rank,
        start_time: row.start_time,
        total_seats: row.total_seats,
        filled_seats: row.filled_seats,
        chat_id: row.chat_id,
        message_id: row.message_id,
        status: status_from_db(&row.status)?,
        creator_id: row.creator_id,
        template_id: row.template_id,
        metadata: row.metadata,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

pub struct DieselMatchmakingRepository {
    pool: DbPool,
}

impl DieselMatchmakingRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl MatchmakingRepository for DieselMatchmakingRepository {
    async fn find_by_id(
        &self,
        id_value: i64,
    ) -> Result<Option<MatchmakingEntity>, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let row = matchmaking::table
                .filter(matchmaking::id.eq(id_value))
                .first::<MatchmakingRow>(&mut conn)
                .optional()?;

            row.map(to_entity).transpose()
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn find_by_chat_message(
        &self,
        chat_id_value: i64,
        message_id_value: i64,
    ) -> Result<Option<MatchmakingEntity>, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let row = matchmaking::table
                .filter(matchmaking::chat_id.eq(chat_id_value))
                .filter(matchmaking::message_id.eq(message_id_value))
                .first::<MatchmakingRow>(&mut conn)
                .optional()?;

            row.map(to_entity).transpose()
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn create(
        &self,
        entity: NewMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let now = Utc::now();

            let row = NewMatchmakingRow {
                app_id: crate::config::get_default_app_id(),
                title: entity.title,
                game: entity.game,
                mode: entity.mode,
                rank: entity.rank,
                start_time: entity.start_time,
                total_seats: entity.total_seats,
                filled_seats: 1,
                chat_id: entity.chat_id,
                message_id: entity.message_id,
                status: status_to_db(MatchmakingStatus::Waiting),
                creator_id: entity.creator_id,
                template_id: entity.template_id,
                metadata: entity.metadata,
                created_at: now,
                updated_at: now,
            };

            let inserted = diesel::insert_into(matchmaking::table)
                .values(row)
                .get_result::<MatchmakingRow>(&mut conn)?;

            to_entity(inserted)
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn update(
        &self,
        id_value: i64,
        update: UpdateMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;

            let update_row = UpdateMatchmakingRow {
                title: update.title,
                filled_seats: update.filled_seats,
                status: update.status.map(status_to_db),
                start_time: update.start_time,
                metadata: update.metadata,
                updated_at: Some(Utc::now()),
            };

            let updated = diesel::update(matchmaking::table.filter(matchmaking::id.eq(id_value)))
                .set(update_row)
                .get_result::<MatchmakingRow>(&mut conn)?;

            to_entity(updated)
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn search(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingEntity>, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;

            let mut count_query = matchmaking::table.into_boxed();
            if let Some(game) = filter.game.as_ref() {
                let pattern = format!("%{}%", escape_like_contains_pattern(game.trim()));
                count_query = count_query.filter(matchmaking::game.like(pattern).escape('\\'));
            }
            if let Some(mode) = filter.mode.as_ref() {
                let pattern = format!("%{}%", escape_like_contains_pattern(mode.trim()));
                count_query = count_query.filter(matchmaking::mode.like(pattern).escape('\\'));
            }
            if let Some(status) = filter.status {
                count_query = count_query.filter(matchmaking::status.eq(status_to_db(status)));
            }
            if let Some(creator_id) = filter.creator_id {
                count_query = count_query.filter(matchmaking::creator_id.eq(creator_id));
            }
            if let Some(start_time_after) = filter.start_time_after {
                count_query = count_query.filter(
                    matchmaking::start_time.ge(crate::db_types::as_db_time(start_time_after)),
                );
            }
            if let Some(start_time_before) = filter.start_time_before {
                count_query = count_query.filter(
                    matchmaking::start_time.le(crate::db_types::as_db_time(start_time_before)),
                );
            }
            if let Some(has_open_seats) = filter.has_open_seats {
                if has_open_seats {
                    count_query =
                        count_query.filter(matchmaking::filled_seats.lt(matchmaking::total_seats));
                } else {
                    count_query =
                        count_query.filter(matchmaking::filled_seats.ge(matchmaking::total_seats));
                }
            }

            let total = count_query.count().get_result::<i64>(&mut conn)?;

            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let offset = ((page - 1) * page_size) as i64;

            let mut list_query = matchmaking::table.into_boxed();
            if let Some(game) = filter.game.as_ref() {
                let pattern = format!("%{}%", escape_like_contains_pattern(game.trim()));
                list_query = list_query.filter(matchmaking::game.like(pattern).escape('\\'));
            }
            if let Some(mode) = filter.mode.as_ref() {
                let pattern = format!("%{}%", escape_like_contains_pattern(mode.trim()));
                list_query = list_query.filter(matchmaking::mode.like(pattern).escape('\\'));
            }
            if let Some(status) = filter.status {
                list_query = list_query.filter(matchmaking::status.eq(status_to_db(status)));
            }
            if let Some(creator_id) = filter.creator_id {
                list_query = list_query.filter(matchmaking::creator_id.eq(creator_id));
            }
            if let Some(start_time_after) = filter.start_time_after {
                list_query = list_query.filter(
                    matchmaking::start_time.ge(crate::db_types::as_db_time(start_time_after)),
                );
            }
            if let Some(start_time_before) = filter.start_time_before {
                list_query = list_query.filter(
                    matchmaking::start_time.le(crate::db_types::as_db_time(start_time_before)),
                );
            }
            if let Some(has_open_seats) = filter.has_open_seats {
                if has_open_seats {
                    list_query =
                        list_query.filter(matchmaking::filled_seats.lt(matchmaking::total_seats));
                } else {
                    list_query =
                        list_query.filter(matchmaking::filled_seats.ge(matchmaking::total_seats));
                }
            }

            let rows = list_query
                .order((matchmaking::updated_at.desc(), matchmaking::id.desc()))
                .offset(offset)
                .limit(page_size as i64)
                .load::<MatchmakingRow>(&mut conn)?;

            let mut items = Vec::with_capacity(rows.len());
            for row in rows {
                items.push(to_entity(row)?);
            }

            Ok(PagedResult {
                items,
                total,
                page,
                page_size,
            })
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn increment_seats(&self, id_value: i64) -> Result<i32, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;

            let affected = diesel::update(
                matchmaking::table
                    .filter(matchmaking::id.eq(id_value))
                    .filter(matchmaking::filled_seats.lt(matchmaking::total_seats)),
            )
            .set((
                matchmaking::filled_seats.eq(matchmaking::filled_seats + 1),
                matchmaking::updated_at.eq(crate::db_types::as_db_time(Utc::now())),
            ))
            .execute(&mut conn)?;

            if affected > 0 {
                let seats = matchmaking::table
                    .filter(matchmaking::id.eq(id_value))
                    .select(matchmaking::filled_seats)
                    .first::<i32>(&mut conn)?;
                return Ok(seats);
            }

            let exists = matchmaking::table
                .filter(matchmaking::id.eq(id_value))
                .select(diesel::dsl::count_star().gt(0))
                .get_result::<bool>(&mut conn)?;

            if exists {
                Err(RepositoryError::Validation(format!(
                    "matchmaking {} is full",
                    id_value
                )))
            } else {
                Err(RepositoryError::NotFound(format!(
                    "matchmaking {} not found",
                    id_value
                )))
            }
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn decrement_seats(&self, id_value: i64) -> Result<i32, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;

            let affected = diesel::update(
                matchmaking::table
                    .filter(matchmaking::id.eq(id_value))
                    .filter(matchmaking::filled_seats.gt(0)),
            )
            .set((
                matchmaking::filled_seats.eq(matchmaking::filled_seats - 1),
                matchmaking::updated_at.eq(crate::db_types::as_db_time(Utc::now())),
            ))
            .execute(&mut conn)?;

            if affected > 0 {
                let seats = matchmaking::table
                    .filter(matchmaking::id.eq(id_value))
                    .select(matchmaking::filled_seats)
                    .first::<i32>(&mut conn)?;
                return Ok(seats);
            }

            let exists = matchmaking::table
                .filter(matchmaking::id.eq(id_value))
                .select(diesel::dsl::count_star().gt(0))
                .get_result::<bool>(&mut conn)?;

            if exists {
                Err(RepositoryError::Validation(format!(
                    "matchmaking {} has no occupied seats",
                    id_value
                )))
            } else {
                Err(RepositoryError::NotFound(format!(
                    "matchmaking {} not found",
                    id_value
                )))
            }
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn has_database_url() -> bool {
        if false {
            env::var("MYSQL_DATABASE_URL")
                .or_else(|_| env::var("DATABASE_URL"))
                .is_ok()
        } else if false {
            true
        } else {
            env::var("DATABASE_URL").is_ok()
        }
    }

    fn try_get_test_repository() -> Option<(DieselMatchmakingRepository, DbPool)> {
        if !has_database_url() {
            println!("⚠️ Skipping DieselMatchmakingRepository tests: database URL not set");
            return None;
        }

        let pool = match crate::db::establish_connection_pool() {
            Ok(pool) => pool,
            Err(err) => {
                println!(
                    "⚠️ Skipping DieselMatchmakingRepository tests: failed to connect DB: {}",
                    err
                );
                return None;
            }
        };

        if let Err(err) = ensure_matchmaking_table(&pool) {
            println!(
                "⚠️ Skipping DieselMatchmakingRepository tests: failed to prepare table: {}",
                err
            );
            return None;
        }

        Some((DieselMatchmakingRepository::new(pool.clone()), pool))
    }

    fn ensure_matchmaking_table(pool: &DbPool) -> Result<(), RepositoryError> {
        let mut conn = pool.get()?;
        let create_sql = if false {
            "CREATE TABLE IF NOT EXISTS public.matchmaking (\
                id BIGINT PRIMARY KEY AUTO_INCREMENT,\
                app_id BIGINT NOT NULL DEFAULT 0,\
                title VARCHAR(255) NOT NULL,\
                game VARCHAR(100) NOT NULL,\
                mode VARCHAR(100),\
                `rank` VARCHAR(100),\
                start_time DATETIME,\
                total_seats INTEGER NOT NULL,\
                filled_seats INTEGER NOT NULL DEFAULT 1,\
                chat_id BIGINT NOT NULL,\
                message_id BIGINT NOT NULL,\
                status VARCHAR(32) NOT NULL DEFAULT 'waiting',\
                creator_id BIGINT NOT NULL,\
                template_id BIGINT,\
                metadata JSON,\
                created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,\
                updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,\
                UNIQUE (chat_id, message_id)\
            )"
        } else if false {
            "CREATE TABLE IF NOT EXISTS public.matchmaking (\
                id INTEGER PRIMARY KEY AUTOINCREMENT,\
                app_id INTEGER NOT NULL DEFAULT 0,\
                title TEXT NOT NULL,\
                game TEXT NOT NULL,\
                mode TEXT,\
                rank TEXT,\
                start_time TEXT,\
                total_seats INTEGER NOT NULL,\
                filled_seats INTEGER NOT NULL DEFAULT 1,\
                chat_id INTEGER NOT NULL,\
                message_id INTEGER NOT NULL,\
                status TEXT NOT NULL DEFAULT 'waiting',\
                creator_id INTEGER NOT NULL,\
                template_id INTEGER,\
                metadata TEXT,\
                created_at TEXT NOT NULL DEFAULT (datetime('now')),\
                updated_at TEXT NOT NULL DEFAULT (datetime('now')),\
                UNIQUE (chat_id, message_id)\
            )"
        } else {
            "CREATE TABLE IF NOT EXISTS public.matchmaking (\
                id BIGSERIAL PRIMARY KEY,\
                app_id BIGINT NOT NULL DEFAULT 0,\
                title VARCHAR(255) NOT NULL,\
                game VARCHAR(100) NOT NULL,\
                mode VARCHAR(100),\
                rank VARCHAR(100),\
                start_time TIMESTAMPTZ,\
                total_seats INTEGER NOT NULL CHECK (total_seats >= 1),\
                filled_seats INTEGER NOT NULL DEFAULT 1 CHECK (filled_seats >= 0),\
                chat_id BIGINT NOT NULL,\
                message_id BIGINT NOT NULL,\
                status VARCHAR(32) NOT NULL DEFAULT 'waiting',\
                creator_id BIGINT NOT NULL,\
                template_id BIGINT,\
                metadata JSONB,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                UNIQUE (chat_id, message_id)\
            )"
        };
        diesel::sql_query(create_sql).execute(&mut conn)?;
        let alter_sql = if false {
            "ALTER TABLE matchmaking ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0"
        } else if false {
            "ALTER TABLE matchmaking ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0"
        } else {
            "ALTER TABLE matchmaking ADD COLUMN IF NOT EXISTS app_id BIGINT NOT NULL DEFAULT 0"
        };
        if let Err(error) = diesel::sql_query(alter_sql).execute(&mut conn) {
            let message = error.to_string().to_ascii_lowercase();
            if !message.contains("duplicate column")
                && !message.contains("already exists")
                && !message.contains("column app_id")
            {
                return Err(error.into());
            }
        }
        Ok(())
    }

    fn cleanup_chat(pool: &DbPool, chat_id_value: i64) -> Result<(), RepositoryError> {
        let mut conn = pool.get()?;
        diesel::delete(matchmaking::table.filter(matchmaking::chat_id.eq(chat_id_value)))
            .execute(&mut conn)?;
        Ok(())
    }

    fn unique_chat_id(suffix: i64) -> i64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as i64;
        nanos.saturating_mul(10).saturating_add(suffix)
    }

    #[tokio::test]
    async fn test_create_find_update_roundtrip() {
        let (repo, pool) = match try_get_test_repository() {
            Some(v) => v,
            None => return,
        };

        let chat_id_value = unique_chat_id(1);
        cleanup_chat(&pool, chat_id_value).unwrap();

        let created = repo
            .create(NewMatchmakingEntity {
                title: "diesel-roundtrip".to_string(),
                game: "lol".to_string(),
                mode: Some("ranked".to_string()),
                rank: Some("diamond".to_string()),
                start_time: Some(Utc::now()),
                total_seats: 5,
                chat_id: chat_id_value,
                message_id: 9001,
                creator_id: 42,
                template_id: None,
                metadata: Some(serde_json::json!({"source": "test"})),
            })
            .await
            .unwrap();

        assert_eq!(created.filled_seats, 1);
        assert_eq!(created.status, MatchmakingStatus::Waiting);

        let by_id = repo.find_by_id(created.id).await.unwrap().unwrap();
        assert_eq!(by_id.chat_id, chat_id_value);

        let by_chat_message = repo
            .find_by_chat_message(chat_id_value, 9001)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(by_chat_message.id, created.id);

        let updated = repo
            .update(
                created.id,
                UpdateMatchmakingEntity {
                    title: Some("diesel-roundtrip-updated".to_string()),
                    status: Some(MatchmakingStatus::InProgress),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        assert_eq!(updated.title, "diesel-roundtrip-updated");
        assert_eq!(updated.status, MatchmakingStatus::InProgress);

        cleanup_chat(&pool, chat_id_value).unwrap();
    }

    #[tokio::test]
    async fn test_increment_and_decrement_with_bounds() {
        let (repo, pool) = match try_get_test_repository() {
            Some(v) => v,
            None => return,
        };

        let chat_id_value = unique_chat_id(2);
        cleanup_chat(&pool, chat_id_value).unwrap();

        let created = repo
            .create(NewMatchmakingEntity {
                title: "diesel-seats".to_string(),
                game: "valorant".to_string(),
                mode: None,
                rank: None,
                start_time: None,
                total_seats: 2,
                chat_id: chat_id_value,
                message_id: 9002,
                creator_id: 99,
                template_id: None,
                metadata: None,
            })
            .await
            .unwrap();

        let filled = repo.increment_seats(created.id).await.unwrap();
        assert_eq!(filled, 2);

        let full_err = repo.increment_seats(created.id).await.unwrap_err();
        assert!(matches!(full_err, RepositoryError::Validation(_)));

        let filled = repo.decrement_seats(created.id).await.unwrap();
        assert_eq!(filled, 1);

        let filled = repo.decrement_seats(created.id).await.unwrap();
        assert_eq!(filled, 0);

        let empty_err = repo.decrement_seats(created.id).await.unwrap_err();
        assert!(matches!(empty_err, RepositoryError::Validation(_)));

        cleanup_chat(&pool, chat_id_value).unwrap();
    }

    #[tokio::test]
    async fn test_search_filters_status_and_game() {
        let (repo, pool) = match try_get_test_repository() {
            Some(v) => v,
            None => return,
        };

        let chat_id_value = unique_chat_id(3);
        cleanup_chat(&pool, chat_id_value).unwrap();

        let first = repo
            .create(NewMatchmakingEntity {
                title: "search-a".to_string(),
                game: "lol".to_string(),
                mode: Some("ranked".to_string()),
                rank: None,
                start_time: None,
                total_seats: 5,
                chat_id: chat_id_value,
                message_id: 9003,
                creator_id: 7,
                template_id: None,
                metadata: None,
            })
            .await
            .unwrap();

        let second = repo
            .create(NewMatchmakingEntity {
                title: "search-b".to_string(),
                game: "valorant".to_string(),
                mode: None,
                rank: None,
                start_time: None,
                total_seats: 3,
                chat_id: chat_id_value,
                message_id: 9004,
                creator_id: 7,
                template_id: None,
                metadata: None,
            })
            .await
            .unwrap();

        repo.update(
            second.id,
            UpdateMatchmakingEntity {
                status: Some(MatchmakingStatus::Finished),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let filtered = repo
            .search(
                MatchmakingFilter {
                    game: Some("lol".to_string()),
                    status: Some(MatchmakingStatus::Waiting),
                    creator_id: Some(7),
                    has_open_seats: Some(true),
                    ..Default::default()
                },
                Pagination {
                    page: 1,
                    page_size: 20,
                },
            )
            .await
            .unwrap();

        assert_eq!(filtered.total, 1);
        assert_eq!(filtered.items[0].id, first.id);

        cleanup_chat(&pool, chat_id_value).unwrap();
    }
}
