//! Diesel User Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;
use uuid::Uuid;

use super::like_utils::escape_like_contains_pattern;
use crate::db::DbPool;
use crate::models::{NewUser, UpdateUser, User};
use crate::repository::{
    log_user_repository_slow_operation, user_repository_slow_query_threshold, NewUserEntity,
    PagedResult, Pagination, RepositoryError, UpdateUserEntity, UserEntity, UserFilter,
    UserRepository,
};
use crate::schema::users;

/// Diesel 用户 Repository
pub struct DieselUserRepository {
    pool: DbPool,
}

impl DieselUserRepository {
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
        log_user_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            user_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl UserRepository for DieselUserRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe_slow_query("user_repository.diesel.find_by_id", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let user = users::table
                    .find(id)
                    .filter(users::deleted_at.is_null())
                    .select(User::as_select())
                    .first::<User>(&mut conn)
                    .optional()?;

                Ok(user.map(UserEntity::from))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    #[cfg(feature = "im")]
    async fn find_platform_im_profile(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        user_id: i64,
    ) -> Result<Option<crate::repository::PlatformImUserProfile>, RepositoryError> {
        use super::TenantTx;
        use crate::repository::PlatformImUserProfile;
        use diesel::sql_types::{BigInt, Nullable, Text, Uuid as SqlUuid};

        #[derive(diesel::QueryableByName)]
        struct ProfileRow {
            #[diesel(sql_type = Nullable<Text>)]
            nickname: Option<String>,
        }

        let pool = self.pool.clone();
        self.observe_slow_query(
            "user_repository.diesel.find_platform_im_profile",
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    TenantTx::run(&mut conn, tenant_id, |conn| {
                        let row = diesel::sql_query(
                            "SELECT nickname FROM mp_im.read_protocol_user_profile($1, $2, $3)",
                        )
                        .bind::<SqlUuid, _>(tenant_id)
                        .bind::<BigInt, _>(app_id)
                        .bind::<BigInt, _>(user_id)
                        .get_result::<ProfileRow>(conn)
                        .optional()?;
                        Ok(row.map(|row| PlatformImUserProfile {
                            nickname: row.nickname,
                        }))
                    })
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn find_by_username_global(
        &self,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe_slow_query(
            "user_repository.diesel.find_by_username_global",
            async move {
                let pool = self.pool.clone();
                let username = username.to_string();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let user = users::table
                        .filter(users::username.eq(&username))
                        .filter(users::deleted_at.is_null())
                        .select(User::as_select())
                        .first::<User>(&mut conn)
                        .optional()?;

                    Ok(user.map(UserEntity::from))
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn find_by_username(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe_slow_query("user_repository.diesel.find_by_username", async move {
            let pool = self.pool.clone();
            let username = username.to_string();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_tenant_id = crate::db_types::as_db_uuid(tenant_id);

                let user = users::table
                    .filter(users::tenant_id.eq(db_tenant_id))
                    .filter(users::username.eq(&username))
                    .filter(users::deleted_at.is_null())
                    .select(User::as_select())
                    .first::<User>(&mut conn)
                    .optional()?;

                Ok(user.map(UserEntity::from))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn find_by_email(
        &self,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe_slow_query("user_repository.diesel.find_by_email", async move {
            let pool = self.pool.clone();
            let email = email.to_string();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_tenant_id = crate::db_types::as_db_uuid(tenant_id);

                let user = users::table
                    .filter(users::tenant_id.eq(db_tenant_id))
                    .filter(users::email.eq(&email))
                    .filter(users::deleted_at.is_null())
                    .select(User::as_select())
                    .first::<User>(&mut conn)
                    .optional()?;

                Ok(user.map(UserEntity::from))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn create(&self, user: NewUserEntity) -> Result<UserEntity, RepositoryError> {
        self.observe_slow_query("user_repository.diesel.create", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let created_id = user.id;

                let new_user = NewUser {
                    id: created_id,
                    tenant_id: user.tenant_id,
                    username: user.username,
                    email: user.email,
                    password_hash: user.password_hash,
                    real_name: user.real_name,
                    avatar: user.avatar,
                    phone: user.phone,
                    is_active: user.is_active,
                };

                let created: User = diesel::insert_into(users::table)
                    .values(new_user)
                    .returning(User::as_returning())
                    .get_result(&mut conn)?;

                Ok(UserEntity::from(created))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateUserEntity,
    ) -> Result<UserEntity, RepositoryError> {
        self.observe_slow_query("user_repository.diesel.update", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let diesel_update = UpdateUser {
                    email: update.email,
                    real_name: update.real_name,
                    avatar: update.avatar,
                    phone: update.phone,
                    is_active: update.is_active,
                    updated_at: Some(Utc::now()),
                };

                let updated: User = diesel::update(users::table.find(id))
                    .set(diesel_update)
                    .returning(User::as_returning())
                    .get_result(&mut conn)?;

                Ok(UserEntity::from(updated))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update_username(
        &self,
        id: i64,
        username: &str,
    ) -> Result<UserEntity, RepositoryError> {
        self.observe_slow_query("user_repository.diesel.update_username", async move {
            let pool = self.pool.clone();
            let username = username.trim().to_string();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let existing = users::table
                    .find(id)
                    .filter(users::deleted_at.is_null())
                    .select(User::as_select())
                    .first::<User>(&mut conn)
                    .optional()?;
                if existing.is_none() {
                    return Err(RepositoryError::NotFound("User not found".to_string()));
                }

                let conflict_exists: bool = users::table
                    .filter(users::username.eq(&username))
                    .filter(users::id.ne(id))
                    .filter(users::deleted_at.is_null())
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result(&mut conn)?;
                if conflict_exists {
                    return Err(RepositoryError::AlreadyExists(
                        "Username already exists".to_string(),
                    ));
                }

                let updated: User = diesel::update(users::table.find(id))
                    .set((
                        users::username.eq(&username),
                        users::updated_at.eq(crate::db_types::as_db_time(Utc::now())),
                    ))
                    .returning(User::as_returning())
                    .get_result(&mut conn)?;

                Ok(UserEntity::from(updated))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("user_repository.diesel.soft_delete", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let now = crate::db_types::as_db_time(Utc::now());

                diesel::update(users::table.find(id))
                    .set(users::deleted_at.eq(Some(now)))
                    .execute(&mut conn)?;

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list(
        &self,
        filter: UserFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<UserEntity>, RepositoryError> {
        self.observe_slow_query("user_repository.diesel.list", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let mut query = users::table
                    .filter(users::deleted_at.is_null())
                    .into_boxed();
                let mut count_query = users::table
                    .filter(users::deleted_at.is_null())
                    .into_boxed();

                if let Some(tenant_id) = filter.tenant_id {
                    let db_tenant_id = crate::db_types::as_db_uuid(tenant_id);
                    query = query.filter(users::tenant_id.eq(db_tenant_id));
                    count_query = count_query.filter(users::tenant_id.eq(db_tenant_id));
                }

                if let Some(ref username) = filter.username {
                    let pattern = format!("%{}%", escape_like_contains_pattern(username));
                    query = query.filter(users::username.like(pattern.clone()).escape('\\'));
                    count_query = count_query.filter(users::username.like(pattern).escape('\\'));
                }

                if let Some(ref email) = filter.email {
                    let pattern = format!("%{}%", escape_like_contains_pattern(email));
                    query = query.filter(users::email.like(pattern.clone()).escape('\\'));
                    count_query = count_query.filter(users::email.like(pattern).escape('\\'));
                }

                if let Some(ref search) = filter.search {
                    let pattern = format!("%{}%", escape_like_contains_pattern(search));
                    query = query.filter(
                        users::username
                            .like(pattern.clone())
                            .escape('\\')
                            .or(users::email.like(pattern.clone()).escape('\\'))
                            .or(users::real_name.like(pattern.clone()).escape('\\'))
                            .or(users::phone.like(pattern.clone()).escape('\\')),
                    );
                    count_query = count_query.filter(
                        users::username
                            .like(pattern.clone())
                            .escape('\\')
                            .or(users::email.like(pattern.clone()).escape('\\'))
                            .or(users::real_name.like(pattern.clone()).escape('\\'))
                            .or(users::phone.like(pattern).escape('\\')),
                    );
                }

                if let Some(is_active) = filter.is_active {
                    query = query.filter(users::is_active.eq(is_active));
                    count_query = count_query.filter(users::is_active.eq(is_active));
                }

                let total: i64 = count_query.count().get_result(&mut conn)?;

                let users: Vec<User> = query
                    .order(users::created_at.desc())
                    .offset(pagination.offset() as i64)
                    .limit(pagination.page_size as i64)
                    .select(User::as_select())
                    .load(&mut conn)?;

                let items: Vec<UserEntity> = users.into_iter().map(UserEntity::from).collect();

                Ok(PagedResult::new(items, total, &pagination))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn username_exists(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query("user_repository.diesel.username_exists", async move {
            let pool = self.pool.clone();
            let username = username.to_string();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_tenant_id = crate::db_types::as_db_uuid(tenant_id);

                let exists: bool = users::table
                    .filter(users::tenant_id.eq(db_tenant_id))
                    .filter(users::username.eq(&username))
                    .filter(users::deleted_at.is_null())
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result(&mut conn)?;

                Ok(exists)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn email_exists(&self, tenant_id: Uuid, email: &str) -> Result<bool, RepositoryError> {
        self.observe_slow_query("user_repository.diesel.email_exists", async move {
            let pool = self.pool.clone();
            let email = email.to_string();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_tenant_id = crate::db_types::as_db_uuid(tenant_id);

                let exists: bool = users::table
                    .filter(users::tenant_id.eq(db_tenant_id))
                    .filter(users::email.eq(&email))
                    .filter(users::deleted_at.is_null())
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result(&mut conn)?;

                Ok(exists)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }
}
