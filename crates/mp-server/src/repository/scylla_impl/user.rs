//! ScyllaDB User Repository 实现

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use std::sync::Arc;
use uuid::Uuid;

use crate::repository::{
    log_user_repository_slow_operation, user_repository_slow_query_threshold, NewUserEntity,
    PagedResult, Pagination, RepositoryError, UpdateUserEntity, UserEntity, UserFilter,
    UserRepository,
};

/// ScyllaDB 用户 Repository
pub struct ScyllaUserRepository {
    session: Arc<Session>,
}

impl ScyllaUserRepository {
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
        log_user_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            user_repository_slow_query_threshold(),
        );
        result
    }

    fn row_to_entity(
        row: (
            i64,
            Uuid,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            bool,
            DateTime<Utc>,
            DateTime<Utc>,
            Option<DateTime<Utc>>,
        ),
    ) -> Option<UserEntity> {
        let (
            id,
            tenant_id,
            username,
            email,
            password_hash,
            real_name,
            avatar,
            phone,
            is_active,
            created_at,
            updated_at,
            deleted_at,
        ) = row;

        if deleted_at.is_some() {
            return None;
        }

        Some(UserEntity {
            id,
            tenant_id,
            username,
            email,
            password_hash,
            real_name,
            avatar,
            phone,
            is_active,
            created_at,
            updated_at,
            deleted_at,
        })
    }

    fn matches_filter(entity: &UserEntity, filter: &UserFilter) -> bool {
        if let Some(tenant_id) = filter.tenant_id {
            if entity.tenant_id != tenant_id {
                return false;
            }
        }

        if let Some(username) = &filter.username {
            let keyword = username.to_lowercase();
            if !entity.username.to_lowercase().contains(&keyword) {
                return false;
            }
        }

        if let Some(email) = &filter.email {
            let keyword = email.to_lowercase();
            if !entity.email.to_lowercase().contains(&keyword) {
                return false;
            }
        }

        if let Some(search) = &filter.search {
            let keyword = search.to_lowercase();
            if !entity.username.to_lowercase().contains(&keyword)
                && !entity.email.to_lowercase().contains(&keyword)
                && !entity
                    .real_name
                    .as_deref()
                    .map(|value| value.to_lowercase().contains(&keyword))
                    .unwrap_or(false)
                && !entity
                    .phone
                    .as_deref()
                    .map(|value| value.to_lowercase().contains(&keyword))
                    .unwrap_or(false)
            {
                return false;
            }
        }

        if let Some(is_active) = filter.is_active {
            if entity.is_active != is_active {
                return false;
            }
        }

        true
    }

    async fn query_first_user(
        &self,
        statement: &str,
        values: impl scylla::serialize::row::SerializeRow,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(statement, values)
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows_result = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        if let Some(row) = rows_result
            .maybe_first_row::<UserRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            return Ok(Self::row_to_entity(row));
        }

        Ok(None)
    }

    async fn find_by_id_internal(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
        let query = r#"
            SELECT id, tenant_id, username, email, password_hash, real_name,
                   avatar, phone, is_active, created_at, updated_at, deleted_at
            FROM users WHERE id = ? ALLOW FILTERING
        "#;

        self.query_first_user(query, (id,)).await
    }

    async fn find_by_username_global_internal(
        &self,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        let query = r#"
            SELECT id, tenant_id, username, email, password_hash, real_name, 
                   avatar, phone, is_active, created_at, updated_at, deleted_at
            FROM users WHERE username = ? ALLOW FILTERING
        "#;

        self.query_first_user(query, (username,)).await
    }

    async fn find_by_username_internal(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        let query = r#"
            SELECT id, tenant_id, username, email, password_hash, real_name, 
                   avatar, phone, is_active, created_at, updated_at, deleted_at
            FROM users WHERE tenant_id = ? AND username = ? ALLOW FILTERING
        "#;

        self.query_first_user(query, (tenant_id, username)).await
    }

    async fn find_by_email_internal(
        &self,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        let query = r#"
            SELECT id, tenant_id, username, email, password_hash, real_name, 
                   avatar, phone, is_active, created_at, updated_at, deleted_at
            FROM users WHERE tenant_id = ? AND email = ? ALLOW FILTERING
        "#;

        self.query_first_user(query, (tenant_id, email)).await
    }
}

type UserRow = (
    i64,
    Uuid,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    DateTime<Utc>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

#[async_trait]
impl UserRepository for ScyllaUserRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe_slow_query("user_repository.scylladb.find_by_id", async move {
            self.find_by_id_internal(id).await
        })
        .await
    }

    async fn find_by_username_global(
        &self,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe_slow_query(
            "user_repository.scylladb.find_by_username_global",
            async move { self.find_by_username_global_internal(username).await },
        )
        .await
    }

    async fn find_by_username(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe_slow_query("user_repository.scylladb.find_by_username", async move {
            self.find_by_username_internal(tenant_id, username).await
        })
        .await
    }

    async fn find_by_email(
        &self,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe_slow_query("user_repository.scylladb.find_by_email", async move {
            self.find_by_email_internal(tenant_id, email).await
        })
        .await
    }

    async fn create(&self, user: NewUserEntity) -> Result<UserEntity, RepositoryError> {
        self.observe_slow_query("user_repository.scylladb.create", async move {
            let now = Utc::now();

            let query = r#"
                INSERT INTO users (id, tenant_id, username, email, password_hash, real_name,
                                   avatar, phone, is_active, created_at, updated_at)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#;

            self.session
                .query_unpaged(
                    query,
                    (
                        user.id,
                        user.tenant_id,
                        &user.username,
                        &user.email,
                        &user.password_hash,
                        &user.real_name,
                        &user.avatar,
                        &user.phone,
                        user.is_active,
                        now,
                        now,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(UserEntity {
                id: user.id,
                tenant_id: user.tenant_id,
                username: user.username,
                email: user.email,
                password_hash: user.password_hash,
                real_name: user.real_name,
                avatar: user.avatar,
                phone: user.phone,
                is_active: user.is_active,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            })
        })
        .await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateUserEntity,
    ) -> Result<UserEntity, RepositoryError> {
        self.observe_slow_query("user_repository.scylladb.update", async move {
            let existing = self
                .find_by_id_internal(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound("User not found".to_string()))?;

            let now = Utc::now();
            let new_email = update.email.unwrap_or(existing.email);
            let new_real_name = update.real_name.or(existing.real_name);
            let new_avatar = update.avatar.or(existing.avatar);
            let new_phone = update.phone.or(existing.phone);
            let new_is_active = update.is_active.unwrap_or(existing.is_active);

            let query = r#"
                UPDATE users SET email = ?, real_name = ?, avatar = ?, phone = ?,
                                is_active = ?, updated_at = ?
                WHERE tenant_id = ? AND id = ?
            "#;

            self.session
                .query_unpaged(
                    query,
                    (
                        &new_email,
                        &new_real_name,
                        &new_avatar,
                        &new_phone,
                        new_is_active,
                        now,
                        existing.tenant_id,
                        id,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(UserEntity {
                id,
                tenant_id: existing.tenant_id,
                username: existing.username,
                email: new_email,
                password_hash: existing.password_hash,
                real_name: new_real_name,
                avatar: new_avatar,
                phone: new_phone,
                is_active: new_is_active,
                created_at: existing.created_at,
                updated_at: now,
                deleted_at: None,
            })
        })
        .await
    }

    async fn update_username(
        &self,
        id: i64,
        username: &str,
    ) -> Result<UserEntity, RepositoryError> {
        self.observe_slow_query("user_repository.scylladb.update_username", async move {
            let existing = self
                .find_by_id_internal(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound("User not found".to_string()))?;

            if existing.username != username {
                if let Some(conflict) = self.find_by_username_global_internal(username).await? {
                    if conflict.id != id {
                        return Err(RepositoryError::AlreadyExists(
                            "Username already exists".to_string(),
                        ));
                    }
                }
            }

            let now = Utc::now();
            let query = r#"
                UPDATE users SET username = ?, updated_at = ?
                WHERE tenant_id = ? AND id = ?
            "#;

            self.session
                .query_unpaged(query, (username, now, existing.tenant_id, id))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(UserEntity {
                id,
                tenant_id: existing.tenant_id,
                username: username.to_string(),
                email: existing.email,
                password_hash: existing.password_hash,
                real_name: existing.real_name,
                avatar: existing.avatar,
                phone: existing.phone,
                is_active: existing.is_active,
                created_at: existing.created_at,
                updated_at: now,
                deleted_at: existing.deleted_at,
            })
        })
        .await
    }

    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("user_repository.scylladb.soft_delete", async move {
            let existing = self
                .find_by_id_internal(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound("User not found".to_string()))?;

            let now = Utc::now();

            let query = "UPDATE users SET deleted_at = ? WHERE tenant_id = ? AND id = ?";

            self.session
                .query_unpaged(query, (now, existing.tenant_id, id))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn list(
        &self,
        filter: UserFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<UserEntity>, RepositoryError> {
        self.observe_slow_query("user_repository.scylladb.list", async move {
            let query = "SELECT id, tenant_id, username, email, password_hash, real_name, \
                         avatar, phone, is_active, created_at, updated_at, deleted_at \
                         FROM users ALLOW FILTERING";

            let result = self
                .session
                .query_unpaged(query, &[])
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let mut items = Vec::new();

            let rows_result = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            for row in rows_result
                .rows::<UserRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                if let Some(entity) = Self::row_to_entity(row) {
                    if Self::matches_filter(&entity, &filter) {
                        items.push(entity);
                    }
                }
            }

            items.sort_by(|a, b| b.created_at.cmp(&a.created_at));

            let total = items.len() as i64;
            let offset = pagination.offset() as usize;
            let paged_items = if offset < items.len() {
                items
                    .into_iter()
                    .skip(offset)
                    .take(pagination.page_size as usize)
                    .collect()
            } else {
                Vec::new()
            };

            Ok(PagedResult::new(paged_items, total, &pagination))
        })
        .await
    }

    async fn username_exists(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query("user_repository.scylladb.username_exists", async move {
            Ok(self
                .find_by_username_internal(tenant_id, username)
                .await?
                .is_some())
        })
        .await
    }

    async fn email_exists(&self, tenant_id: Uuid, email: &str) -> Result<bool, RepositoryError> {
        self.observe_slow_query("user_repository.scylladb.email_exists", async move {
            Ok(self
                .find_by_email_internal(tenant_id, email)
                .await?
                .is_some())
        })
        .await
    }
}
