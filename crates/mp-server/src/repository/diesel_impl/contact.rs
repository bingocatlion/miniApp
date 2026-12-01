//! Diesel Contact Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;

use crate::db::DbPool;
use crate::repository::{
    contact_repository_slow_query_threshold, log_contact_repository_slow_operation,
    ContactRepository, PrivacyRuleEntity, RepositoryError,
};
use crate::schema::{user_blocked_users, user_contacts, user_privacy_rules};

#[cfg(feature = "im")]
use super::tenant_tx::TenantTx;
#[cfg(feature = "im")]
use mp_im::routing::dialog_unread::postgres as unread_store;

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = user_contacts)]
struct NewUserContactRow {
    pub app_id: i64,
    pub owner_user_id: i64,
    pub contact_user_id: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = user_blocked_users)]
struct NewBlockedUserRow {
    pub app_id: i64,
    pub owner_user_id: i64,
    pub blocked_user_id: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = user_privacy_rules)]
struct NewPrivacyRuleRow {
    pub app_id: i64,
    pub owner_user_id: i64,
    pub privacy_key: String,
    pub rule_order: i32,
    pub rule_variant: String,
    pub user_ids_json: Option<String>,
    pub chat_ids_json: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Queryable)]
struct PrivacyRuleRow {
    pub rule_variant: String,
    pub user_ids_json: Option<String>,
    pub chat_ids_json: Option<String>,
}

fn normalize_unique_user_ids(user_id: i64, user_ids: Vec<i64>) -> Vec<i64> {
    let mut unique = user_ids
        .into_iter()
        .filter(|id| *id > 0 && *id != user_id)
        .collect::<Vec<_>>();
    unique.sort_unstable();
    unique.dedup();
    unique
}

fn serialize_ids(ids: &[i64]) -> Result<Option<String>, RepositoryError> {
    if ids.is_empty() {
        return Ok(None);
    }
    serde_json::to_string(ids)
        .map(Some)
        .map_err(|e| RepositoryError::Serialization(e.to_string()))
}

fn deserialize_ids(raw: Option<String>) -> Result<Vec<i64>, RepositoryError> {
    match raw {
        Some(value) => serde_json::from_str::<Vec<i64>>(&value)
            .map_err(|e| RepositoryError::Serialization(e.to_string())),
        None => Ok(vec![]),
    }
}

pub struct DieselContactRepository {
    pool: DbPool,
}

impl DieselContactRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

async fn observe_slow_query<T>(
    op_name: &'static str,
    op: impl std::future::Future<Output = Result<T, RepositoryError>>,
) -> Result<T, RepositoryError> {
    let started_at = std::time::Instant::now();
    let result = op.await;
    log_contact_repository_slow_operation(
        "diesel",
        op_name,
        started_at.elapsed(),
        contact_repository_slow_query_threshold(),
    );
    result
}

#[async_trait]
impl ContactRepository for DieselContactRepository {
    async fn add_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError> {
        observe_slow_query("contact_repository.diesel.add_contacts", async move {
            if user_id <= 0 {
                return Err(RepositoryError::Validation(
                    "user_id must be positive".to_string(),
                ));
            }

            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let unique = normalize_unique_user_ids(user_id, contact_user_ids);

                if unique.is_empty() {
                    return Ok(unique);
                }

                let now = Utc::now();
                let rows = unique
                    .iter()
                    .map(|contact_user_id| NewUserContactRow {
                        app_id: crate::config::get_default_app_id(),
                        owner_user_id: user_id,
                        contact_user_id: *contact_user_id,
                        created_at: now,
                    })
                    .collect::<Vec<_>>();

                #[cfg(feature = "diesel-backend")]
                diesel::insert_into(user_contacts::table)
                    .values(&rows)
                    .on_conflict((
                        user_contacts::app_id,
                        user_contacts::owner_user_id,
                        user_contacts::contact_user_id,
                    ))
                    .do_nothing()
                    .execute(&mut conn)?;
                // S4-C09: importing a contact accepts a pending/declined/removed native relation (host mirrors
                // stay read-only).
                diesel::update(
                    user_contacts::table
                        .filter(user_contacts::app_id.eq(crate::config::get_default_app_id()))
                        .filter(user_contacts::owner_user_id.eq(user_id))
                        .filter(user_contacts::contact_user_id.eq_any(&unique))
                        .filter(user_contacts::source.eq("native"))
                        .filter(user_contacts::state.ne("accepted")),
                )
                .set((
                    user_contacts::state.eq("accepted"),
                    user_contacts::revision.eq(user_contacts::revision + 1),
                    user_contacts::updated_at.eq(now),
                ))
                .execute(&mut conn)?;

                Ok(unique)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn get_contacts(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError> {
        observe_slow_query("contact_repository.diesel.get_contacts", async move {
            if user_id <= 0 {
                return Err(RepositoryError::Validation(
                    "user_id must be positive".to_string(),
                ));
            }

            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let contacts = user_contacts::table
                    .filter(user_contacts::owner_user_id.eq(user_id))
                    .filter(user_contacts::state.eq("accepted"))
                    .select(user_contacts::contact_user_id)
                    .order(user_contacts::contact_user_id.asc())
                    .load::<i64>(&mut conn)?;
                Ok(contacts)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn remove_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError> {
        observe_slow_query("contact_repository.diesel.remove_contacts", async move {
            if user_id <= 0 {
                return Err(RepositoryError::Validation(
                    "user_id must be positive".to_string(),
                ));
            }

            let unique = normalize_unique_user_ids(user_id, contact_user_ids);

            if unique.is_empty() {
                return Ok(());
            }

            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                diesel::delete(
                    user_contacts::table
                        .filter(user_contacts::owner_user_id.eq(user_id))
                        .filter(user_contacts::contact_user_id.eq_any(unique))
                        .filter(user_contacts::source.eq("native")),
                )
                .execute(&mut conn)?;
                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn has_contact(
        &self,
        user_id: i64,
        contact_user_id: i64,
    ) -> Result<bool, RepositoryError> {
        observe_slow_query("contact_repository.diesel.has_contact", async move {
            if user_id <= 0 || contact_user_id <= 0 {
                return Ok(false);
            }

            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let exists = user_contacts::table
                    .filter(user_contacts::owner_user_id.eq(user_id))
                    .filter(user_contacts::contact_user_id.eq(contact_user_id))
                    .filter(user_contacts::state.eq("accepted"))
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result::<bool>(&mut conn)?;
                Ok(exists)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn block_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError> {
        observe_slow_query("contact_repository.diesel.block_users", async move {
            if user_id <= 0 {
                return Err(RepositoryError::Validation(
                    "user_id must be positive".to_string(),
                ));
            }

            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let unique = normalize_unique_user_ids(user_id, blocked_user_ids);

                if unique.is_empty() {
                    return Ok(unique);
                }

                let now = Utc::now();
                let rows = unique
                    .iter()
                    .map(|blocked_user_id| NewBlockedUserRow {
                        app_id: crate::config::get_default_app_id(),
                        owner_user_id: user_id,
                        blocked_user_id: *blocked_user_id,
                        created_at: now,
                    })
                    .collect::<Vec<_>>();

                #[cfg(feature = "diesel-backend")]
                diesel::insert_into(user_blocked_users::table)
                    .values(&rows)
                    .on_conflict((
                        user_blocked_users::app_id,
                        user_blocked_users::owner_user_id,
                        user_blocked_users::blocked_user_id,
                    ))
                    .do_nothing()
                    .execute(&mut conn)?;

                Ok(unique)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn unblock_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError> {
        observe_slow_query("contact_repository.diesel.unblock_users", async move {
            if user_id <= 0 {
                return Err(RepositoryError::Validation(
                    "user_id must be positive".to_string(),
                ));
            }

            let unique = normalize_unique_user_ids(user_id, blocked_user_ids);
            if unique.is_empty() {
                return Ok(());
            }

            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                diesel::delete(
                    user_blocked_users::table
                        .filter(user_blocked_users::owner_user_id.eq(user_id))
                        .filter(user_blocked_users::blocked_user_id.eq_any(unique)),
                )
                .execute(&mut conn)?;
                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn get_blocked_users(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError> {
        observe_slow_query("contact_repository.diesel.get_blocked_users", async move {
            if user_id <= 0 {
                return Err(RepositoryError::Validation(
                    "user_id must be positive".to_string(),
                ));
            }

            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let blocked_users = user_blocked_users::table
                    .filter(user_blocked_users::owner_user_id.eq(user_id))
                    .select(user_blocked_users::blocked_user_id)
                    .order(user_blocked_users::blocked_user_id.asc())
                    .load::<i64>(&mut conn)?;
                Ok(blocked_users)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn is_blocked(
        &self,
        user_id: i64,
        blocked_user_id: i64,
    ) -> Result<bool, RepositoryError> {
        observe_slow_query("contact_repository.diesel.is_blocked", async move {
            if user_id <= 0 || blocked_user_id <= 0 {
                return Ok(false);
            }

            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let exists = user_blocked_users::table
                    .filter(user_blocked_users::owner_user_id.eq(user_id))
                    .filter(user_blocked_users::blocked_user_id.eq(blocked_user_id))
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result::<bool>(&mut conn)?;
                Ok(exists)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn set_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: String,
        rules: Vec<PrivacyRuleEntity>,
    ) -> Result<(), RepositoryError> {
        observe_slow_query("contact_repository.diesel.set_privacy_rules", async move {
            if user_id <= 0 {
                return Err(RepositoryError::Validation(
                    "user_id must be positive".to_string(),
                ));
            }
            let normalized_key = privacy_key.trim().to_ascii_lowercase();
            if normalized_key.is_empty() {
                return Err(RepositoryError::Validation(
                    "privacy_key must not be empty".to_string(),
                ));
            }

            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                conn.transaction::<(), diesel::result::Error, _>(|conn| {
                    diesel::delete(
                        user_privacy_rules::table
                            .filter(user_privacy_rules::owner_user_id.eq(user_id))
                            .filter(user_privacy_rules::privacy_key.eq(&normalized_key)),
                    )
                    .execute(conn)?;

                    if !rules.is_empty() {
                        let now = Utc::now();
                        let mut rows = Vec::with_capacity(rules.len());
                        for (idx, mut rule) in rules.into_iter().enumerate() {
                            rule.user_ids.sort_unstable();
                            rule.user_ids.dedup();
                            rule.chat_ids.sort_unstable();
                            rule.chat_ids.dedup();
                            rows.push(NewPrivacyRuleRow {
                                app_id: crate::config::get_default_app_id(),
                                owner_user_id: user_id,
                                privacy_key: normalized_key.clone(),
                                rule_order: idx as i32,
                                rule_variant: rule.variant,
                                user_ids_json: serialize_ids(&rule.user_ids).map_err(|e| {
                                    diesel::result::Error::SerializationError(Box::new(e))
                                })?,
                                chat_ids_json: serialize_ids(&rule.chat_ids).map_err(|e| {
                                    diesel::result::Error::SerializationError(Box::new(e))
                                })?,
                                created_at: now,
                            });
                        }

                        #[cfg(feature = "diesel-backend")]
                        diesel::insert_into(user_privacy_rules::table)
                            .values(&rows)
                            .execute(conn)?;
                    }

                    Ok(())
                })?;
                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn get_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: &str,
    ) -> Result<Vec<PrivacyRuleEntity>, RepositoryError> {
        observe_slow_query("contact_repository.diesel.get_privacy_rules", async move {
            if user_id <= 0 {
                return Err(RepositoryError::Validation(
                    "user_id must be positive".to_string(),
                ));
            }
            let normalized_key = privacy_key.trim().to_ascii_lowercase();
            if normalized_key.is_empty() {
                return Ok(vec![]);
            }

            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let rows = user_privacy_rules::table
                    .filter(user_privacy_rules::owner_user_id.eq(user_id))
                    .filter(user_privacy_rules::privacy_key.eq(&normalized_key))
                    .order(user_privacy_rules::rule_order.asc())
                    .select((
                        user_privacy_rules::rule_variant,
                        user_privacy_rules::user_ids_json,
                        user_privacy_rules::chat_ids_json,
                    ))
                    .load::<PrivacyRuleRow>(&mut conn)?;

                let mut rules = Vec::with_capacity(rows.len());
                for row in rows {
                    rules.push(PrivacyRuleEntity {
                        variant: row.rule_variant,
                        user_ids: deserialize_ids(row.user_ids_json)?,
                        chat_ids: deserialize_ids(row.chat_ids_json)?,
                    });
                }
                Ok(rules)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    /// Updates one unread mark using the same application and tenant as the RPC.
    #[cfg(feature = "im")]
    async fn set_dialog_unread_mark(
        &self,
        app_id: i64,
        user_id: i64,
        key: &str,
        unread: bool,
    ) -> Result<(), RepositoryError> {
        let pool = self.pool.clone();
        let key = key.to_owned();
        let default_app = app_id == crate::config::get_default_app_id();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_for_app(&mut conn, app_id, |tx, tenant| {
                unread_store::set_mark(tx, tenant, app_id, user_id, &key, unread, default_app)?;
                Ok(())
            })
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    /// Reads the app's marks in a pinned tenant transaction.
    #[cfg(feature = "im")]
    async fn get_dialog_unread_marks(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Vec<String>, RepositoryError> {
        let pool = self.pool.clone();
        let default_app = app_id == crate::config::get_default_app_id();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_for_app(&mut conn, app_id, |tx, tenant| {
                Ok(unread_store::read_marks(
                    tx,
                    tenant,
                    app_id,
                    user_id,
                    default_app,
                )?)
            })
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }
}
