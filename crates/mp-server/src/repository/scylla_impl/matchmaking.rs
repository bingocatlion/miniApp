//! ScyllaDB Matchmaking + MatchmakingTemplate repositories (native)

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use scylla::{DeserializeRow, SerializeRow};
use std::sync::Arc;

use crate::repository::chat_channel_entities::{
    MatchmakingEntity, MatchmakingFilter, MatchmakingStatus, MatchmakingTemplateEntity,
    NewMatchmakingEntity, NewMatchmakingTemplateEntity, UpdateMatchmakingEntity,
    UpdateMatchmakingTemplateEntity,
};
use crate::repository::chat_channel_traits::{
    MatchmakingRepository, MatchmakingTemplateRepository,
};
use crate::repository::traits::{PagedResult, Pagination};
use crate::repository::RepositoryError;

// ============================================================================
// Row helpers
// ============================================================================

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct MatchmakingRow {
    id: i64,
    app_id: i64,
    title: String,
    game: String,
    mode: Option<String>,
    rank: Option<String>,
    start_time: Option<DateTime<Utc>>,
    total_seats: i32,
    filled_seats: i32,
    chat_id: i64,
    message_id: i64,
    status: String,
    creator_id: i64,
    template_id: Option<i64>,
    metadata: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(SerializeRow)]
#[scylla(crate = scylla)]
struct InsertMatchmakingRow {
    app_id: i64,
    id: i64,
    title: String,
    game: String,
    mode: Option<String>,
    rank: Option<String>,
    start_time: Option<DateTime<Utc>>,
    total_seats: i32,
    filled_seats: i32,
    chat_id: i64,
    message_id: i64,
    status: String,
    creator_id: i64,
    template_id: Option<i64>,
    metadata: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct MatchmakingTemplateRow {
    id: i64,
    app_id: i64,
    title: String,
    game: String,
    mode: Option<String>,
    rank: Option<String>,
    total_seats: i32,
    enabled: bool,
    source_matchmaking_id: Option<i64>,
    metadata: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(SerializeRow)]
#[scylla(crate = scylla)]
struct InsertMatchmakingTemplateRow {
    app_id: i64,
    id: i64,
    title: String,
    game: String,
    mode: Option<String>,
    rank: Option<String>,
    total_seats: i32,
    enabled: bool,
    source_matchmaking_id: Option<i64>,
    metadata: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

fn status_from_str(s: &str) -> Result<MatchmakingStatus, RepositoryError> {
    match s {
        "waiting" => Ok(MatchmakingStatus::Waiting),
        "in_progress" => Ok(MatchmakingStatus::InProgress),
        "finished" => Ok(MatchmakingStatus::Finished),
        "cancelled" => Ok(MatchmakingStatus::Cancelled),
        _ => Err(RepositoryError::Serialization(format!(
            "invalid matchmaking status: {}",
            s
        ))),
    }
}

fn row_to_entity(row: MatchmakingRow) -> Result<MatchmakingEntity, RepositoryError> {
    let metadata = row
        .metadata
        .as_deref()
        .map(|s| serde_json::from_str(s))
        .transpose()
        .map_err(|e| RepositoryError::Serialization(e.to_string()))?;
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
        status: status_from_str(&row.status)?,
        creator_id: row.creator_id,
        template_id: row.template_id,
        metadata,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

fn template_row_to_entity(
    row: MatchmakingTemplateRow,
) -> Result<MatchmakingTemplateEntity, RepositoryError> {
    let metadata = row
        .metadata
        .as_deref()
        .map(|s| serde_json::from_str(s))
        .transpose()
        .map_err(|e| RepositoryError::Serialization(e.to_string()))?;
    Ok(MatchmakingTemplateEntity {
        id: row.id,
        title: row.title,
        game: row.game,
        mode: row.mode,
        rank: row.rank,
        total_seats: row.total_seats,
        enabled: row.enabled,
        source_matchmaking_id: row.source_matchmaking_id,
        metadata,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

fn get_app_id() -> i64 {
    crate::config::get_default_app_id()
}

// ============================================================================
// ScyllaMatchmakingRepository
// ============================================================================

#[derive(Clone)]
pub struct ScyllaMatchmakingRepository {
    session: Arc<Session>,
}

impl ScyllaMatchmakingRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS matchmaking (\
                    app_id bigint,\
                    id bigint,\
                    title text,\
                    game text,\
                    mode text,\
                    rank text,\
                    start_time timestamp,\
                    total_seats int,\
                    filled_seats int,\
                    chat_id bigint,\
                    message_id bigint,\
                    status text,\
                    creator_id bigint,\
                    template_id bigint,\
                    metadata text,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    PRIMARY KEY ((app_id), id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        self.session
            .query_unpaged("CREATE INDEX IF NOT EXISTS ON matchmaking (chat_id)", &[])
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    async fn next_id(&self) -> Result<i64, RepositoryError> {
        use std::time::{SystemTime, UNIX_EPOCH};
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
            .as_millis() as i64;
        Ok(millis)
    }

    async fn find_row(
        &self,
        app_id: i64,
        id: i64,
    ) -> Result<Option<MatchmakingRow>, RepositoryError> {
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT id, app_id, title, game, mode, rank, start_time, total_seats, filled_seats, \
                 chat_id, message_id, status, creator_id, template_id, metadata, created_at, updated_at \
                 FROM matchmaking WHERE app_id = ? AND id = ?",
                (app_id, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut iter = rows
            .rows::<MatchmakingRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        if let Some(row) = iter.next() {
            return Ok(Some(
                row.map_err(|e| RepositoryError::Query(e.to_string()))?,
            ));
        }
        Ok(None)
    }
}

#[async_trait]
impl MatchmakingRepository for ScyllaMatchmakingRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<MatchmakingEntity>, RepositoryError> {
        let app_id = get_app_id();
        let row = self.find_row(app_id, id).await?;
        row.map(row_to_entity).transpose()
    }

    async fn find_by_chat_message(
        &self,
        chat_id: i64,
        message_id: i64,
    ) -> Result<Option<MatchmakingEntity>, RepositoryError> {
        self.init_schema().await?;
        let app_id = get_app_id();
        let result = self
            .session
            .query_unpaged(
                "SELECT id, app_id, title, game, mode, rank, start_time, total_seats, filled_seats, \
                 chat_id, message_id, status, creator_id, template_id, metadata, created_at, updated_at \
                 FROM matchmaking WHERE app_id = ? AND chat_id = ? ALLOW FILTERING",
                (app_id, chat_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut iter = rows
            .rows::<MatchmakingRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        while let Some(row) = iter.next() {
            let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            if row.message_id == message_id {
                return Ok(Some(row_to_entity(row)?));
            }
        }
        Ok(None)
    }

    async fn create(
        &self,
        entity: NewMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError> {
        self.init_schema().await?;
        let app_id = get_app_id();
        let id = self.next_id().await?;
        let now = Utc::now();
        let metadata_str = entity.metadata.as_ref().map(|v| v.to_string());
        self.session
            .query_unpaged(
                "INSERT INTO matchmaking (app_id, id, title, game, mode, rank, start_time, total_seats, \
                 filled_seats, chat_id, message_id, status, creator_id, template_id, metadata, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                InsertMatchmakingRow {
                    app_id,
                    id,
                    title: entity.title.clone(),
                    game: entity.game.clone(),
                    mode: entity.mode.clone(),
                    rank: entity.rank.clone(),
                    start_time: entity.start_time,
                    total_seats: entity.total_seats,
                    filled_seats: 1i32,
                    chat_id: entity.chat_id,
                    message_id: entity.message_id,
                    status: "waiting".to_string(),
                    creator_id: entity.creator_id,
                    template_id: entity.template_id,
                    metadata: metadata_str,
                    created_at: now,
                    updated_at: now,
                }
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let row = self.find_row(app_id, id).await?.ok_or_else(|| {
            RepositoryError::Internal("matchmaking not found after insert".to_string())
        })?;
        row_to_entity(row)
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError> {
        self.init_schema().await?;
        let app_id = get_app_id();
        let now = Utc::now();

        let mut set_clauses: Vec<String> = vec!["updated_at = ?".to_string()];
        let mut params_str = vec![now.to_string()];

        if let Some(ref title) = update.title {
            set_clauses.push("title = ?".to_string());
            params_str.push(title.clone());
        }
        if let Some(filled) = update.filled_seats {
            set_clauses.push("filled_seats = ?".to_string());
            params_str.push(filled.to_string());
        }
        if let Some(ref status) = update.status {
            set_clauses.push("status = ?".to_string());
            params_str.push(status.to_string());
        }
        if let Some(ref metadata) = update.metadata {
            set_clauses.push("metadata = ?".to_string());
            params_str.push(metadata.to_string());
        }

        // Build CQL with positional ? - use scalar binding via query_unpaged with text values
        // For simplicity use a single large UPDATE with nulled conditionals
        let current = self
            .find_row(app_id, id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound(format!("matchmaking {} not found", id)))?;

        let new_title = update.title.unwrap_or(current.title.clone());
        let new_filled = update.filled_seats.unwrap_or(current.filled_seats);
        let new_status = update
            .status
            .map(|s| s.to_string())
            .unwrap_or(current.status.clone());
        let new_start_time = update.start_time.or(current.start_time);
        let new_metadata_str = update.metadata.map(|v| v.to_string()).or(current.metadata);

        self.session
            .query_unpaged(
                "UPDATE matchmaking SET title = ?, filled_seats = ?, status = ?, start_time = ?, \
                 metadata = ?, updated_at = ? WHERE app_id = ? AND id = ?",
                (
                    new_title,
                    new_filled,
                    new_status,
                    new_start_time,
                    new_metadata_str,
                    now,
                    app_id,
                    id,
                ),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let row = self
            .find_row(app_id, id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound(format!("matchmaking {} not found", id)))?;
        row_to_entity(row)
    }

    async fn search(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingEntity>, RepositoryError> {
        self.init_schema().await?;
        let app_id = get_app_id();
        let result = self
            .session
            .query_unpaged(
                "SELECT id, app_id, title, game, mode, rank, start_time, total_seats, filled_seats, \
                 chat_id, message_id, status, creator_id, template_id, metadata, created_at, updated_at \
                 FROM matchmaking WHERE app_id = ?",
                (app_id,),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows_result = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut all: Vec<MatchmakingEntity> = rows_result
            .rows::<MatchmakingRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .filter_map(|r| r.ok())
            .filter_map(|r| row_to_entity(r).ok())
            .collect();

        // Apply filters
        if let Some(ref game) = filter.game {
            let g = game.to_lowercase();
            all.retain(|e| e.game.to_lowercase().contains(&g));
        }
        if let Some(ref mode) = filter.mode {
            let m = mode.to_lowercase();
            all.retain(|e| {
                e.mode
                    .as_deref()
                    .map(|x| x.to_lowercase().contains(&m))
                    .unwrap_or(false)
            });
        }
        if let Some(status) = filter.status {
            let s = status.to_string();
            all.retain(|e| e.status.to_string() == s);
        }
        if let Some(creator_id) = filter.creator_id {
            all.retain(|e| e.creator_id == creator_id);
        }
        if let Some(after) = filter.start_time_after {
            all.retain(|e| e.start_time.map(|t| t >= after).unwrap_or(false));
        }
        if let Some(before) = filter.start_time_before {
            all.retain(|e| e.start_time.map(|t| t <= before).unwrap_or(false));
        }
        if let Some(has_open) = filter.has_open_seats {
            if has_open {
                all.retain(|e| e.filled_seats < e.total_seats);
            } else {
                all.retain(|e| e.filled_seats >= e.total_seats);
            }
        }

        all.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)));
        let total = all.len() as i64;
        let page = pagination.page.max(1);
        let page_size = pagination.page_size.max(1);
        let offset = ((page - 1) * page_size) as usize;
        let items: Vec<MatchmakingEntity> = all
            .into_iter()
            .skip(offset)
            .take(page_size as usize)
            .collect();

        Ok(PagedResult {
            items,
            total,
            page,
            page_size,
        })
    }

    async fn increment_seats(&self, id: i64) -> Result<i32, RepositoryError> {
        self.init_schema().await?;
        let app_id = get_app_id();
        let row = self
            .find_row(app_id, id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound(format!("matchmaking {} not found", id)))?;
        let current = row.filled_seats;
        let total = row.total_seats;
        if current >= total {
            return Err(RepositoryError::Validation(
                "matchmaking session is full".to_string(),
            ));
        }
        let new_filled = current + 1;
        let now = Utc::now();
        self.session
            .query_unpaged(
                "UPDATE matchmaking SET filled_seats = ?, updated_at = ? WHERE app_id = ? AND id = ?",
                (new_filled, now, app_id, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(new_filled)
    }

    async fn decrement_seats(&self, id: i64) -> Result<i32, RepositoryError> {
        self.init_schema().await?;
        let app_id = get_app_id();
        let row = self
            .find_row(app_id, id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound(format!("matchmaking {} not found", id)))?;
        let new_filled = (row.filled_seats - 1).max(0);
        let now = Utc::now();
        self.session
            .query_unpaged(
                "UPDATE matchmaking SET filled_seats = ?, updated_at = ? WHERE app_id = ? AND id = ?",
                (new_filled, now, app_id, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(new_filled)
    }
}

// ============================================================================
// ScyllaMatchmakingTemplateRepository
// ============================================================================

#[derive(Clone)]
pub struct ScyllaMatchmakingTemplateRepository {
    session: Arc<Session>,
}

impl ScyllaMatchmakingTemplateRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS matchmaking_templates (\
                    app_id bigint,\
                    id bigint,\
                    title text,\
                    game text,\
                    mode text,\
                    rank text,\
                    total_seats int,\
                    enabled boolean,\
                    source_matchmaking_id bigint,\
                    metadata text,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    PRIMARY KEY ((app_id), id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    async fn next_id(&self) -> Result<i64, RepositoryError> {
        use std::time::{SystemTime, UNIX_EPOCH};
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
            .as_millis() as i64;
        Ok(millis)
    }

    async fn find_row(
        &self,
        app_id: i64,
        id: i64,
    ) -> Result<Option<MatchmakingTemplateRow>, RepositoryError> {
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT id, app_id, title, game, mode, rank, total_seats, enabled, \
                 source_matchmaking_id, metadata, created_at, updated_at \
                 FROM matchmaking_templates WHERE app_id = ? AND id = ?",
                (app_id, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut iter = rows
            .rows::<MatchmakingTemplateRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        if let Some(row) = iter.next() {
            return Ok(Some(
                row.map_err(|e| RepositoryError::Query(e.to_string()))?,
            ));
        }
        Ok(None)
    }
}

#[async_trait]
impl MatchmakingTemplateRepository for ScyllaMatchmakingTemplateRepository {
    async fn find_by_id(
        &self,
        id: i64,
    ) -> Result<Option<MatchmakingTemplateEntity>, RepositoryError> {
        let app_id = get_app_id();
        let row = self.find_row(app_id, id).await?;
        row.map(template_row_to_entity).transpose()
    }

    async fn create(
        &self,
        entity: NewMatchmakingTemplateEntity,
    ) -> Result<MatchmakingTemplateEntity, RepositoryError> {
        self.init_schema().await?;
        let title = entity.title.trim().to_string();
        if title.is_empty() {
            return Err(RepositoryError::Validation(
                "template title cannot be empty".to_string(),
            ));
        }
        let game = entity.game.trim().to_string();
        if game.is_empty() {
            return Err(RepositoryError::Validation(
                "template game cannot be empty".to_string(),
            ));
        }
        if entity.total_seats < 1 {
            return Err(RepositoryError::Validation(
                "total_seats must be >= 1".to_string(),
            ));
        }

        let app_id = get_app_id();
        let id = self.next_id().await?;
        let now = Utc::now();
        let metadata_str = entity.metadata.as_ref().map(|v| v.to_string());
        self.session
            .query_unpaged(
                "INSERT INTO matchmaking_templates (app_id, id, title, game, mode, rank, total_seats, \
                 enabled, source_matchmaking_id, metadata, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (
                    app_id, id, title, game, entity.mode, entity.rank,
                    entity.total_seats, entity.enabled, entity.source_matchmaking_id,
                    metadata_str, now, now,
                ),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let row = self.find_row(app_id, id).await?.ok_or_else(|| {
            RepositoryError::Internal("template not found after insert".to_string())
        })?;
        template_row_to_entity(row)
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateMatchmakingTemplateEntity,
    ) -> Result<MatchmakingTemplateEntity, RepositoryError> {
        self.init_schema().await?;
        let app_id = get_app_id();
        let current = self
            .find_row(app_id, id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound(format!("template {} not found", id)))?;

        let new_title = if let Some(t) = update.title {
            let normalized = t.trim().to_string();
            if normalized.is_empty() {
                return Err(RepositoryError::Validation(
                    "template title cannot be empty".to_string(),
                ));
            }
            normalized
        } else {
            current.title.clone()
        };
        let new_game = if let Some(g) = update.game {
            let normalized = g.trim().to_string();
            if normalized.is_empty() {
                return Err(RepositoryError::Validation(
                    "template game cannot be empty".to_string(),
                ));
            }
            normalized
        } else {
            current.game.clone()
        };
        let new_mode = update.mode.unwrap_or(current.mode.unwrap_or_default());
        let new_rank = update.rank.unwrap_or(current.rank.unwrap_or_default());
        let new_total_seats = update.total_seats.unwrap_or(current.total_seats);
        if new_total_seats < 1 {
            return Err(RepositoryError::Validation(
                "total_seats must be >= 1".to_string(),
            ));
        }
        let new_enabled = update.enabled.unwrap_or(current.enabled);
        let new_source_id = update
            .source_matchmaking_id
            .unwrap_or(current.source_matchmaking_id);
        let new_metadata_str = update
            .metadata
            .map(|v| v.map(|j| j.to_string()))
            .unwrap_or(current.metadata);
        let now = Utc::now();

        self.session
            .query_unpaged(
                "UPDATE matchmaking_templates SET title = ?, game = ?, mode = ?, rank = ?, \
                 total_seats = ?, enabled = ?, source_matchmaking_id = ?, metadata = ?, \
                 updated_at = ? WHERE app_id = ? AND id = ?",
                (
                    new_title,
                    new_game,
                    new_mode,
                    new_rank,
                    new_total_seats,
                    new_enabled,
                    new_source_id,
                    new_metadata_str,
                    now,
                    app_id,
                    id,
                ),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let row = self
            .find_row(app_id, id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound(format!("template {} not found", id)))?;
        template_row_to_entity(row)
    }

    async fn delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.init_schema().await?;
        let app_id = get_app_id();
        let exists = self.find_row(app_id, id).await?.is_some();
        if !exists {
            return Err(RepositoryError::NotFound(format!(
                "template {} not found",
                id
            )));
        }
        self.session
            .query_unpaged(
                "DELETE FROM matchmaking_templates WHERE app_id = ? AND id = ?",
                (app_id, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    async fn list(
        &self,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingTemplateEntity>, RepositoryError> {
        self.init_schema().await?;
        let app_id = get_app_id();
        let result = self
            .session
            .query_unpaged(
                "SELECT id, app_id, title, game, mode, rank, total_seats, enabled, \
                 source_matchmaking_id, metadata, created_at, updated_at \
                 FROM matchmaking_templates WHERE app_id = ?",
                (app_id,),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows_result = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut all: Vec<MatchmakingTemplateEntity> = rows_result
            .rows::<MatchmakingTemplateRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .filter_map(|r| r.ok())
            .filter_map(|r| template_row_to_entity(r).ok())
            .collect();

        all.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)));
        let total = all.len() as i64;
        let page = pagination.page.max(1);
        let page_size = pagination.page_size.max(1);
        let offset = ((page - 1) * page_size) as usize;
        let items: Vec<MatchmakingTemplateEntity> = all
            .into_iter()
            .skip(offset)
            .take(page_size as usize)
            .collect();

        Ok(PagedResult {
            items,
            total,
            page,
            page_size,
        })
    }
}
