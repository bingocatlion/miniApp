//! ScyllaDB per-user message hiding (`im_message_hidden`, user decision 2026-10-27; PostgreSQL counterpart:
//! diesel_impl/message_visibility.rs). Schema: scylla/migrations/2026-10-27-000035_create_im_message_hidden.
//! `hide` reads the partition first and inserts only missing ids, so the newly-hidden count matches PostgreSQL's
//! `ON CONFLICT DO NOTHING` (writes are idempotent upserts; concurrent hides may both count); there is no cascade from message deletion (Scylla has no FK): readers only ask about
//! message ids they still hold.

use async_trait::async_trait;
use chrono::Utc;
use scylla::client::session::Session;
use std::sync::Arc;
use uuid::Uuid;

use crate::repository::{MessageVisibilityRepository, RepositoryError};

/// ScyllaDB implementation of [`MessageVisibilityRepository`].
#[derive(Clone)]
pub struct ScyllaMessageVisibilityRepository {
    session: Arc<Session>,
}

impl ScyllaMessageVisibilityRepository {
    /// Repository over a connected session (keyspace selected by the session).
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }
}

fn validate(app_id: i64, user_id: i64) -> Result<(), RepositoryError> {
    if app_id < 0 || user_id <= 0 {
        return Err(RepositoryError::Validation(
            "app_id must be >= 0 and user_id positive".to_string(),
        ));
    }
    Ok(())
}

fn unique(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn query_err(e: impl std::fmt::Display) -> RepositoryError {
    RepositoryError::Query(e.to_string())
}

#[async_trait]
impl MessageVisibilityRepository for ScyllaMessageVisibilityRepository {
    async fn hide_messages_for_user(
        &self,
        app_id: i64,
        user_id: i64,
        message_ids: Vec<Uuid>,
    ) -> Result<usize, RepositoryError> {
        validate(app_id, user_id)?;
        let ids = unique(message_ids);
        let already = self
            .hidden_message_ids(app_id, user_id, ids.clone())
            .await?;
        let mut hidden = 0;
        for id in ids {
            if already.binary_search(&id).is_ok() {
                continue;
            }
            self.session
                .query_unpaged(
                    "INSERT INTO im_message_hidden (app_id, user_id, message_id, hidden_at) VALUES (?, ?, ?, ?)",
                    (app_id, user_id, id, Utc::now()),
                )
                .await
                .map_err(query_err)?;
            hidden += 1;
        }
        tracing::debug!(app_id, hidden, "scylla hide messages for user");
        Ok(hidden)
    }

    async fn unhide_messages_for_user(
        &self,
        app_id: i64,
        user_id: i64,
        message_ids: Vec<Uuid>,
    ) -> Result<usize, RepositoryError> {
        validate(app_id, user_id)?;
        let ids = unique(message_ids);
        let present = self.hidden_message_ids(app_id, user_id, ids).await?;
        for id in &present {
            self.session
                .query_unpaged(
                    "DELETE FROM im_message_hidden WHERE app_id = ? AND user_id = ? AND message_id = ?",
                    (app_id, user_id, *id),
                )
                .await
                .map_err(query_err)?;
        }
        Ok(present.len())
    }

    async fn hidden_message_ids(
        &self,
        app_id: i64,
        user_id: i64,
        message_ids: Vec<Uuid>,
    ) -> Result<Vec<Uuid>, RepositoryError> {
        validate(app_id, user_id)?;
        let ids = unique(message_ids);
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let result = self
            .session
            .query_unpaged(
                "SELECT message_id FROM im_message_hidden WHERE app_id = ? AND user_id = ? AND message_id IN ?",
                (app_id, user_id, ids),
            )
            .await
            .map_err(query_err)?;
        let rows = result.into_rows_result().map_err(query_err)?;
        let mut out = Vec::new();
        for row in rows.rows::<(Uuid,)>().map_err(query_err)? {
            out.push(row.map_err(query_err)?.0);
        }
        out.sort_unstable();
        Ok(out)
    }
}
