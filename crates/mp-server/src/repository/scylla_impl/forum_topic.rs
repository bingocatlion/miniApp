//! ScyllaDB ForumTopic repository (native implementation)

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use std::sync::Arc;

use crate::repository::chat_channel_entities::{
    ForumTopicEntity, NewForumTopicEntity, UpdateForumTopicEntity,
};
use crate::repository::chat_channel_traits::{
    forum_topic_repository_slow_query_threshold, log_forum_topic_repository_slow_operation,
    ForumTopicRepository,
};
use crate::repository::{PagedResult, Pagination, RepositoryError};

type ForumTopicRow = (
    i64,
    i64,
    String,
    Option<i32>,
    Option<i64>,
    i64,
    bool,
    bool,
    i64,
    Option<i64>,
    DateTime<Utc>,
    DateTime<Utc>,
);

type ChannelStatusRow = (i64, Option<DateTime<Utc>>);

#[derive(Clone)]
pub struct ScyllaForumTopicRepository {
    session: Arc<Session>,
}

impl ScyllaForumTopicRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_forum_topic_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            forum_topic_repository_slow_query_threshold(),
        );
        result
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS forum_topics (\
                    app_id bigint,\
                    id bigint,\
                    channel_id bigint,\
                    title text,\
                    icon_color int,\
                    icon_emoji_id bigint,\
                    creator_id bigint,\
                    pinned boolean,\
                    closed boolean,\
                    message_count bigint,\
                    last_message_id bigint,\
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

    fn row_to_entity(row: ForumTopicRow) -> ForumTopicEntity {
        ForumTopicEntity {
            id: row.0,
            channel_id: row.1,
            title: row.2,
            icon_color: row.3,
            icon_emoji_id: row.4,
            creator_id: row.5,
            pinned: row.6,
            closed: row.7,
            message_count: row.8,
            last_message_id: row.9,
            created_at: row.10,
            updated_at: row.11,
        }
    }

    async fn channel_exists(&self, app_id: i64, channel_id: i64) -> Result<bool, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT id, deleted_at FROM channels WHERE app_id = ? AND id = ?",
                (app_id, channel_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let row = rows
            .maybe_first_row::<ChannelStatusRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(row
            .map(|(_, deleted_at)| deleted_at.is_none())
            .unwrap_or(false))
    }

    async fn save_topic(
        &self,
        app_id: i64,
        topic: &ForumTopicEntity,
    ) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "INSERT INTO forum_topics (app_id, id, channel_id, title, icon_color, icon_emoji_id, creator_id, pinned, closed, message_count, last_message_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (
                    app_id,
                    topic.id,
                    topic.channel_id,
                    &topic.title,
                    topic.icon_color,
                    topic.icon_emoji_id,
                    topic.creator_id,
                    topic.pinned,
                    topic.closed,
                    topic.message_count,
                    topic.last_message_id,
                    topic.created_at,
                    topic.updated_at,
                ),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(())
    }

    async fn load_all_by_app(&self, app_id: i64) -> Result<Vec<ForumTopicEntity>, RepositoryError> {
        self.init_schema().await?;

        let result = self
            .session
            .query_unpaged(
                "SELECT id, channel_id, title, icon_color, icon_emoji_id, creator_id, pinned, closed, message_count, last_message_id, created_at, updated_at FROM forum_topics WHERE app_id = ?",
                (app_id,),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut items = Vec::new();
        for row in rows
            .rows::<ForumTopicRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            items.push(Self::row_to_entity(
                row.map_err(|e| RepositoryError::Query(e.to_string()))?,
            ));
        }

        Ok(items)
    }
}

#[async_trait]
impl ForumTopicRepository for ScyllaForumTopicRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<ForumTopicEntity>, RepositoryError> {
        self.observe_slow_query("forum_topic_repository.scylladb.find_by_id", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();

            let result = self
                .session
                .query_unpaged(
                    "SELECT id, channel_id, title, icon_color, icon_emoji_id, creator_id, pinned, closed, message_count, last_message_id, created_at, updated_at FROM forum_topics WHERE app_id = ? AND id = ?",
                    (app_id, id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(rows
                .maybe_first_row::<ForumTopicRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
                .map(Self::row_to_entity))
        })
        .await
    }

    async fn create(
        &self,
        topic: NewForumTopicEntity,
    ) -> Result<ForumTopicEntity, RepositoryError> {
        self.observe_slow_query("forum_topic_repository.scylladb.create", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();

            if !self.channel_exists(app_id, topic.channel_id).await? {
                return Err(RepositoryError::NotFound(format!(
                    "channel {} not found",
                    topic.channel_id
                )));
            }

            let now = Utc::now();
            let entity = ForumTopicEntity {
                id: now.timestamp_micros(),
                channel_id: topic.channel_id,
                title: topic.title,
                icon_color: topic.icon_color,
                icon_emoji_id: topic.icon_emoji_id,
                creator_id: topic.creator_id,
                pinned: false,
                closed: false,
                message_count: 0,
                last_message_id: None,
                created_at: now,
                updated_at: now,
            };

            self.save_topic(app_id, &entity).await?;
            Ok(entity)
        })
        .await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateForumTopicEntity,
    ) -> Result<ForumTopicEntity, RepositoryError> {
        self.observe_slow_query("forum_topic_repository.scylladb.update", async move {
            let mut current = self.find_by_id(id).await?.ok_or_else(|| {
                RepositoryError::NotFound(format!("forum topic {} not found", id))
            })?;

            current.title = update.title.unwrap_or(current.title);
            current.icon_color = update.icon_color.or(current.icon_color);
            current.icon_emoji_id = update.icon_emoji_id.or(current.icon_emoji_id);
            current.pinned = update.pinned.unwrap_or(current.pinned);
            current.closed = update.closed.unwrap_or(current.closed);
            current.updated_at = Utc::now();

            let app_id = crate::config::get_default_app_id();
            self.save_topic(app_id, &current).await?;
            Ok(current)
        })
        .await
    }

    async fn delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("forum_topic_repository.scylladb.delete", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();

            let existed = self.find_by_id(id).await?.is_some();
            if !existed {
                return Err(RepositoryError::NotFound(format!(
                    "forum topic {} not found",
                    id
                )));
            }

            self.session
                .query_unpaged(
                    "DELETE FROM forum_topics WHERE app_id = ? AND id = ?",
                    (app_id, id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ForumTopicEntity>, RepositoryError> {
        self.observe_slow_query(
            "forum_topic_repository.scylladb.list_by_channel",
            async move {
                let app_id = crate::config::get_default_app_id();
                let mut items: Vec<ForumTopicEntity> = self
                    .load_all_by_app(app_id)
                    .await?
                    .into_iter()
                    .filter(|v| v.channel_id == channel_id)
                    .collect();
                items.sort_by(|a, b| a.id.cmp(&b.id));

                let total = items.len() as i64;
                let page = pagination.page.max(1);
                let page_size = pagination.page_size.max(1);
                let offset = ((page - 1) * page_size) as usize;
                let paged_items = if offset < items.len() {
                    items
                        .into_iter()
                        .skip(offset)
                        .take(page_size as usize)
                        .collect()
                } else {
                    Vec::new()
                };

                Ok(PagedResult {
                    items: paged_items,
                    total,
                    page,
                    page_size,
                })
            },
        )
        .await
    }

    async fn count(&self, channel_id: i64) -> Result<i64, RepositoryError> {
        self.observe_slow_query("forum_topic_repository.scylladb.count", async move {
            Ok(self
                .list_by_channel(
                    channel_id,
                    Pagination {
                        page: 1,
                        page_size: u32::MAX,
                    },
                )
                .await?
                .total)
        })
        .await
    }
}
