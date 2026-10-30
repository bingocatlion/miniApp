//! ScyllaDB JoinRequest repository (native implementation)

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use std::sync::Arc;

use crate::repository::{
    JoinRequestEntity, JoinRequestRepository, PagedResult, Pagination, RepositoryError,
};

type JoinRequestRow = (i64, i64, DateTime<Utc>);

#[derive(Clone)]
pub struct ScyllaJoinRequestRepository {
    session: Arc<Session>,
}

impl ScyllaJoinRequestRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS channel_join_requests (\
                    app_id bigint,\
                    channel_id bigint,\
                    user_id bigint,\
                    requested_at timestamp,\
                    PRIMARY KEY ((app_id, channel_id), user_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    async fn list_all_for_channel(
        &self,
        app_id: i64,
        channel_id: i64,
    ) -> Result<Vec<JoinRequestEntity>, RepositoryError> {
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT channel_id, user_id, requested_at FROM channel_join_requests WHERE app_id = ? AND channel_id = ?",
                (app_id, channel_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut items = Vec::new();
        for row in rows
            .rows::<JoinRequestRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let (channel_id, user_id, requested_at) =
                row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            items.push(JoinRequestEntity {
                channel_id,
                user_id,
                requested_at,
            });
        }
        items.sort_by(|a, b| {
            a.requested_at
                .cmp(&b.requested_at)
                .then(a.user_id.cmp(&b.user_id))
        });
        Ok(items)
    }
}

#[async_trait]
impl JoinRequestRepository for ScyllaJoinRequestRepository {
    async fn add(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        if channel_id <= 0 || user_id <= 0 {
            return Err(RepositoryError::Validation(
                "channel_id and user_id must be positive".to_string(),
            ));
        }

        if self.exists(channel_id, user_id).await? {
            return Ok(false);
        }

        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();
        self.session
            .query_unpaged(
                "INSERT INTO channel_join_requests (app_id, channel_id, user_id, requested_at) VALUES (?, ?, ?, ?)",
                (app_id, channel_id, user_id, Utc::now()),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(true)
    }

    async fn add_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        if app_id <= 0 || channel_id <= 0 || user_id <= 0 {
            return Err(RepositoryError::Validation(
                "app_id, channel_id, and user_id must be positive".to_string(),
            ));
        }
        if self.exists_for_app(app_id, channel_id, user_id).await? {
            return Ok(false);
        }
        self.init_schema().await?;
        self.session.query_unpaged("INSERT INTO channel_join_requests (app_id, channel_id, user_id, requested_at) VALUES (?, ?, ?, ?)", (app_id, channel_id, user_id, Utc::now())).await
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        Ok(true)
    }

    async fn remove(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        self.init_schema().await?;
        let existed = self.exists(channel_id, user_id).await?;
        if !existed {
            return Ok(false);
        }

        let app_id = crate::config::get_default_app_id();
        self.session
            .query_unpaged(
                "DELETE FROM channel_join_requests WHERE app_id = ? AND channel_id = ? AND user_id = ?",
                (app_id, channel_id, user_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(true)
    }

    async fn remove_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        if app_id <= 0 || channel_id <= 0 || user_id <= 0 {
            return Err(RepositoryError::Validation(
                "app_id, channel_id, and user_id must be positive".to_string(),
            ));
        }
        if !self.exists_for_app(app_id, channel_id, user_id).await? {
            return Ok(false);
        }
        self.session.query_unpaged("DELETE FROM channel_join_requests WHERE app_id = ? AND channel_id = ? AND user_id = ?", (app_id, channel_id, user_id)).await
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        Ok(true)
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError> {
        let app_id = crate::config::get_default_app_id();
        let items = self.list_all_for_channel(app_id, channel_id).await?;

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
    }

    async fn list_by_channel_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError> {
        if app_id <= 0 || channel_id <= 0 {
            return Ok(PagedResult::new(Vec::new(), 0, &pagination));
        }
        let items = self.list_all_for_channel(app_id, channel_id).await?;
        let total = items.len() as i64;
        let page = pagination.page.max(1);
        let page_size = pagination.page_size.max(1);
        Ok(PagedResult {
            items: items
                .into_iter()
                .skip(((page - 1) * page_size) as usize)
                .take(page_size as usize)
                .collect(),
            total,
            page,
            page_size,
        })
    }

    async fn take_all(&self, channel_id: i64) -> Result<Vec<i64>, RepositoryError> {
        let app_id = crate::config::get_default_app_id();
        let items = self.list_all_for_channel(app_id, channel_id).await?;
        if items.is_empty() {
            return Ok(Vec::new());
        }

        for item in &items {
            self.session
                .query_unpaged(
                    "DELETE FROM channel_join_requests WHERE app_id = ? AND channel_id = ? AND user_id = ?",
                    (app_id, item.channel_id, item.user_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
        }

        Ok(items.into_iter().map(|v| v.user_id).collect())
    }

    async fn take_all_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
    ) -> Result<Vec<i64>, RepositoryError> {
        if app_id <= 0 || channel_id <= 0 {
            return Ok(Vec::new());
        }
        let items = self.list_all_for_channel(app_id, channel_id).await?;
        for item in &items {
            self.session.query_unpaged("DELETE FROM channel_join_requests WHERE app_id = ? AND channel_id = ? AND user_id = ?", (app_id, item.channel_id, item.user_id)).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
        }
        Ok(items.into_iter().map(|item| item.user_id).collect())
    }

    async fn exists(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();

        let result = self
            .session
            .query_unpaged(
                "SELECT channel_id, user_id, requested_at FROM channel_join_requests WHERE app_id = ? AND channel_id = ? AND user_id = ?",
                (app_id, channel_id, user_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(rows
            .maybe_first_row::<JoinRequestRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .is_some())
    }

    async fn exists_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        if app_id <= 0 || channel_id <= 0 || user_id <= 0 {
            return Ok(false);
        }
        self.init_schema().await?;
        let result = self.session.query_unpaged("SELECT channel_id, user_id, requested_at FROM channel_join_requests WHERE app_id = ? AND channel_id = ? AND user_id = ?", (app_id, channel_id, user_id)).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
        Ok(result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .maybe_first_row::<JoinRequestRow>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .is_some())
    }
}
