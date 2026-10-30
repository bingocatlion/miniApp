//! Diesel Join Request Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;

use crate::db::DbPool;
use crate::repository::{
    JoinRequestEntity, JoinRequestRepository, PagedResult, Pagination, RepositoryError,
};
use crate::schema::channel_join_requests;

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = channel_join_requests)]
struct NewJoinRequestRow {
    pub app_id: i64,
    pub channel_id: i64,
    pub user_id: i64,
    pub requested_at: chrono::DateTime<chrono::Utc>,
}

/// Columns of [`JoinRequestRow`]; explicit so the row ignores ab_im extension columns (tenant_id, S4-C02).
const JOIN_REQUEST_COLUMNS: (
    channel_join_requests::channel_id,
    channel_join_requests::user_id,
    channel_join_requests::requested_at,
    channel_join_requests::app_id,
) = (
    channel_join_requests::channel_id,
    channel_join_requests::user_id,
    channel_join_requests::requested_at,
    channel_join_requests::app_id,
);

#[derive(Debug, Clone, Queryable)]
struct JoinRequestRow {
    pub channel_id: i64,
    pub user_id: i64,
    pub requested_at: chrono::DateTime<chrono::Utc>,
    pub app_id: i64,
}

pub struct DieselJoinRequestRepository {
    pool: DbPool,
}

impl DieselJoinRequestRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl JoinRequestRepository for DieselJoinRequestRepository {
    async fn add(
        &self,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<bool, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let row = NewJoinRequestRow {
                app_id: crate::config::get_default_app_id(),
                channel_id: channel_id_value,
                user_id: user_id_value,
                requested_at: Utc::now(),
            };

            let affected = diesel::insert_into(channel_join_requests::table)
                .values(row)
                .on_conflict((
                    channel_join_requests::app_id,
                    channel_join_requests::channel_id,
                    channel_join_requests::user_id,
                ))
                .do_nothing()
                .execute(&mut conn)?;

            Ok(affected > 0)
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn add_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<bool, RepositoryError> {
        if app_id <= 0 || channel_id_value <= 0 || user_id_value <= 0 {
            return Err(RepositoryError::Validation(
                "app_id, channel_id, and user_id must be positive".to_string(),
            ));
        }
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let row = NewJoinRequestRow {
                app_id,
                channel_id: channel_id_value,
                user_id: user_id_value,
                requested_at: Utc::now(),
            };
            let affected = diesel::insert_into(channel_join_requests::table)
                .values(row)
                .on_conflict((
                    channel_join_requests::app_id,
                    channel_join_requests::channel_id,
                    channel_join_requests::user_id,
                ))
                .do_nothing()
                .execute(&mut conn)?;
            Ok(affected > 0)
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    async fn remove(
        &self,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<bool, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let affected = diesel::delete(
                channel_join_requests::table
                    .filter(channel_join_requests::channel_id.eq(channel_id_value))
                    .filter(channel_join_requests::user_id.eq(user_id_value)),
            )
            .execute(&mut conn)?;

            Ok(affected > 0)
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn remove_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<bool, RepositoryError> {
        if app_id <= 0 || channel_id_value <= 0 || user_id_value <= 0 {
            return Err(RepositoryError::Validation(
                "app_id, channel_id, and user_id must be positive".to_string(),
            ));
        }
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            Ok(diesel::delete(
                channel_join_requests::table
                    .filter(channel_join_requests::app_id.eq(app_id))
                    .filter(channel_join_requests::channel_id.eq(channel_id_value))
                    .filter(channel_join_requests::user_id.eq(user_id_value)),
            )
            .execute(&mut conn)?
                > 0)
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    async fn list_by_channel(
        &self,
        channel_id_value: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let count_query = channel_join_requests::table
                .into_boxed()
                .filter(channel_join_requests::channel_id.eq(channel_id_value));
            let total: i64 = count_query.count().get_result(&mut conn)?;

            let rows = channel_join_requests::table
                .filter(channel_join_requests::channel_id.eq(channel_id_value))
                .order((
                    channel_join_requests::requested_at.asc(),
                    channel_join_requests::user_id.asc(),
                ))
                .limit(pagination.page_size as i64)
                .offset(pagination.offset() as i64)
                .select(JOIN_REQUEST_COLUMNS)
                .load::<JoinRequestRow>(&mut conn)?;

            let items = rows
                .into_iter()
                .map(|row| JoinRequestEntity {
                    channel_id: row.channel_id,
                    user_id: row.user_id,
                    requested_at: row.requested_at,
                })
                .collect();

            Ok(PagedResult::new(items, total, &pagination))
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn list_by_channel_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError> {
        if app_id <= 0 || channel_id_value <= 0 {
            return Ok(PagedResult::new(Vec::new(), 0, &pagination));
        }
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let base = channel_join_requests::table
                .filter(channel_join_requests::app_id.eq(app_id))
                .filter(channel_join_requests::channel_id.eq(channel_id_value));
            let total = base.clone().count().get_result::<i64>(&mut conn)?;
            let rows = base
                .order((
                    channel_join_requests::requested_at.asc(),
                    channel_join_requests::user_id.asc(),
                ))
                .limit(pagination.page_size.max(1) as i64)
                .offset(pagination.offset() as i64)
                .select(JOIN_REQUEST_COLUMNS)
                .load::<JoinRequestRow>(&mut conn)?;
            Ok(PagedResult::new(
                rows.into_iter()
                    .map(|row| JoinRequestEntity {
                        channel_id: row.channel_id,
                        user_id: row.user_id,
                        requested_at: row.requested_at,
                    })
                    .collect(),
                total,
                &pagination,
            ))
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    async fn take_all(&self, channel_id_value: i64) -> Result<Vec<i64>, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;

            conn.transaction::<Vec<i64>, diesel::result::Error, _>(|conn| {
                let mut deleted_rows: Vec<(i64, chrono::DateTime<chrono::Utc>)> =
                    channel_join_requests::table
                        .filter(channel_join_requests::channel_id.eq(channel_id_value))
                        .select((
                            channel_join_requests::user_id,
                            channel_join_requests::requested_at,
                        ))
                        .load(conn)?;

                if !deleted_rows.is_empty() {
                    diesel::delete(
                        channel_join_requests::table
                            .filter(channel_join_requests::channel_id.eq(channel_id_value)),
                    )
                    .execute(conn)?;
                }

                deleted_rows.sort_by(|left, right| left.1.cmp(&right.1).then(left.0.cmp(&right.0)));

                Ok(deleted_rows
                    .into_iter()
                    .map(|(user_id, _)| user_id)
                    .collect())
            })
            .map_err(RepositoryError::from)
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn take_all_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
    ) -> Result<Vec<i64>, RepositoryError> {
        if app_id <= 0 || channel_id_value <= 0 {
            return Ok(Vec::new());
        }
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            conn.transaction::<Vec<i64>, diesel::result::Error, _>(|conn| {
                let mut rows: Vec<(i64, chrono::DateTime<chrono::Utc>)> =
                    channel_join_requests::table
                        .filter(channel_join_requests::app_id.eq(app_id))
                        .filter(channel_join_requests::channel_id.eq(channel_id_value))
                        .select((
                            channel_join_requests::user_id,
                            channel_join_requests::requested_at,
                        ))
                        .load(conn)?;
                diesel::delete(
                    channel_join_requests::table
                        .filter(channel_join_requests::app_id.eq(app_id))
                        .filter(channel_join_requests::channel_id.eq(channel_id_value)),
                )
                .execute(conn)?;
                rows.sort_by(|left, right| left.1.cmp(&right.1).then(left.0.cmp(&right.0)));
                Ok(rows.into_iter().map(|(user_id, _)| user_id).collect())
            })
            .map_err(RepositoryError::from)
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    async fn exists(
        &self,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<bool, RepositoryError> {
        let pool = self.pool.clone();

        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            let exists = channel_join_requests::table
                .filter(channel_join_requests::channel_id.eq(channel_id_value))
                .filter(channel_join_requests::user_id.eq(user_id_value))
                .select(diesel::dsl::count_star().gt(0))
                .get_result::<bool>(&mut conn)?;

            Ok(exists)
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn exists_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<bool, RepositoryError> {
        if app_id <= 0 || channel_id_value <= 0 || user_id_value <= 0 {
            return Ok(false);
        }
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            channel_join_requests::table
                .filter(channel_join_requests::app_id.eq(app_id))
                .filter(channel_join_requests::channel_id.eq(channel_id_value))
                .filter(channel_join_requests::user_id.eq(user_id_value))
                .select(diesel::dsl::count_star().gt(0))
                .get_result::<bool>(&mut conn)
                .map_err(RepositoryError::from)
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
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

    fn try_get_test_repository() -> Option<(DieselJoinRequestRepository, DbPool)> {
        if !has_database_url() {
            println!("⚠️ Skipping DieselJoinRequestRepository tests: database URL not set");
            return None;
        }

        let pool = match crate::db::establish_connection_pool() {
            Ok(pool) => pool,
            Err(err) => {
                println!(
                    "⚠️ Skipping DieselJoinRequestRepository tests: failed to connect DB: {}",
                    err
                );
                return None;
            }
        };

        if let Err(err) = ensure_join_request_table(&pool) {
            println!(
                "⚠️ Skipping DieselJoinRequestRepository tests: failed to prepare table: {}",
                err
            );
            return None;
        }

        Some((DieselJoinRequestRepository::new(pool.clone()), pool))
    }

    fn ensure_join_request_table(pool: &DbPool) -> Result<(), RepositoryError> {
        let mut conn = pool.get()?;
        let create_sql = if false {
            "CREATE TABLE IF NOT EXISTS channel_join_requests (\
                app_id BIGINT NOT NULL DEFAULT 0,\
                channel_id BIGINT NOT NULL,\
                user_id BIGINT NOT NULL,\
                requested_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,\
                PRIMARY KEY (app_id, channel_id, user_id)\
            )"
        } else if false {
            "CREATE TABLE IF NOT EXISTS channel_join_requests (\
                app_id BIGINT NOT NULL DEFAULT 0,\
                channel_id BIGINT NOT NULL,\
                user_id BIGINT NOT NULL,\
                requested_at TEXT NOT NULL DEFAULT (datetime('now')),\
                PRIMARY KEY (app_id, channel_id, user_id)\
            )"
        } else {
            "CREATE TABLE IF NOT EXISTS channel_join_requests (\
                app_id BIGINT NOT NULL DEFAULT 0,\
                channel_id BIGINT NOT NULL,\
                user_id BIGINT NOT NULL,\
                requested_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                PRIMARY KEY (app_id, channel_id, user_id)\
            )"
        };
        diesel::sql_query(create_sql).execute(&mut conn)?;
        let alter_sql = if false {
            "ALTER TABLE channel_join_requests ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0"
        } else if false {
            "ALTER TABLE channel_join_requests ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0"
        } else {
            "ALTER TABLE channel_join_requests ADD COLUMN IF NOT EXISTS app_id BIGINT NOT NULL DEFAULT 0"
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
        diesel::sql_query(
            "CREATE UNIQUE INDEX IF NOT EXISTS uq_test_channel_join_requests_app_scope
             ON channel_join_requests (app_id, channel_id, user_id)",
        )
        .execute(&mut conn)?;
        Ok(())
    }

    fn cleanup_channel(pool: &DbPool, channel_id: i64) -> Result<(), RepositoryError> {
        let mut conn = pool.get()?;
        diesel::delete(
            channel_join_requests::table.filter(channel_join_requests::channel_id.eq(channel_id)),
        )
        .execute(&mut conn)?;
        Ok(())
    }

    fn unique_channel_id(suffix: i64) -> i64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as i64;
        nanos.saturating_mul(10).saturating_add(suffix)
    }

    #[tokio::test]
    async fn test_add_exists_remove_roundtrip() {
        let (repo, pool) = match try_get_test_repository() {
            Some(v) => v,
            None => return,
        };

        let channel_id = unique_channel_id(1);
        let user_id = 2001;
        cleanup_channel(&pool, channel_id).unwrap();

        assert!(repo.add(channel_id, user_id).await.unwrap());
        assert!(!repo.add(channel_id, user_id).await.unwrap());
        assert!(repo.exists(channel_id, user_id).await.unwrap());

        assert!(repo.remove(channel_id, user_id).await.unwrap());
        assert!(!repo.exists(channel_id, user_id).await.unwrap());
        assert!(!repo.remove(channel_id, user_id).await.unwrap());

        cleanup_channel(&pool, channel_id).unwrap();
    }

    #[tokio::test]
    async fn test_take_all_ordered_by_requested_at_then_user_id() {
        let (repo, pool) = match try_get_test_repository() {
            Some(v) => v,
            None => return,
        };

        let channel_id = unique_channel_id(2);
        cleanup_channel(&pool, channel_id).unwrap();

        let same_time = Utc::now();
        let earlier = same_time - chrono::Duration::milliseconds(5);
        let later = same_time + chrono::Duration::milliseconds(5);

        let default_app = crate::config::get_default_app_id();
        let rows = vec![
            NewJoinRequestRow {
                app_id: default_app,
                channel_id,
                user_id: 30,
                requested_at: same_time,
            },
            NewJoinRequestRow {
                app_id: default_app,
                channel_id,
                user_id: 10,
                requested_at: same_time,
            },
            NewJoinRequestRow {
                app_id: default_app,
                channel_id,
                user_id: 5,
                requested_at: earlier,
            },
            NewJoinRequestRow {
                app_id: default_app,
                channel_id,
                user_id: 40,
                requested_at: later,
            },
            NewJoinRequestRow {
                app_id: default_app,
                channel_id,
                user_id: 20,
                requested_at: same_time,
            },
        ];

        {
            let mut conn = pool.get().unwrap();

            #[cfg(feature = "diesel-backend")]
            diesel::insert_into(channel_join_requests::table)
                .values(&rows)
                .on_conflict((
                    channel_join_requests::app_id,
                    channel_join_requests::channel_id,
                    channel_join_requests::user_id,
                ))
                .do_nothing()
                .execute(&mut conn)
                .unwrap();
        }

        let users = repo.take_all(channel_id).await.unwrap();
        assert_eq!(users, vec![5, 10, 20, 30, 40]);

        let users_after_clear = repo.take_all(channel_id).await.unwrap();
        assert!(users_after_clear.is_empty());

        cleanup_channel(&pool, channel_id).unwrap();
    }

    #[tokio::test]
    async fn test_concurrent_add_is_idempotent() {
        let (repo, pool) = match try_get_test_repository() {
            Some(v) => v,
            None => return,
        };

        let channel_id = unique_channel_id(3);
        let user_id = 3001;
        cleanup_channel(&pool, channel_id).unwrap();

        let repo = std::sync::Arc::new(repo);
        let mut handles = Vec::new();
        for _ in 0..16 {
            let repo_cloned = repo.clone();
            handles.push(tokio::spawn(async move {
                repo_cloned.add(channel_id, user_id).await.unwrap_or(false)
            }));
        }

        let mut inserted_count = 0;
        for handle in handles {
            if handle.await.unwrap_or(false) {
                inserted_count += 1;
            }
        }

        assert_eq!(
            inserted_count, 1,
            "exactly one concurrent add should insert"
        );
        assert!(repo.exists(channel_id, user_id).await.unwrap());

        cleanup_channel(&pool, channel_id).unwrap();
    }
}
