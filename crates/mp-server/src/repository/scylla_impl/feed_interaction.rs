//! ScyllaDB FeedInteraction repository (native)

use async_trait::async_trait;
use chrono::Utc;
use scylla::client::session::Session;
use std::sync::Arc;

use crate::repository::{
    feed_interaction_repository_slow_query_threshold,
    log_feed_interaction_repository_slow_operation, FeedAuthorFollowStateEntity,
    FeedInteractionRepository, FeedMessageRefEntity, FeedPostInteractionEntity, FeedShareEntity,
    PagedResult, Pagination, RepositoryError,
};

#[derive(Clone)]
pub struct ScyllaFeedInteractionRepository {
    session: Arc<Session>,
}

impl ScyllaFeedInteractionRepository {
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
        log_feed_interaction_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            feed_interaction_repository_slow_query_threshold(),
        );
        result
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        // feed_message_refs: (channel_id, message_id) -> feed_id
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS feed_message_refs (\
                    channel_id bigint,\
                    message_id bigint,\
                    feed_id text,\
                    source_channel_id bigint,\
                    source_message_id bigint,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    PRIMARY KEY ((channel_id), message_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        // feed_item_favorites: (feed_id, user_id)
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS feed_item_favorites (\
                    feed_id text,\
                    user_id bigint,\
                    created_at timestamp,\
                    PRIMARY KEY ((feed_id), user_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        // feed_item_shares: feed_id partition, share_id clustering
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS feed_item_shares (\
                    feed_id text,\
                    share_id bigint,\
                    user_id bigint,\
                    target text,\
                    created_at timestamp,\
                    PRIMARY KEY ((feed_id), share_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        // feed_author_follows: (author_id, user_id)
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS feed_author_follows (\
                    author_id bigint,\
                    user_id bigint,\
                    created_at timestamp,\
                    PRIMARY KEY ((author_id), user_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(())
    }

    fn normalize_feed_id(feed_id: &str) -> Result<String, RepositoryError> {
        let normalized = feed_id.trim();
        if normalized.is_empty() {
            return Err(RepositoryError::Validation(
                "feed_id must not be empty".to_string(),
            ));
        }
        Ok(normalized.to_string())
    }

    fn next_id() -> i64 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }

    async fn favorite_count(&self, feed_id: &str) -> Result<i64, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT count(*) FROM feed_item_favorites WHERE feed_id = ?",
                (feed_id,),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let count: i64 = rows
            .rows::<(i64,)>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .next()
            .and_then(|r| r.ok())
            .map(|(c,)| c)
            .unwrap_or(0);
        Ok(count)
    }

    async fn share_count(&self, feed_id: &str) -> Result<i64, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT count(*) FROM feed_item_shares WHERE feed_id = ?",
                (feed_id,),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let count: i64 = rows
            .rows::<(i64,)>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .next()
            .and_then(|r| r.ok())
            .map(|(c,)| c)
            .unwrap_or(0);
        Ok(count)
    }

    async fn user_favorited(&self, feed_id: &str, user_id: i64) -> Result<bool, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT user_id FROM feed_item_favorites WHERE feed_id = ? AND user_id = ?",
                (feed_id, user_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let count = rows
            .rows::<(i64,)>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .count();
        Ok(count > 0)
    }

    async fn build_post_interaction(
        &self,
        feed_id: &str,
        user_id: Option<i64>,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        let favorite_count = self.favorite_count(feed_id).await?;
        let share_count = self.share_count(feed_id).await?;
        let favorited = match user_id {
            Some(uid) => self.user_favorited(feed_id, uid).await?,
            None => false,
        };
        Ok(FeedPostInteractionEntity {
            feed_id: feed_id.to_string(),
            favorited,
            favorite_count,
            share_count,
        })
    }

    async fn follower_count(&self, author_id: i64) -> Result<i64, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT count(*) FROM feed_author_follows WHERE author_id = ?",
                (author_id,),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let count: i64 = rows
            .rows::<(i64,)>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .next()
            .and_then(|r| r.ok())
            .map(|(c,)| c)
            .unwrap_or(0);
        Ok(count)
    }

    async fn user_followed(&self, author_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT user_id FROM feed_author_follows WHERE author_id = ? AND user_id = ?",
                (author_id, user_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let count = rows
            .rows::<(i64,)>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .count();
        Ok(count > 0)
    }
}

#[async_trait]
impl FeedInteractionRepository for ScyllaFeedInteractionRepository {
    async fn bind_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
        feed_id: String,
        source_channel_id: Option<i64>,
        source_message_id: Option<i64>,
    ) -> Result<FeedMessageRefEntity, RepositoryError> {
        self.observe_slow_query(
            "feed_interaction_repository.scylladb.bind_message_feed",
            async move {
                if channel_id <= 0 || message_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "channel_id/message_id must be positive".to_string(),
                    ));
                }
                if source_channel_id.is_some() ^ source_message_id.is_some() {
                    return Err(RepositoryError::Validation(
                        "source_channel_id/source_message_id must both be set or both be empty"
                            .to_string(),
                    ));
                }
                let feed_id = Self::normalize_feed_id(&feed_id)?;
                self.init_schema().await?;
                let now = Utc::now();
                self.session
                    .query_unpaged(
                        "INSERT INTO feed_message_refs (channel_id, message_id, feed_id, source_channel_id, \
                         source_message_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                        (
                            channel_id,
                            message_id,
                            &feed_id,
                            source_channel_id,
                            source_message_id,
                            now,
                            now,
                        ),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                Ok(FeedMessageRefEntity {
                    channel_id,
                    message_id,
                    feed_id,
                    source_channel_id,
                    source_message_id,
                    created_at: now,
                    updated_at: now,
                })
            },
        )
        .await
    }

    async fn get_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
    ) -> Result<Option<FeedMessageRefEntity>, RepositoryError> {
        self.observe_slow_query(
            "feed_interaction_repository.scylladb.get_message_feed",
            async move {
                if channel_id <= 0 || message_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "channel_id/message_id must be positive".to_string(),
                    ));
                }
                self.init_schema().await?;
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT channel_id, message_id, feed_id, source_channel_id, source_message_id, \
                         created_at, updated_at FROM feed_message_refs WHERE channel_id = ? AND message_id = ?",
                        (channel_id, message_id),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                type RefRow = (
                    i64,
                    i64,
                    String,
                    Option<i64>,
                    Option<i64>,
                    chrono::DateTime<Utc>,
                    chrono::DateTime<Utc>,
                );
                let rows_result = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let row = rows_result
                    .rows::<RefRow>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                    .next();

                match row {
                    Some(Ok((cid, mid, fid, src_cid, src_mid, created, updated))) => {
                        Ok(Some(FeedMessageRefEntity {
                            channel_id: cid,
                            message_id: mid,
                            feed_id: fid,
                            source_channel_id: src_cid,
                            source_message_id: src_mid,
                            created_at: created,
                            updated_at: updated,
                        }))
                    }
                    _ => Ok(None),
                }
            },
        )
        .await
    }

    async fn list_message_feeds(
        &self,
        feed_id: Option<String>,
        pagination: Pagination,
    ) -> Result<PagedResult<FeedMessageRefEntity>, RepositoryError> {
        self.observe_slow_query(
            "feed_interaction_repository.scylladb.list_message_feeds",
            async move {
                let feed_id = feed_id.and_then(|value| {
                    let normalized = value.trim().to_string();
                    (!normalized.is_empty()).then_some(normalized)
                });
                self.init_schema().await?;
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT channel_id, message_id, feed_id, source_channel_id, source_message_id, \
                         created_at, updated_at FROM feed_message_refs",
                        &[],
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                type RefRow = (
                    i64,
                    i64,
                    String,
                    Option<i64>,
                    Option<i64>,
                    chrono::DateTime<Utc>,
                    chrono::DateTime<Utc>,
                );
                let rows_result = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let mut items = Vec::new();
                for row in rows_result
                    .rows::<RefRow>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                {
                    let (
                        channel_id,
                        message_id,
                        item_feed_id,
                        source_channel_id,
                        source_message_id,
                        created_at,
                        updated_at,
                    ) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                    if feed_id
                        .as_deref()
                        .map(|expected| item_feed_id != expected)
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    items.push(FeedMessageRefEntity {
                        channel_id,
                        message_id,
                        feed_id: item_feed_id,
                        source_channel_id,
                        source_message_id,
                        created_at,
                        updated_at,
                    });
                }
                items.sort_by(|left, right| {
                    right
                        .updated_at
                        .cmp(&left.updated_at)
                        .then(right.created_at.cmp(&left.created_at))
                        .then(left.feed_id.cmp(&right.feed_id))
                });
                let page = pagination.page.max(1);
                let page_size = pagination.page_size.max(1);
                let offset = ((page - 1) * page_size) as usize;
                let total = items.len() as i64;
                let page_items = items
                    .into_iter()
                    .skip(offset)
                    .take(page_size as usize)
                    .collect();
                Ok(PagedResult {
                    items: page_items,
                    total,
                    page,
                    page_size,
                })
            },
        )
        .await
    }

    async fn get_post_interaction(
        &self,
        feed_id: &str,
        user_id: Option<i64>,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        self.observe_slow_query(
            "feed_interaction_repository.scylladb.get_post_interaction",
            async move {
                let feed_id = Self::normalize_feed_id(feed_id)?;
                self.init_schema().await?;
                self.build_post_interaction(&feed_id, user_id).await
            },
        )
        .await
    }

    async fn set_post_favorite(
        &self,
        user_id: i64,
        feed_id: &str,
        favorited: bool,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        self.observe_slow_query(
            "feed_interaction_repository.scylladb.set_post_favorite",
            async move {
                if user_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "user_id must be positive".to_string(),
                    ));
                }
                let feed_id = Self::normalize_feed_id(feed_id)?;
                self.init_schema().await?;
                let now = Utc::now();
                if favorited {
                    self.session
                        .query_unpaged(
                            "INSERT INTO feed_item_favorites (feed_id, user_id, created_at) VALUES (?, ?, ?) IF NOT EXISTS",
                            (&feed_id, user_id, now),
                        )
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;
                } else {
                    self.session
                        .query_unpaged(
                            "DELETE FROM feed_item_favorites WHERE feed_id = ? AND user_id = ?",
                            (&feed_id, user_id),
                        )
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;
                }
                self.build_post_interaction(&feed_id, Some(user_id)).await
            },
        )
        .await
    }

    async fn create_post_share(
        &self,
        user_id: i64,
        feed_id: &str,
        target: Option<String>,
    ) -> Result<FeedShareEntity, RepositoryError> {
        self.observe_slow_query(
            "feed_interaction_repository.scylladb.create_post_share",
            async move {
                if user_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "user_id must be positive".to_string(),
                    ));
                }
                let feed_id = Self::normalize_feed_id(feed_id)?;
                self.init_schema().await?;
                let share_id = Self::next_id();
                let now = Utc::now();
                self.session
                    .query_unpaged(
                        "INSERT INTO feed_item_shares (feed_id, share_id, user_id, target, created_at) \
                         VALUES (?, ?, ?, ?, ?)",
                        (&feed_id, share_id, user_id, &target, now),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                let post = self.build_post_interaction(&feed_id, Some(user_id)).await?;
                Ok(FeedShareEntity {
                    share_id,
                    feed_id,
                    user_id,
                    target,
                    favorited: post.favorited,
                    favorite_count: post.favorite_count,
                    share_count: post.share_count,
                    created_at: now,
                })
            },
        )
        .await
    }

    async fn get_author_follow_state(
        &self,
        author_id: i64,
        user_id: Option<i64>,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
        self.observe_slow_query(
            "feed_interaction_repository.scylladb.get_author_follow_state",
            async move {
                self.init_schema().await?;
                let follower_count = self.follower_count(author_id).await?;
                let followed = match user_id {
                    Some(uid) => self.user_followed(author_id, uid).await?,
                    None => false,
                };
                Ok(FeedAuthorFollowStateEntity {
                    author_id,
                    followed,
                    follower_count,
                })
            },
        )
        .await
    }

    async fn set_author_follow(
        &self,
        user_id: i64,
        author_id: i64,
        followed: bool,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
        self.observe_slow_query(
            "feed_interaction_repository.scylladb.set_author_follow",
            async move {
                self.init_schema().await?;
                let now = Utc::now();
                if followed {
                    self.session
                        .query_unpaged(
                            "INSERT INTO feed_author_follows (author_id, user_id, created_at) VALUES (?, ?, ?) IF NOT EXISTS",
                            (author_id, user_id, now),
                        )
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;
                } else {
                    self.session
                        .query_unpaged(
                            "DELETE FROM feed_author_follows WHERE author_id = ? AND user_id = ?",
                            (author_id, user_id),
                        )
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;
                }
                let follower_count = self.follower_count(author_id).await?;
                let is_followed = self.user_followed(author_id, user_id).await?;
                Ok(FeedAuthorFollowStateEntity {
                    author_id,
                    followed: is_followed,
                    follower_count,
                })
            },
        )
        .await
    }
}
