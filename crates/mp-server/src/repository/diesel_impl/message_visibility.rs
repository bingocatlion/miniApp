//! PostgreSQL per-user message hiding on `ab_im.im_message_hidden` ("delete for me", user decision 2026-10-27).
//!
//! A hidden message stays in `protocol_messages` for every other participant; history reads of the hiding user
//! filter the msg_uids returned by [`MessageVisibilityRepository::hidden_message_ids`]. Rows disappear with the
//! message (FK cascade) or on unhide. All statements run in the app's TenantTx.

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;
use uuid::Uuid;

use crate::db::DbPool;
use crate::repository::diesel_impl::tenant_tx::TenantTx;
use crate::repository::{MessageVisibilityRepository, RepositoryError};
use crate::schema::im_message_hidden;

/// Diesel implementation of [`MessageVisibilityRepository`].
pub struct DieselMessageVisibilityRepository {
    pool: DbPool,
}

impl DieselMessageVisibilityRepository {
    /// Repository over the shared PostgreSQL pool.
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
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

/// Sorted, de-duplicated ids (stable statements, no duplicate-key retries).
fn unique(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[async_trait]
impl MessageVisibilityRepository for DieselMessageVisibilityRepository {
    async fn hide_messages_for_user(
        &self,
        app_id: i64,
        user_id: i64,
        message_ids: Vec<Uuid>,
    ) -> Result<usize, RepositoryError> {
        validate(app_id, user_id)?;
        let ids = unique(message_ids);
        if ids.is_empty() {
            return Ok(0);
        }
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_for_app(&mut conn, app_id, |c, _| {
                let now = Utc::now();
                let rows: Vec<_> = ids
                    .iter()
                    .map(|id| {
                        (
                            im_message_hidden::app_id.eq(app_id),
                            im_message_hidden::user_id.eq(user_id),
                            im_message_hidden::message_id.eq(*id),
                            im_message_hidden::hidden_at.eq(now),
                        )
                    })
                    .collect();
                let hidden = diesel::insert_into(im_message_hidden::table)
                    .values(rows)
                    .on_conflict_do_nothing()
                    .execute(c)?;
                tracing::debug!(
                    app_id,
                    requested = ids.len(),
                    hidden,
                    "hide messages for user"
                );
                Ok(hidden)
            })
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn unhide_messages_for_user(
        &self,
        app_id: i64,
        user_id: i64,
        message_ids: Vec<Uuid>,
    ) -> Result<usize, RepositoryError> {
        validate(app_id, user_id)?;
        let ids = unique(message_ids);
        if ids.is_empty() {
            return Ok(0);
        }
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_for_app(&mut conn, app_id, |c, _| {
                let removed = diesel::delete(
                    im_message_hidden::table
                        .filter(im_message_hidden::app_id.eq(app_id))
                        .filter(im_message_hidden::user_id.eq(user_id))
                        .filter(im_message_hidden::message_id.eq_any(&ids)),
                )
                .execute(c)?;
                tracing::debug!(app_id, removed, "unhide messages for user");
                Ok(removed)
            })
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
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
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_for_app(&mut conn, app_id, |c, _| {
                Ok(im_message_hidden::table
                    .filter(im_message_hidden::app_id.eq(app_id))
                    .filter(im_message_hidden::user_id.eq(user_id))
                    .filter(im_message_hidden::message_id.eq_any(&ids))
                    .select(im_message_hidden::message_id)
                    .order(im_message_hidden::message_id.asc())
                    .load::<Uuid>(c)?)
            })
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }
}
