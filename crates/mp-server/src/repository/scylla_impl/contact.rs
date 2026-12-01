/*
 * @Description: The world is beautiful because of you, keep moving forward, young man
 * @Author: Lion
 * @version: 1.0.0
 * @Date: 2026-04-17 20:53:56
 * @LastEditors: Lion
 * @LastEditTime: 2026-04-17 20:53:56
 */
//! ScyllaDB Contact Repository 原生实现

use async_trait::async_trait;
use chrono::Utc;
#[cfg(feature = "im")]
use mp_im::routing::dialog_unread::{merge_legacy_marks, DIALOG_UNREAD_MARKS_KEY};
use scylla::client::session::Session;
use std::sync::Arc;

use crate::repository::{
    contact_repository_slow_query_threshold, log_contact_repository_slow_operation,
    ContactRepository, PrivacyRuleEntity, RepositoryError,
};

type ContactRow = (i64,);
type BlockedRow = (i64,);
type PrivacyRuleRow = (i32, String, Option<String>, Option<String>);

#[derive(Clone)]
pub struct ScyllaContactRepository {
    session: Arc<Session>,
    #[cfg(feature = "im")]
    unread_marks_ready: Arc<tokio::sync::OnceCell<()>>,
}

impl ScyllaContactRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self {
            session,
            #[cfg(feature = "im")]
            unread_marks_ready: Arc::new(tokio::sync::OnceCell::new()),
        }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS user_contacts (\
                    app_id bigint,\
                    owner_user_id bigint,\
                    contact_user_id bigint,\
                    created_at timestamp,\
                    PRIMARY KEY ((app_id, owner_user_id), contact_user_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS user_blocked_users (\
                    app_id bigint,\
                    owner_user_id bigint,\
                    blocked_user_id bigint,\
                    created_at timestamp,\
                    PRIMARY KEY ((app_id, owner_user_id), blocked_user_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS user_privacy_rules (\
                    app_id bigint,\
                    owner_user_id bigint,\
                    privacy_key text,\
                    rule_order int,\
                    rule_variant text,\
                    user_ids_json text,\
                    chat_ids_json text,\
                    created_at timestamp,\
                    PRIMARY KEY ((app_id, owner_user_id, privacy_key), rule_order)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(())
    }

    /// Ensures the native mark table exists for both newly initialized and upgraded keyspaces.
    #[cfg(feature = "im")]
    async fn init_dialog_unread_marks(&self) -> Result<(), RepositoryError> {
        self.unread_marks_ready
            .get_or_try_init(|| async {
                self.init_schema().await?;
                self.session
                    .query_unpaged(
                        "CREATE TABLE IF NOT EXISTS dialog_unread_marks (
                            app_id bigint, owner_user_id bigint, mark_key text, unread boolean,
                            PRIMARY KEY ((app_id, owner_user_id), mark_key)
                        )",
                        &[],
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                Ok::<(), RepositoryError>(())
            })
            .await?;
        Ok(())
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
}

async fn observe_slow_query<T>(
    op_name: &'static str,
    op: impl std::future::Future<Output = Result<T, RepositoryError>>,
) -> Result<T, RepositoryError> {
    let started_at = std::time::Instant::now();
    let result = op.await;
    log_contact_repository_slow_operation(
        "scylladb",
        op_name,
        started_at.elapsed(),
        contact_repository_slow_query_threshold(),
    );
    result
}

#[async_trait]
impl ContactRepository for ScyllaContactRepository {
    async fn add_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError> {
        observe_slow_query("contact_repository.scylladb.add_contacts", async move {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }
        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();

        let unique = Self::normalize_unique_user_ids(user_id, contact_user_ids);
        if unique.is_empty() {
            return Ok(unique);
        }

        for contact_user_id in &unique {
            self.session
                .query_unpaged(
                    "INSERT INTO user_contacts (app_id, owner_user_id, contact_user_id, created_at) VALUES (?, ?, ?, ?)",
                    (app_id, user_id, *contact_user_id, Utc::now()),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
        }

        Ok(unique)

        })
        .await
    }

    async fn get_contacts(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError> {
        observe_slow_query("contact_repository.scylladb.get_contacts", async move {
            if user_id <= 0 {
                return Err(RepositoryError::Validation(
                    "user_id must be positive".to_string(),
                ));
            }
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();

            let result = self
            .session
            .query_unpaged(
                "SELECT contact_user_id FROM user_contacts WHERE app_id = ? AND owner_user_id = ?",
                (app_id, user_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let mut contacts = Vec::new();
            for row in rows
                .rows::<ContactRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let (contact_user_id,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                contacts.push(contact_user_id);
            }
            contacts.sort_unstable();
            contacts.dedup();
            Ok(contacts)
        })
        .await
    }

    async fn remove_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError> {
        observe_slow_query("contact_repository.scylladb.remove_contacts", async move {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }
        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();

        let unique = Self::normalize_unique_user_ids(user_id, contact_user_ids);
        for contact_user_id in unique {
            self.session
                .query_unpaged(
                    "DELETE FROM user_contacts WHERE app_id = ? AND owner_user_id = ? AND contact_user_id = ?",
                    (app_id, user_id, contact_user_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
        }
        Ok(())

        })
        .await
    }

    async fn has_contact(
        &self,
        user_id: i64,
        contact_user_id: i64,
    ) -> Result<bool, RepositoryError> {
        observe_slow_query("contact_repository.scylladb.has_contact", async move {
        if user_id <= 0 || contact_user_id <= 0 {
            return Ok(false);
        }
        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();

        let result = self
            .session
            .query_unpaged(
                "SELECT contact_user_id FROM user_contacts WHERE app_id = ? AND owner_user_id = ? AND contact_user_id = ?",
                (app_id, user_id, contact_user_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(rows
            .maybe_first_row::<ContactRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .is_some())

        })
        .await
    }

    async fn block_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError> {
        observe_slow_query("contact_repository.scylladb.block_users", async move {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }
        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();

        let unique = Self::normalize_unique_user_ids(user_id, blocked_user_ids);
        if unique.is_empty() {
            return Ok(unique);
        }

        for blocked_user_id in &unique {
            self.session
                .query_unpaged(
                    "INSERT INTO user_blocked_users (app_id, owner_user_id, blocked_user_id, created_at) VALUES (?, ?, ?, ?)",
                    (app_id, user_id, *blocked_user_id, Utc::now()),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
        }
        Ok(unique)

        })
        .await
    }

    async fn unblock_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError> {
        observe_slow_query("contact_repository.scylladb.unblock_users", async move {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }
        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();

        let unique = Self::normalize_unique_user_ids(user_id, blocked_user_ids);
        for blocked_user_id in unique {
            self.session
                .query_unpaged(
                    "DELETE FROM user_blocked_users WHERE app_id = ? AND owner_user_id = ? AND blocked_user_id = ?",
                    (app_id, user_id, blocked_user_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
        }
        Ok(())

        })
        .await
    }

    async fn get_blocked_users(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError> {
        observe_slow_query("contact_repository.scylladb.get_blocked_users", async move {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }
        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();

        let result = self
            .session
            .query_unpaged(
                "SELECT blocked_user_id FROM user_blocked_users WHERE app_id = ? AND owner_user_id = ?",
                (app_id, user_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut blocked = Vec::new();
        for row in rows
            .rows::<BlockedRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let (blocked_user_id,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            blocked.push(blocked_user_id);
        }
        blocked.sort_unstable();
        blocked.dedup();
        Ok(blocked)

        })
        .await
    }

    async fn is_blocked(
        &self,
        user_id: i64,
        blocked_user_id: i64,
    ) -> Result<bool, RepositoryError> {
        observe_slow_query("contact_repository.scylladb.is_blocked", async move {
        if user_id <= 0 || blocked_user_id <= 0 {
            return Ok(false);
        }
        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();

        let result = self
            .session
            .query_unpaged(
                "SELECT blocked_user_id FROM user_blocked_users WHERE app_id = ? AND owner_user_id = ? AND blocked_user_id = ?",
                (app_id, user_id, blocked_user_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(rows
            .maybe_first_row::<BlockedRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .is_some())

        })
        .await
    }

    async fn set_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: String,
        rules: Vec<PrivacyRuleEntity>,
    ) -> Result<(), RepositoryError> {
        observe_slow_query("contact_repository.scylladb.set_privacy_rules", async move {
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
        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();

        let existing = self
            .session
            .query_unpaged(
                "SELECT rule_order, rule_variant, user_ids_json, chat_ids_json FROM user_privacy_rules WHERE app_id = ? AND owner_user_id = ? AND privacy_key = ?",
                (app_id, user_id, &normalized_key),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let existing_rows = existing
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        for row in existing_rows
            .rows::<PrivacyRuleRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let (rule_order, _, _, _) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            self.session
                .query_unpaged(
                    "DELETE FROM user_privacy_rules WHERE app_id = ? AND owner_user_id = ? AND privacy_key = ? AND rule_order = ?",
                    (app_id, user_id, &normalized_key, rule_order),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
        }

        for (idx, mut rule) in rules.into_iter().enumerate() {
            rule.user_ids.sort_unstable();
            rule.user_ids.dedup();
            rule.chat_ids.sort_unstable();
            rule.chat_ids.dedup();

            self.session
                .query_unpaged(
                    "INSERT INTO user_privacy_rules (app_id, owner_user_id, privacy_key, rule_order, rule_variant, user_ids_json, chat_ids_json, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        app_id,
                        user_id,
                        &normalized_key,
                        idx as i32,
                        &rule.variant,
                        Self::serialize_ids(&rule.user_ids)?,
                        Self::serialize_ids(&rule.chat_ids)?,
                        Utc::now(),
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
        }

        Ok(())

        })
        .await
    }

    async fn get_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: &str,
    ) -> Result<Vec<PrivacyRuleEntity>, RepositoryError> {
        observe_slow_query("contact_repository.scylladb.get_privacy_rules", async move {
        if user_id <= 0 {
            return Err(RepositoryError::Validation(
                "user_id must be positive".to_string(),
            ));
        }
        let normalized_key = privacy_key.trim().to_ascii_lowercase();
        if normalized_key.is_empty() {
            return Ok(vec![]);
        }
        self.init_schema().await?;
        let app_id = crate::config::get_default_app_id();

        let result = self
            .session
            .query_unpaged(
                "SELECT rule_order, rule_variant, user_ids_json, chat_ids_json FROM user_privacy_rules WHERE app_id = ? AND owner_user_id = ? AND privacy_key = ?",
                (app_id, user_id, &normalized_key),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut indexed_rules = Vec::new();
        for row in rows
            .rows::<PrivacyRuleRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let (rule_order, rule_variant, user_ids_json, chat_ids_json) =
                row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            indexed_rules.push((
                rule_order,
                PrivacyRuleEntity {
                    variant: rule_variant,
                    user_ids: Self::deserialize_ids(user_ids_json)?,
                    chat_ids: Self::deserialize_ids(chat_ids_json)?,
                },
            ));
        }
        indexed_rules.sort_by_key(|(order, _)| *order);
        Ok(indexed_rules.into_iter().map(|(_, rule)| rule).collect())

        })
        .await
    }

    /// Changes one native mark atomically, with a tombstone for legacy-app clears.
    #[cfg(feature = "im")]
    async fn set_dialog_unread_mark(
        &self,
        app_id: i64,
        user_id: i64,
        key: &str,
        unread: bool,
    ) -> Result<(), RepositoryError> {
        self.init_dialog_unread_marks().await?;
        let result = if unread || app_id == crate::config::get_default_app_id() {
            self.session
                .query_unpaged(
                    "INSERT INTO dialog_unread_marks (app_id, owner_user_id, mark_key, unread)
                     VALUES (?, ?, ?, ?)",
                    (app_id, user_id, key, unread),
                )
                .await
        } else {
            self.session
                .query_unpaged(
                    "DELETE FROM dialog_unread_marks WHERE app_id = ? AND owner_user_id = ? AND mark_key = ?",
                    (app_id, user_id, key),
                )
                .await
        };
        result.map_err(|error| RepositoryError::Query(error.to_string()))?;
        Ok(())
    }

    /// Loads exactly one application's native mark partition and optional default-app legacy rows.
    #[cfg(feature = "im")]
    async fn get_dialog_unread_marks(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Vec<String>, RepositoryError> {
        self.init_dialog_unread_marks().await?;
        let mut legacy = Vec::new();
        if app_id == crate::config::get_default_app_id() {
            let rows = self
                .session
                .query_unpaged(
                    "SELECT rule_variant FROM user_privacy_rules
                     WHERE app_id = ? AND owner_user_id = ? AND privacy_key = ?",
                    (app_id, user_id, DIALOG_UNREAD_MARKS_KEY),
                )
                .await
                .map_err(|error| RepositoryError::Query(error.to_string()))?
                .into_rows_result()
                .map_err(|error| RepositoryError::Query(error.to_string()))?;
            for row in rows
                .rows::<(String,)>()
                .map_err(|error| RepositoryError::Query(error.to_string()))?
            {
                legacy.push(
                    row.map_err(|error| RepositoryError::Query(error.to_string()))?
                        .0,
                );
            }
        }
        let rows = self.session
            .query_unpaged(
                "SELECT mark_key, unread FROM dialog_unread_marks WHERE app_id = ? AND owner_user_id = ?",
                (app_id, user_id),
            )
            .await
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        let current = rows
            .rows::<(String, bool)>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        Ok(merge_legacy_marks(legacy, current).into_iter().collect())
    }
}
