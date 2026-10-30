//! Diesel Feed Interaction Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::sql_types::{BigInt, Nullable, Text};
use diesel::{OptionalExtension, RunQueryDsl};

use crate::db::DbPool;
use crate::repository::{
    feed_interaction_repository_slow_query_threshold,
    log_feed_interaction_repository_slow_operation, FeedAuthorFollowStateEntity,
    FeedInteractionRepository, FeedMessageRefEntity, FeedPostInteractionEntity, FeedShareEntity,
    PagedResult, Pagination, RepositoryError,
};

#[derive(Debug, diesel::QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(Debug, diesel::QueryableByName)]
struct ShareIdRow {
    #[diesel(sql_type = BigInt)]
    share_id: i64,
}

#[derive(Debug, diesel::QueryableByName)]
struct MessageRefRow {
    #[diesel(sql_type = BigInt)]
    channel_id: i64,
    #[diesel(sql_type = BigInt)]
    message_id: i64,
    #[diesel(sql_type = Text)]
    feed_id: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    source_channel_id: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    source_message_id: Option<i64>,
}

impl MessageRefRow {
    fn into_entity(self) -> FeedMessageRefEntity {
        let now = Utc::now();
        FeedMessageRefEntity {
            channel_id: self.channel_id,
            message_id: self.message_id,
            feed_id: self.feed_id,
            source_channel_id: self.source_channel_id,
            source_message_id: self.source_message_id,
            created_at: now,
            updated_at: now,
        }
    }
}

pub struct DieselFeedInteractionRepository {
    pool: DbPool,
}

impl DieselFeedInteractionRepository {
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
        log_feed_interaction_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            feed_interaction_repository_slow_query_threshold(),
        );
        result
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

    fn create_message_refs_sql() -> &'static str {
        #[cfg(feature = "diesel-backend")]
        {
            return "CREATE TABLE IF NOT EXISTS public.feed_message_refs (\
                channel_id BIGINT NOT NULL,\
                message_id BIGINT NOT NULL,\
                feed_id TEXT NOT NULL,\
                source_channel_id BIGINT NULL,\
                source_message_id BIGINT NULL,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                PRIMARY KEY (channel_id, message_id)\
            )";
        }
        #[allow(unreachable_code)]
        ""
    }

    fn create_favorites_sql() -> &'static str {
        #[cfg(feature = "diesel-backend")]
        {
            return "CREATE TABLE IF NOT EXISTS public.feed_item_favorites (\
                feed_id TEXT NOT NULL,\
                user_id BIGINT NOT NULL,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                PRIMARY KEY (feed_id, user_id)\
            )";
        }
        #[allow(unreachable_code)]
        ""
    }

    fn create_shares_sql() -> &'static str {
        #[cfg(feature = "diesel-backend")]
        {
            return "CREATE TABLE IF NOT EXISTS public.feed_item_shares (\
                share_id BIGSERIAL PRIMARY KEY,\
                feed_id TEXT NOT NULL,\
                user_id BIGINT NOT NULL,\
                target TEXT,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()\
            )";
        }
        #[allow(unreachable_code)]
        ""
    }

    fn create_follows_sql() -> &'static str {
        #[cfg(feature = "diesel-backend")]
        {
            return "CREATE TABLE IF NOT EXISTS public.feed_author_follows (\
                author_id BIGINT NOT NULL,\
                user_id BIGINT NOT NULL,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                PRIMARY KEY (author_id, user_id)\
            )";
        }
        #[allow(unreachable_code)]
        ""
    }

    #[cfg(feature = "diesel-backend")]
    fn upsert_message_ref_sql() -> &'static str {
        "INSERT INTO feed_message_refs (channel_id, message_id, feed_id, source_channel_id, source_message_id) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (channel_id, message_id) DO UPDATE SET \
           feed_id = EXCLUDED.feed_id, \
           source_channel_id = EXCLUDED.source_channel_id, \
           source_message_id = EXCLUDED.source_message_id, \
           updated_at = NOW()"
    }

    #[cfg(feature = "diesel-backend")]
    fn select_message_ref_sql() -> &'static str {
        "SELECT channel_id, message_id, feed_id, source_channel_id, source_message_id \
         FROM feed_message_refs WHERE channel_id = $1 AND message_id = $2"
    }

    #[cfg(feature = "diesel-backend")]
    fn select_post_favorite_count_sql() -> &'static str {
        "SELECT COUNT(*)::BIGINT AS count FROM feed_item_favorites WHERE feed_id = $1"
    }

    #[cfg(feature = "diesel-backend")]
    fn select_post_share_count_sql() -> &'static str {
        "SELECT COUNT(*)::BIGINT AS count FROM feed_item_shares WHERE feed_id = $1"
    }

    #[cfg(feature = "diesel-backend")]
    fn select_user_favorited_sql() -> &'static str {
        "SELECT COUNT(*)::BIGINT AS count FROM feed_item_favorites WHERE feed_id = $1 AND user_id = $2"
    }

    #[cfg(feature = "diesel-backend")]
    fn insert_favorite_sql() -> &'static str {
        "INSERT INTO feed_item_favorites (feed_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"
    }

    #[cfg(feature = "diesel-backend")]
    fn delete_favorite_sql() -> &'static str {
        "DELETE FROM feed_item_favorites WHERE feed_id = $1 AND user_id = $2"
    }

    #[cfg(feature = "diesel-backend")]
    fn insert_share_with_id_sql() -> &'static str {
        "INSERT INTO feed_item_shares (feed_id, user_id, target) VALUES ($1, $2, $3) RETURNING share_id"
    }

    #[cfg(feature = "diesel-backend")]
    fn insert_follow_sql() -> &'static str {
        "INSERT INTO feed_author_follows (author_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"
    }

    #[cfg(feature = "diesel-backend")]
    fn delete_follow_sql() -> &'static str {
        "DELETE FROM feed_author_follows WHERE author_id = $1 AND user_id = $2"
    }

    #[cfg(feature = "diesel-backend")]
    fn select_follower_count_sql() -> &'static str {
        "SELECT COUNT(*)::BIGINT AS count FROM feed_author_follows WHERE author_id = $1"
    }

    #[cfg(feature = "diesel-backend")]
    fn select_user_followed_sql() -> &'static str {
        "SELECT COUNT(*)::BIGINT AS count FROM feed_author_follows WHERE author_id = $1 AND user_id = $2"
    }

    fn ensure_schema(conn: &mut crate::db::DbConnection) -> Result<(), RepositoryError> {
        diesel::sql_query(Self::create_message_refs_sql()).execute(conn)?;
        diesel::sql_query(Self::create_favorites_sql()).execute(conn)?;
        diesel::sql_query(Self::create_shares_sql()).execute(conn)?;
        diesel::sql_query(Self::create_follows_sql()).execute(conn)?;
        Ok(())
    }

    fn message_ref_with_conn(
        conn: &mut crate::db::DbConnection,
        channel_id: i64,
        message_id: i64,
    ) -> Result<Option<FeedMessageRefEntity>, RepositoryError> {
        let row = diesel::sql_query(Self::select_message_ref_sql())
            .bind::<BigInt, _>(channel_id)
            .bind::<BigInt, _>(message_id)
            .get_result::<MessageRefRow>(conn)
            .optional()?;
        Ok(row.map(MessageRefRow::into_entity))
    }

    fn post_interaction_with_conn(
        conn: &mut crate::db::DbConnection,
        feed_id: &str,
        user_id: Option<i64>,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        let favorite_count = diesel::sql_query(Self::select_post_favorite_count_sql())
            .bind::<Text, _>(feed_id)
            .get_result::<CountRow>(conn)?
            .count;
        let share_count = diesel::sql_query(Self::select_post_share_count_sql())
            .bind::<Text, _>(feed_id)
            .get_result::<CountRow>(conn)?
            .count;
        let favorited = match user_id {
            Some(uid) => {
                diesel::sql_query(Self::select_user_favorited_sql())
                    .bind::<Text, _>(feed_id)
                    .bind::<BigInt, _>(uid)
                    .get_result::<CountRow>(conn)?
                    .count
                    > 0
            }
            None => false,
        };
        Ok(FeedPostInteractionEntity {
            feed_id: feed_id.to_string(),
            favorited,
            favorite_count,
            share_count,
        })
    }

    fn author_follow_state_with_conn(
        conn: &mut crate::db::DbConnection,
        author_id: i64,
        user_id: Option<i64>,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
        let follower_count = diesel::sql_query(Self::select_follower_count_sql())
            .bind::<BigInt, _>(author_id)
            .get_result::<CountRow>(conn)?
            .count;
        let followed = match user_id {
            Some(uid) => {
                diesel::sql_query(Self::select_user_followed_sql())
                    .bind::<BigInt, _>(author_id)
                    .bind::<BigInt, _>(uid)
                    .get_result::<CountRow>(conn)?
                    .count
                    > 0
            }
            None => false,
        };
        Ok(FeedAuthorFollowStateEntity {
            author_id,
            followed,
            follower_count,
        })
    }
}

#[async_trait]
impl FeedInteractionRepository for DieselFeedInteractionRepository {
    async fn bind_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
        feed_id: String,
        source_channel_id: Option<i64>,
        source_message_id: Option<i64>,
    ) -> Result<FeedMessageRefEntity, RepositoryError> {
        if channel_id <= 0 || message_id <= 0 {
            return Err(RepositoryError::Validation(
                "channel_id/message_id must be positive".to_string(),
            ));
        }
        if source_channel_id.is_some() ^ source_message_id.is_some() {
            return Err(RepositoryError::Validation(
                "source_channel_id/source_message_id must both be set or both be empty".to_string(),
            ));
        }
        if source_channel_id.is_some_and(|value| value <= 0)
            || source_message_id.is_some_and(|value| value <= 0)
        {
            return Err(RepositoryError::Validation(
                "source_channel_id/source_message_id must be positive".to_string(),
            ));
        }

        let feed_id = Self::normalize_feed_id(&feed_id)?;
        let pool = self.pool.clone();
        self.observe_slow_query(
            "feed_interaction_repository.diesel.bind_message_feed",
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    Self::ensure_schema(&mut conn)?;
                    diesel::sql_query(Self::upsert_message_ref_sql())
                        .bind::<BigInt, _>(channel_id)
                        .bind::<BigInt, _>(message_id)
                        .bind::<Text, _>(feed_id.clone())
                        .bind::<Nullable<BigInt>, _>(source_channel_id)
                        .bind::<Nullable<BigInt>, _>(source_message_id)
                        .execute(&mut conn)?;
                    Self::message_ref_with_conn(&mut conn, channel_id, message_id)?.ok_or_else(
                        || RepositoryError::Internal("feed message ref missing".to_string()),
                    )
                })
                .await
                .map_err(|err| RepositoryError::Internal(err.to_string()))?
            },
        )
        .await
    }

    async fn get_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
    ) -> Result<Option<FeedMessageRefEntity>, RepositoryError> {
        if channel_id <= 0 || message_id <= 0 {
            return Err(RepositoryError::Validation(
                "channel_id/message_id must be positive".to_string(),
            ));
        }

        let pool = self.pool.clone();
        self.observe_slow_query(
            "feed_interaction_repository.diesel.get_message_feed",
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    Self::ensure_schema(&mut conn)?;
                    Self::message_ref_with_conn(&mut conn, channel_id, message_id)
                })
                .await
                .map_err(|err| RepositoryError::Internal(err.to_string()))?
            },
        )
        .await
    }

    async fn list_message_feeds(
        &self,
        feed_id: Option<String>,
        pagination: Pagination,
    ) -> Result<PagedResult<FeedMessageRefEntity>, RepositoryError> {
        let feed_id = feed_id.and_then(|value| {
            let normalized = value.trim().to_string();
            (!normalized.is_empty()).then_some(normalized)
        });
        let pool = self.pool.clone();
        self.observe_slow_query("feed_interaction_repository.diesel.list_message_feeds", async move {
            tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            Self::ensure_schema(&mut conn)?;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let offset = ((page - 1) * page_size) as i64;

            let (total, rows) = match feed_id {
                Some(feed_id) => {
                    let total_row = diesel::sql_query(
                        "SELECT COUNT(*) AS count FROM feed_message_refs WHERE feed_id = ?",
                    )
                    .bind::<Text, _>(feed_id.clone())
                    .get_result::<CountRow>(&mut conn)?;
                    let rows = diesel::sql_query(
                        "SELECT channel_id, message_id, feed_id, source_channel_id, source_message_id \
                         FROM feed_message_refs WHERE feed_id = ? ORDER BY updated_at DESC LIMIT ? OFFSET ?",
                    )
                    .bind::<Text, _>(feed_id)
                    .bind::<BigInt, _>(page_size as i64)
                    .bind::<BigInt, _>(offset)
                    .load::<MessageRefRow>(&mut conn)?;
                    (total_row.count, rows)
                }
                None => {
                    let total_row =
                        diesel::sql_query("SELECT COUNT(*) AS count FROM feed_message_refs")
                            .get_result::<CountRow>(&mut conn)?;
                    let rows = diesel::sql_query(
                        "SELECT channel_id, message_id, feed_id, source_channel_id, source_message_id \
                         FROM feed_message_refs ORDER BY updated_at DESC LIMIT ? OFFSET ?",
                    )
                    .bind::<BigInt, _>(page_size as i64)
                    .bind::<BigInt, _>(offset)
                    .load::<MessageRefRow>(&mut conn)?;
                    (total_row.count, rows)
                }
            };

            Ok(PagedResult {
                items: rows.into_iter().map(MessageRefRow::into_entity).collect(),
                total,
                page,
                page_size,
            })
        })
        .await
        .map_err(|err| RepositoryError::Internal(err.to_string()))?
        })
        .await
    }

    async fn get_post_interaction(
        &self,
        feed_id: &str,
        user_id: Option<i64>,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        if user_id.is_some_and(|value| value <= 0) {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        let feed_id = Self::normalize_feed_id(feed_id)?;
        let pool = self.pool.clone();
        self.observe_slow_query(
            "feed_interaction_repository.diesel.get_post_interaction",
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    Self::ensure_schema(&mut conn)?;
                    Self::post_interaction_with_conn(&mut conn, &feed_id, user_id)
                })
                .await
                .map_err(|err| RepositoryError::Internal(err.to_string()))?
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
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        let feed_id = Self::normalize_feed_id(feed_id)?;
        let pool = self.pool.clone();
        self.observe_slow_query(
            "feed_interaction_repository.diesel.set_post_favorite",
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    Self::ensure_schema(&mut conn)?;
                    if favorited {
                        diesel::sql_query(Self::insert_favorite_sql())
                            .bind::<Text, _>(&feed_id)
                            .bind::<BigInt, _>(user_id)
                            .execute(&mut conn)?;
                    } else {
                        diesel::sql_query(Self::delete_favorite_sql())
                            .bind::<Text, _>(&feed_id)
                            .bind::<BigInt, _>(user_id)
                            .execute(&mut conn)?;
                    }
                    Self::post_interaction_with_conn(&mut conn, &feed_id, Some(user_id))
                })
                .await
                .map_err(|err| RepositoryError::Internal(err.to_string()))?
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
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }

        let feed_id = Self::normalize_feed_id(feed_id)?;
        let pool = self.pool.clone();
        self.observe_slow_query(
            "feed_interaction_repository.diesel.create_post_share",
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    Self::ensure_schema(&mut conn)?;

                    #[cfg(feature = "diesel-backend")]
                    let share_id = diesel::sql_query(Self::insert_share_with_id_sql())
                        .bind::<Text, _>(&feed_id)
                        .bind::<BigInt, _>(user_id)
                        .bind::<Nullable<Text>, _>(target.clone())
                        .get_result::<ShareIdRow>(&mut conn)?
                        .share_id;

                    let post =
                        Self::post_interaction_with_conn(&mut conn, &feed_id, Some(user_id))?;
                    Ok(FeedShareEntity {
                        share_id,
                        feed_id,
                        user_id,
                        target,
                        favorited: post.favorited,
                        favorite_count: post.favorite_count,
                        share_count: post.share_count,
                        created_at: Utc::now(),
                    })
                })
                .await
                .map_err(|err| RepositoryError::Internal(err.to_string()))?
            },
        )
        .await
    }

    async fn get_author_follow_state(
        &self,
        author_id: i64,
        user_id: Option<i64>,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
        let pool = self.pool.clone();
        self.observe_slow_query(
            "feed_interaction_repository.diesel.get_author_follow_state",
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    Self::ensure_schema(&mut conn)?;
                    Self::author_follow_state_with_conn(&mut conn, author_id, user_id)
                })
                .await
                .map_err(|err| RepositoryError::Internal(err.to_string()))?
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
        let pool = self.pool.clone();
        self.observe_slow_query(
            "feed_interaction_repository.diesel.set_author_follow",
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    Self::ensure_schema(&mut conn)?;
                    if followed {
                        diesel::sql_query(Self::insert_follow_sql())
                            .bind::<BigInt, _>(author_id)
                            .bind::<BigInt, _>(user_id)
                            .execute(&mut conn)?;
                    } else {
                        diesel::sql_query(Self::delete_follow_sql())
                            .bind::<BigInt, _>(author_id)
                            .bind::<BigInt, _>(user_id)
                            .execute(&mut conn)?;
                    }
                    Self::author_follow_state_with_conn(&mut conn, author_id, Some(user_id))
                })
                .await
                .map_err(|err| RepositoryError::Internal(err.to_string()))?
            },
        )
        .await
    }
}
