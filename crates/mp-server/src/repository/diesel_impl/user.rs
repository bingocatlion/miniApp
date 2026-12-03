//! PostgreSQL core accounts with explicit tenant predicates.

use async_trait::async_trait;
use chrono::Utc;
use diesel::{
    prelude::*,
    sql_types::{BigInt, Bool, Nullable, Text, Uuid as SqlUuid},
};
use uuid::Uuid;

use super::{like_utils::escape_like_contains_pattern, SystemScope, TenantTx};
use crate::db::DbPool;
use crate::models::{NewUser, UpdateUser, User};
use crate::repository::{
    log_user_repository_slow_operation, user_repository_slow_query_threshold, NewUserEntity,
    PagedResult, Pagination, RepositoryError, UpdateUserEntity, UserEntity, UserFilter,
    UserRepository,
};
use crate::schema::users;

/// PostgreSQL implementation of the core account repository.
pub struct DieselUserRepository {
    pool: DbPool,
}

#[derive(QueryableByName)]
struct UserKey {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
}

/// Resolves exactly one legacy account key before reading or writing tenant data.
fn locate_user(
    conn: &mut PgConnection,
    id: Option<i64>,
    username: Option<&str>,
) -> Result<Option<UserKey>, RepositoryError> {
    TenantTx::run_system(conn, SystemScope::IdentityLookup, |conn| {
        Ok(
            diesel::sql_query("SELECT * FROM mp_identity.locate_legacy_user($1,$2)")
                .bind::<Nullable<BigInt>, _>(id)
                .bind::<Nullable<Text>, _>(username)
                .get_result::<UserKey>(conn)
                .optional()?,
        )
    })
}

/// Loads an active directory entry using its resolved identity and tenant.
fn read_user(conn: &mut PgConnection, key: UserKey) -> Result<Option<UserEntity>, RepositoryError> {
    TenantTx::run(conn, key.tenant_id, |conn| {
        let user = users::table
            .find(key.user_id)
            .filter(users::tenant_id.eq(key.tenant_id))
            .filter(users::deleted_at.is_null())
            .select(User::as_select())
            .first::<User>(conn)
            .optional()?;
        Ok(user.map(UserEntity::from))
    })
}

impl DieselUserRepository {
    /// Creates the repository backed by the identity service connection pool.
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    /// Measures an operation using the established repository latency configuration.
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

    /// Runs one blocking database operation and retains the repository's latency measurement.
    async fn query<T: Send + 'static>(
        &self,
        op_name: &'static str,
        work: impl FnOnce(&mut PgConnection) -> Result<T, RepositoryError> + Send + 'static,
    ) -> Result<T, RepositoryError> {
        let pool = self.pool.clone();
        self.observe_slow_query(op_name, async move {
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                work(&mut conn)
            })
            .await
            .map_err(|error| RepositoryError::Internal(error.to_string()))?
        })
        .await
    }
}

#[async_trait]
impl UserRepository for DieselUserRepository {
    /// Resolves the globally unique ID and reads the resulting tenant row.
    async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
        self.query("user_repository.diesel.find_by_id", move |conn| {
            let Some(key) = locate_user(conn, Some(id), None)? else {
                return Ok(None);
            };
            read_user(conn, key)
        })
        .await
    }

    /// Delegates the verified application and tenant scope to the native IM projection.
    #[cfg(feature = "im")]
    async fn find_platform_im_profile(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        user_id: i64,
    ) -> Result<Option<crate::repository::PlatformImUserProfile>, RepositoryError> {
        use mp_im::protocol::user_profile::postgres::{find_platform_im_profile, ProfileReadError};

        let pool = self.pool.clone();
        self.observe_slow_query(
            "user_repository.diesel.find_platform_im_profile",
            async move {
                find_platform_im_profile(pool, tenant_id, app_id, user_id)
                    .await
                    .map_err(|error| match error {
                        ProfileReadError::Connection(error) => error.into(),
                        ProfileReadError::Database(error) => error.into(),
                        ProfileReadError::Task(error) => {
                            RepositoryError::Internal(error.to_string())
                        }
                    })
            },
        )
        .await
    }

    /// Resolves names only when the legacy global directory identifies a unique tenant and account.
    async fn find_by_username_global(
        &self,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        let username = username.to_owned();
        self.query(
            "user_repository.diesel.find_by_username_global",
            move |conn| {
                let Some(key) = locate_user(conn, None, Some(&username))? else {
                    return Ok(None);
                };
                TenantTx::run(conn, key.tenant_id, |conn| {
                    let user = users::table
                        .find(key.user_id)
                        .filter(users::tenant_id.eq(key.tenant_id))
                        .filter(users::username.eq(username))
                        .filter(users::deleted_at.is_null())
                        .select(User::as_select())
                        .first::<User>(conn)
                        .optional()?;
                    Ok(user.map(UserEntity::from))
                })
            },
        )
        .await
    }

    /// Looks up a username inside its requested tenant.
    async fn find_by_username(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        let username = username.to_owned();
        self.query("user_repository.diesel.find_by_username", move |conn| {
            TenantTx::run(conn, tenant_id, |conn| {
                let user = users::table
                    .filter(users::tenant_id.eq(tenant_id))
                    .filter(users::username.eq(username))
                    .filter(users::deleted_at.is_null())
                    .select(User::as_select())
                    .first::<User>(conn)
                    .optional()?;
                Ok(user.map(UserEntity::from))
            })
        })
        .await
    }

    /// Looks up a verified email inside its requested tenant.
    async fn find_by_email(
        &self,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        let email = email.to_owned();
        self.query("user_repository.diesel.find_by_email", move |conn| {
            TenantTx::run(conn, tenant_id, |conn| {
                let user = users::table
                    .filter(users::tenant_id.eq(tenant_id))
                    .filter(users::email.eq(email))
                    .filter(users::deleted_at.is_null())
                    .select(User::as_select())
                    .first::<User>(conn)
                    .optional()?;
                Ok(user.map(UserEntity::from))
            })
        })
        .await
    }

    /// Inserts an account with the original tenant scope and supplied profile data.
    async fn create(&self, user: NewUserEntity) -> Result<UserEntity, RepositoryError> {
        self.query("user_repository.diesel.create", move |conn| {
            TenantTx::run(conn, user.tenant_id, |conn| {
                let new_user = NewUser {
                    id: user.id,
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
                    .get_result(conn)?;
                Ok(UserEntity::from(created))
            })
        })
        .await
    }

    /// Updates a legacy account inside that account's tenant transaction.
    async fn update(
        &self,
        id: i64,
        update: UpdateUserEntity,
    ) -> Result<UserEntity, RepositoryError> {
        self.query("user_repository.diesel.update", move |conn| {
            let key = locate_user(conn, Some(id), None)?.ok_or(diesel::result::Error::NotFound)?;
            TenantTx::run(conn, key.tenant_id, |conn| {
                let fields = UpdateUser {
                    email: update.email,
                    real_name: update.real_name,
                    avatar: update.avatar,
                    phone: update.phone,
                    is_active: update.is_active,
                    updated_at: Some(Utc::now()),
                };
                let updated: User = diesel::update(
                    users::table
                        .find(id)
                        .filter(users::tenant_id.eq(key.tenant_id)),
                )
                .set(fields)
                .returning(User::as_returning())
                .get_result(conn)?;
                Ok(UserEntity::from(updated))
            })
        })
        .await
    }

    /// Serializes claims to the new name while preserving the legacy global conflict check.
    async fn update_username(
        &self,
        id: i64,
        username: &str,
    ) -> Result<UserEntity, RepositoryError> {
        #[derive(QueryableByName)]
        struct Conflict {
            #[diesel(sql_type = Bool)]
            taken: bool,
        }

        let username = username.trim().to_owned();
        self.query("user_repository.diesel.update_username", move |conn| {
            let key = locate_user(conn, Some(id), None)?
                .ok_or_else(|| RepositoryError::NotFound("User not found".into()))?;
            TenantTx::run(conn, key.tenant_id, |conn| {
                diesel::sql_query(
                    "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1, 77))",
                )
                .bind::<Text, _>(&username)
                .execute(conn)?;
                let taken =
                    diesel::sql_query("SELECT mp_identity.legacy_username_taken($1,$2) AS taken")
                        .bind::<BigInt, _>(id)
                        .bind::<Text, _>(&username)
                        .get_result::<Conflict>(conn)
                        .optional()?;
                let Some(conflict) = taken else {
                    return Err(RepositoryError::NotFound("User not found".into()));
                };
                if conflict.taken {
                    return Err(RepositoryError::AlreadyExists(
                        "Username already exists".into(),
                    ));
                }
                let updated: User = diesel::update(
                    users::table
                        .find(id)
                        .filter(users::tenant_id.eq(key.tenant_id))
                        .filter(users::deleted_at.is_null()),
                )
                .set((
                    users::username.eq(username),
                    users::updated_at.eq(Utc::now()),
                ))
                .returning(User::as_returning())
                .get_result(conn)?;
                Ok(UserEntity::from(updated))
            })
        })
        .await
    }

    /// Soft-deletes just the resolved account and accepts an absent ID idempotently.
    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.query("user_repository.diesel.soft_delete", move |conn| {
            let Some(key) = locate_user(conn, Some(id), None)? else {
                return Ok(());
            };
            TenantTx::run(conn, key.tenant_id, |conn| {
                diesel::update(
                    users::table
                        .find(id)
                        .filter(users::tenant_id.eq(key.tenant_id)),
                )
                .set(users::deleted_at.eq(Some(Utc::now())))
                .execute(conn)?;
                Ok(())
            })
        })
        .await
    }

    /// Runs filtered paging as a tenant query or an explicitly authorized operator read.
    async fn list(
        &self,
        filter: UserFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<UserEntity>, RepositoryError> {
        self.query("user_repository.diesel.list", move |conn| {
            let tenant = filter.tenant_id;
            let read = |conn: &mut PgConnection| list_users(conn, filter, pagination);
            match tenant {
                Some(tenant) => TenantTx::run(conn, tenant, read),
                None => TenantTx::run_system(conn, SystemScope::OpsReadonly, read),
            }
        })
        .await
    }

    /// Checks username availability inside the requested tenant.
    async fn username_exists(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<bool, RepositoryError> {
        let username = username.to_owned();
        self.query("user_repository.diesel.username_exists", move |conn| {
            TenantTx::run(conn, tenant_id, |conn| {
                Ok(users::table
                    .filter(users::tenant_id.eq(tenant_id))
                    .filter(users::username.eq(username))
                    .filter(users::deleted_at.is_null())
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result(conn)?)
            })
        })
        .await
    }

    /// Checks email availability inside the requested tenant.
    async fn email_exists(&self, tenant_id: Uuid, email: &str) -> Result<bool, RepositoryError> {
        let email = email.to_owned();
        self.query("user_repository.diesel.email_exists", move |conn| {
            TenantTx::run(conn, tenant_id, |conn| {
                Ok(users::table
                    .filter(users::tenant_id.eq(tenant_id))
                    .filter(users::email.eq(email))
                    .filter(users::deleted_at.is_null())
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result(conn)?)
            })
        })
        .await
    }
}

/// Runs the search and count with identical filters in the caller's read transaction.
fn list_users(
    conn: &mut PgConnection,
    filter: UserFilter,
    pagination: Pagination,
) -> Result<PagedResult<UserEntity>, RepositoryError> {
    let query = || {
        let mut query = users::table
            .filter(users::deleted_at.is_null())
            .into_boxed();
        if let Some(tenant) = filter.tenant_id {
            query = query.filter(users::tenant_id.eq(tenant));
        }
        if let Some(username) = &filter.username {
            let pattern = format!("%{}%", escape_like_contains_pattern(username));
            query = query.filter(users::username.like(pattern).escape('\\'));
        }
        if let Some(email) = &filter.email {
            let pattern = format!("%{}%", escape_like_contains_pattern(email));
            query = query.filter(users::email.like(pattern).escape('\\'));
        }
        if let Some(search) = &filter.search {
            let pattern = format!("%{}%", escape_like_contains_pattern(search));
            query = query.filter(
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
        }
        query
    };
    let total: i64 = query().count().get_result(conn)?;
    let rows: Vec<User> = query()
        .order(users::created_at.desc())
        .offset(pagination.offset() as i64)
        .limit(pagination.page_size as i64)
        .select(User::as_select())
        .load(conn)?;
    Ok(PagedResult::new(
        rows.into_iter().map(UserEntity::from).collect(),
        total,
        &pagination,
    ))
}
