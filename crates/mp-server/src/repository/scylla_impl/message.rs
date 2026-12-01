/*
 * @Description: The world is beautiful because of you, keep moving forward, young man
 * @Author: Lion
 * @version: 1.0.0
 * @Date: 2026-04-17 20:35:34
 * @LastEditors: Lion
 * @LastEditTime: 2026-04-17 20:35:34
 */
//! ScyllaDB Message Repository 原生实现

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use scylla::client::session::Session;
use scylla::serialize::row::SerializeRow;
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

use crate::messaging::offline_handler::OfflineMessage;
use crate::repository::{
    log_message_repository_slow_operation, merge_message_metadata,
    message_content_read_metadata_patch, message_repository_slow_query_threshold,
    HistoryDeleteScope, MessageEntity, MessageRepository, NewMessageEntity, PagedResult,
    Pagination, RepositoryError,
};

type MessageRow = (
    Uuid,
    i64,
    Option<i32>,
    i64,
    String,
    String,
    Option<String>,
    String,
    Option<String>,
    DateTime<Utc>,
);
type ProtocolMessageIndexRow = (Uuid,);
type TargetMessageIndexRow = (Uuid,);
type OfflineRow = (Uuid, i64, String, DateTime<Utc>);

const MESSAGE_SELECT_COLUMNS: &str = "id, app_id, protocol_message_id, sender_id, message_type, target_type, target_id, content, metadata_json, created_at";
const OFFLINE_SELECT_COLUMNS: &str = "id, target_user_id, payload_json, updated_at";

/// Keeps a bounded, application-scoped chronological window of message candidates.
fn retain_recent_app_message(
    recent: &mut BTreeMap<(DateTime<Utc>, Uuid), MessageEntity>,
    app_id: i64,
    limit: usize,
    message: MessageEntity,
) {
    if message.app_id != app_id {
        return;
    }
    recent.insert((message.created_at, message.id), message);
    if recent.len() > limit {
        recent.pop_first();
    }
}

#[cfg(test)]
mod recent_account_tests {
    use super::*;

    #[test]
    fn recent_scylla_account_window_keeps_distinct_scoped_rows_before_limit() {
        let mut recent = BTreeMap::new();
        for (app_id, id) in [(1, 4), (2, 7), (1, 3), (1, 4), (1, 1), (2, 8)] {
            retain_recent_app_message(
                &mut recent,
                1,
                2,
                MessageEntity {
                    id: Uuid::from_u128(id as u128),
                    app_id,
                    protocol_message_id: None,
                    sender_id: 10,
                    message_type: "text".into(),
                    target_type: "user".into(),
                    target_id: Some("10".into()),
                    content: String::new(),
                    metadata: Some(serde_json::json!({"protocol_message_id": id})),
                    created_at: DateTime::<Utc>::from_timestamp(id, 0).unwrap(),
                },
            );
        }
        let ids: Vec<_> = recent
            .into_values()
            .rev()
            .map(|message| (message.app_id, message.id.as_u128()))
            .collect();
        assert_eq!(ids, [(1, 4), (1, 3)]);
    }
}

#[derive(Clone)]
pub struct ScyllaMessageRepository {
    session: Arc<Session>,
}

impl ScyllaMessageRepository {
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
        log_message_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            message_repository_slow_query_threshold(),
        );
        result
    }

    /// Streams one scoped direction into the shared chronological window.
    async fn collect_recent_messages(
        &self,
        query: &str,
        values: impl SerializeRow + Send,
        app_id: i64,
        limit: usize,
        recent: &mut BTreeMap<(DateTime<Utc>, Uuid), MessageEntity>,
    ) -> Result<(), RepositoryError> {
        let mut rows = self
            .session
            .query_iter(query, values)
            .await
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .rows_stream::<MessageRow>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        while let Some(row) = rows
            .try_next()
            .await
            .map_err(|error| RepositoryError::Query(error.to_string()))?
        {
            retain_recent_app_message(recent, app_id, limit, Self::row_to_entity(row)?);
        }
        Ok(())
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS protocol_messages (\
                    id uuid PRIMARY KEY,\
                    app_id bigint,\
                    protocol_message_id int,\
                    sender_id bigint,\
                    message_type text,\
                    target_type text,\
                    target_id text,\
                    content text,\
                    metadata_json text,\
                    created_at timestamp\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS protocol_messages_by_target (\
                    app_id bigint,\
                    target_type text,\
                    target_id text,\
                    created_at timestamp,\
                    id uuid,\
                    PRIMARY KEY ((app_id, target_type, target_id), created_at, id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS protocol_messages_by_protocol_id (\
                    app_id bigint,\
                    protocol_message_id int,\
                    id uuid,\
                    PRIMARY KEY ((app_id, protocol_message_id), id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS protocol_offline_messages (\
                    id uuid PRIMARY KEY,\
                    target_user_id bigint,\
                    payload_json text,\
                    updated_at timestamp\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(())
    }

    fn row_to_entity(row: MessageRow) -> Result<MessageEntity, RepositoryError> {
        let (
            id,
            app_id,
            protocol_message_id,
            sender_id,
            message_type,
            target_type,
            target_id,
            content,
            metadata_json,
            created_at,
        ) = row;
        let metadata = metadata_json
            .map(|raw| serde_json::from_str::<serde_json::Value>(&raw))
            .transpose()
            .map_err(|e| RepositoryError::Serialization(e.to_string()))?;

        Ok(MessageEntity {
            id,
            app_id,
            protocol_message_id,
            sender_id,
            message_type,
            target_type,
            target_id,
            content,
            metadata,
            created_at,
        })
    }

    fn parse_offline(row: OfflineRow) -> Result<OfflineMessage, RepositoryError> {
        let (_id, _target_user_id, payload_json, _updated_at) = row;
        serde_json::from_str::<OfflineMessage>(&payload_json)
            .map_err(|e| RepositoryError::Serialization(e.to_string()))
    }

    fn history_scope_matches(entity: &MessageEntity, scope: &HistoryDeleteScope) -> bool {
        if !entity.target_type.eq_ignore_ascii_case(&scope.target_type) {
            return false;
        }
        if !scope.target_type.eq_ignore_ascii_case("user") {
            return entity.target_id.as_deref() == Some(scope.target_id.as_str());
        }
        let Some(participant_id) = scope.participant_user_id else {
            return false;
        };
        let Ok(peer_id) = scope.target_id.parse::<i64>() else {
            return false;
        };
        (entity.sender_id == participant_id
            && entity.target_id.as_deref() == Some(scope.target_id.as_str()))
            || (entity.sender_id == peer_id
                && entity.target_id.as_deref() == Some(participant_id.to_string().as_str()))
    }
}

#[async_trait]
impl MessageRepository for ScyllaMessageRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<MessageEntity>, RepositoryError> {
        self.observe_slow_query("message_repository.scylladb.find_by_id", async move {
            self.init_schema().await?;

            let query = format!(
                "SELECT {} FROM protocol_messages WHERE id = ?",
                MESSAGE_SELECT_COLUMNS
            );
            let result = self
                .session
                .query_unpaged(query.as_str(), (id,))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            if let Some(row) = rows
                .maybe_first_row::<MessageRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                return Ok(Some(Self::row_to_entity(row)?));
            }
            Ok(None)
        })
        .await
    }

    async fn create(&self, message: NewMessageEntity) -> Result<MessageEntity, RepositoryError> {
        self.observe_slow_query("message_repository.scylladb.create", async move {
        self.init_schema().await?;

        let now = Utc::now();
        let protocol_message_id = message.normalized_protocol_message_id();
        let metadata_json = message
            .metadata
            .as_ref()
            .map(|v| serde_json::to_string(v).unwrap_or_default());

        self.session
            .query_unpaged(
                "INSERT INTO protocol_messages (id, app_id, protocol_message_id, sender_id, message_type, target_type, target_id, content, metadata_json, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (
                    message.id,
                    message.app_id,
                    protocol_message_id,
                    message.sender_id,
                    &message.message_type,
                    &message.target_type,
                    &message.target_id,
                    &message.content,
                    metadata_json,
                    now,
                ),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        if let Some(protocol_message_id) = protocol_message_id {
            self.session
                .query_unpaged(
                    "INSERT INTO protocol_messages_by_protocol_id (app_id, protocol_message_id, id) VALUES (?, ?, ?)",
                    (message.app_id, protocol_message_id, message.id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
        }
        if let Some(target_id) = message.target_id.as_deref() {
            self.session
                .query_unpaged(
                    "INSERT INTO protocol_messages_by_target (app_id, target_type, target_id, created_at, id) VALUES (?, ?, ?, ?, ?)",
                    (message.app_id, &message.target_type, target_id, now, message.id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
        }

        Ok(MessageEntity {
            id: message.id,
            app_id: message.app_id,
            protocol_message_id,
            sender_id: message.sender_id,
            message_type: message.message_type,
            target_type: message.target_type,
            target_id: message.target_id,
            content: message.content,
            metadata: message.metadata,
            created_at: now,
        })
        })
        .await
    }

    async fn find_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<MessageEntity>, RepositoryError> {
        self.observe_slow_query("message_repository.scylladb.find_by_user", async move {
        self.init_schema().await?;

        let target_id = user_id.to_string();
        let query = format!(
            "SELECT {} FROM protocol_messages WHERE sender_id = ? ALLOW FILTERING",
            MESSAGE_SELECT_COLUMNS
        );
        let result = self
            .session
            .query_unpaged(query.as_str(), (user_id,))
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut items = Vec::new();
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        for row in rows
            .rows::<MessageRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            items.push(Self::row_to_entity(row)?);
        }

        let query_target = format!(
            "SELECT {} FROM protocol_messages WHERE target_type = ? AND target_id = ? ALLOW FILTERING",
            MESSAGE_SELECT_COLUMNS
        );
        let result_target = self
            .session
            .query_unpaged(query_target.as_str(), ("user", target_id))
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows_target = result_target
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        for row in rows_target
            .rows::<MessageRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            items.push(Self::row_to_entity(row)?);
        }

        items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
        items.dedup_by(|a, b| a.id == b.id);

        let total = items.len() as i64;
        let page = pagination.page;
        let page_size = pagination.page_size;
        let offset = pagination.offset() as usize;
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
        })
        .await
    }

    /// Reads outgoing and private incoming rows scoped before ranking, including legacy IDs.
    async fn find_recent_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        limit: u32,
    ) -> Result<Option<Vec<MessageEntity>>, RepositoryError> {
        if app_id <= 0 || user_id <= 0 || limit == 0 {
            return Ok(Some(Vec::new()));
        }
        self.observe_slow_query(
            "message_repository.scylladb.find_recent_by_user_for_app",
            async {
                self.init_schema().await?;
                let outgoing = format!(
                    "SELECT {MESSAGE_SELECT_COLUMNS} FROM protocol_messages \
                     WHERE app_id = ? AND sender_id = ? ALLOW FILTERING"
                );
                let incoming = format!(
                    "SELECT {MESSAGE_SELECT_COLUMNS} FROM protocol_messages \
                     WHERE app_id = ? AND target_type = 'user' AND target_id = ? ALLOW FILTERING"
                );
                let mut recent = BTreeMap::new();
                let limit = limit as usize;
                self.collect_recent_messages(
                    &outgoing,
                    (app_id, user_id),
                    app_id,
                    limit,
                    &mut recent,
                )
                .await?;
                self.collect_recent_messages(
                    &incoming,
                    (app_id, user_id.to_string()),
                    app_id,
                    limit,
                    &mut recent,
                )
                .await?;
                Ok(Some(recent.into_values().rev().collect()))
            },
        )
        .await
    }

    async fn find_latest_by_target(
        &self,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        if target_id.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        self.observe_slow_query("message_repository.scylladb.find_latest_by_target", async move {
        self.init_schema().await?;

        let query = format!(
            "SELECT {} FROM protocol_messages WHERE target_type = ? AND target_id = ? ALLOW FILTERING",
            MESSAGE_SELECT_COLUMNS
        );
        let result = self
            .session
            .query_unpaged(query.as_str(), (target_type, target_id))
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let mut items = Vec::new();
        for row in rows
            .rows::<MessageRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            items.push(Self::row_to_entity(row)?);
        }

        items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
        items.truncate(limit as usize);
        Ok(items)
        })
        .await
    }

    async fn find_latest_by_target_for_app(
        &self,
        app_id: i64,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        if target_id.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        self.observe_slow_query(
            "message_repository.scylladb.find_latest_by_target_for_app",
            async move {
                self.init_schema().await?;

                let query = format!(
                    "SELECT {} FROM protocol_messages WHERE app_id = ? AND target_type = ? AND target_id = ? ALLOW FILTERING",
                    MESSAGE_SELECT_COLUMNS
                );
                let result = self
                    .session
                    .query_unpaged(query.as_str(), (app_id, target_type, target_id))
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                let rows = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let mut items = Vec::new();
                for row in rows
                    .rows::<MessageRow>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                {
                    let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                    items.push(Self::row_to_entity(row)?);
                }

                items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
                items.truncate(limit as usize);
                Ok(items)
            },
        )
        .await
    }

    /// Filters each private direction before applying the chronological limit.
    async fn read_recent_private_dialog(
        &self,
        _tenant_id: Uuid,
        app_id: i64,
        caller_id: i64,
        peer_id: i64,
        limit: u32,
    ) -> Result<Option<Vec<MessageEntity>>, RepositoryError> {
        if app_id <= 0 || caller_id <= 0 || peer_id <= 0 || limit == 0 {
            return Ok(Some(Vec::new()));
        }
        self.observe_slow_query(
            "message_repository.scylladb.read_recent_private_dialog",
            async move {
                self.init_schema().await?;
                let query = format!(
                    "SELECT {MESSAGE_SELECT_COLUMNS} FROM protocol_messages \
                     WHERE app_id = ? AND target_type = 'user' AND target_id = ? AND sender_id = ? \
                     ALLOW FILTERING"
                );
                let limit = limit.min(1200) as usize;
                let mut recent = BTreeMap::new();
                let pairs = [(caller_id, peer_id), (peer_id, caller_id)];
                for (sender, recipient) in
                    pairs
                        .into_iter()
                        .take(if caller_id == peer_id { 1 } else { 2 })
                {
                    self.collect_recent_messages(
                        &query,
                        (app_id, recipient.to_string(), sender),
                        app_id,
                        limit,
                        &mut recent,
                    )
                    .await?;
                }
                Ok(Some(recent.into_values().rev().collect()))
            },
        )
        .await
    }

    async fn mark_as_read(&self, _message_id: Uuid, _user_id: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("message_repository.scylladb.mark_as_read", async { Ok(()) })
            .await
    }

    async fn find_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        if protocol_message_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.observe_slow_query(
            "message_repository.scylladb.find_by_protocol_message_ids",
            async move {
        self.init_schema().await?;
        let mut items = Vec::new();
        for protocol_message_id in protocol_message_ids {
            let result = self
                .session
                .query_unpaged(
                    "SELECT id FROM protocol_messages_by_protocol_id WHERE app_id = ? AND protocol_message_id = ?",
                    (app_id, *protocol_message_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            for row in rows
                .rows::<ProtocolMessageIndexRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let (storage_id,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                if let Some(message) = self.find_by_id(storage_id).await? {
                    items.push(message);
                }
            }
        }
        items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
        Ok(items)
            },
        )
        .await
    }

    async fn delete_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<usize, RepositoryError> {
        if protocol_message_ids.is_empty() {
            return Ok(0);
        }
        self.observe_slow_query(
            "message_repository.scylladb.delete_by_protocol_message_ids",
            async move {
        self.init_schema().await?;
        let mut storage_ids = Vec::new();
        for protocol_message_id in protocol_message_ids {
            let result = self
                .session
                .query_unpaged(
                    "SELECT id FROM protocol_messages_by_protocol_id WHERE app_id = ? AND protocol_message_id = ?",
                    (app_id, *protocol_message_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            for row in rows
                .rows::<ProtocolMessageIndexRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let (storage_id,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                if let Some(entity) = self.find_by_id(storage_id).await? {
                    storage_ids.push((*protocol_message_id, entity));
                }
            }
        }
        let mut deleted = 0usize;
        for (protocol_message_id, entity) in storage_ids {
            self.session
                .query_unpaged("DELETE FROM protocol_messages WHERE id = ?", (entity.id,))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            self.session
                .query_unpaged(
                    "DELETE FROM protocol_messages_by_protocol_id WHERE app_id = ? AND protocol_message_id = ? AND id = ?",
                    (app_id, protocol_message_id, entity.id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            if let Some(target_id) = entity.target_id.as_deref() {
                self.session
                    .query_unpaged(
                        "DELETE FROM protocol_messages_by_target WHERE app_id = ? AND target_type = ? AND target_id = ? AND created_at = ? AND id = ?",
                        (entity.app_id, &entity.target_type, target_id, entity.created_at, entity.id),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
            }
            deleted += 1;
        }
        Ok(deleted)
            },
        )
        .await
    }

    /// Claims each scoped row once before removing its lookup indexes.
    async fn delete_selected_messages(
        &self,
        app_id: i64,
        storage_ids: &[Uuid],
    ) -> Result<Vec<Uuid>, RepositoryError> {
        use scylla::value::{CqlValue, Row};

        self.init_schema().await?;
        let mut removed = Vec::new();
        for &id in storage_ids {
            let Some(entity) = self
                .find_by_id(id)
                .await?
                .filter(|message| message.app_id == app_id)
            else {
                continue;
            };
            let result = self
                .session
                .query_unpaged(
                    "DELETE FROM protocol_messages WHERE id = ? IF app_id = ?",
                    (id, app_id),
                )
                .await
                .map_err(|error| RepositoryError::Query(error.to_string()))?;
            let row = result
                .into_rows_result()
                .map_err(|error| RepositoryError::Query(error.to_string()))?
                .maybe_first_row::<Row>()
                .map_err(|error| RepositoryError::Query(error.to_string()))?;
            match row.as_ref().and_then(|row| row.columns.first()) {
                Some(Some(CqlValue::Boolean(false))) => continue,
                Some(Some(CqlValue::Boolean(true))) => removed.push(id),
                _ => {
                    return Err(RepositoryError::Query(
                        "selected message deletion did not return [applied]".into(),
                    ))
                }
            }
            if let Some(protocol_id) = entity.protocol_message_id {
                self.session.query_unpaged(
                    "DELETE FROM protocol_messages_by_protocol_id WHERE app_id = ? AND protocol_message_id = ? AND id = ?",
                    (app_id, protocol_id, id),
                ).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
            }
            if let Some(target_id) = entity.target_id {
                self.session.query_unpaged(
                    "DELETE FROM protocol_messages_by_target WHERE app_id = ? AND target_type = ? AND target_id = ? AND created_at = ? AND id = ?",
                    (app_id, entity.target_type, target_id, entity.created_at, id),
                ).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
            }
        }
        Ok(removed)
    }

    async fn delete_history(
        &self,
        scope: HistoryDeleteScope,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        self.observe_slow_query("message_repository.scylladb.delete_history", async move {
            self.init_schema().await?;
            let mut deleted = Vec::new();
            let mut target_ids = vec![scope.target_id.clone()];
            if scope.target_type.eq_ignore_ascii_case("user") {
                target_ids.push(scope.participant_user_id.expect("validated participant id").to_string());
            }
            for index_target_id in target_ids {
                let result = self.session.query_unpaged(
                    "SELECT id FROM protocol_messages_by_target WHERE app_id = ? AND target_type = ? AND target_id = ?",
                    (scope.app_id, &scope.target_type, &index_target_id),
                ).await.map_err(|e| RepositoryError::Query(e.to_string()))?;
                let rows = result.into_rows_result().map_err(|e| RepositoryError::Query(e.to_string()))?;
                for row in rows.rows::<TargetMessageIndexRow>().map_err(|e| RepositoryError::Query(e.to_string()))? {
                    let (storage_id,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                    let Some(entity) = self.find_by_id(storage_id).await? else { continue; };
                    if entity.app_id != scope.app_id
                        || !Self::history_scope_matches(&entity, &scope)
                        || scope.sender_id.is_some_and(|sender_id| entity.sender_id != sender_id)
                        || entity.protocol_message_id.is_none_or(|id| id > scope.max_protocol_message_id)
                        || scope.min_timestamp.is_some_and(|min| entity.created_at.timestamp() < min)
                        || scope.max_timestamp.is_some_and(|max| entity.created_at.timestamp() > max)
                    { continue; }
                self.session
                    .query_unpaged("DELETE FROM protocol_messages WHERE id = ?", (entity.id,))
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                if let Some(protocol_message_id) = entity.protocol_message_id {
                    self.session
                        .query_unpaged(
                            "DELETE FROM protocol_messages_by_protocol_id WHERE app_id = ? AND protocol_message_id = ? AND id = ?",
                            (entity.app_id, protocol_message_id, entity.id),
                        )
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;
                }
                self.session
                    .query_unpaged(
                        "DELETE FROM protocol_messages_by_target WHERE app_id = ? AND target_type = ? AND target_id = ? AND created_at = ? AND id = ?",
                        (entity.app_id, &entity.target_type, &scope.target_id, entity.created_at, entity.id),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                deleted.push(entity);
                }
            }
            deleted.sort_by(|left, right| right.created_at.cmp(&left.created_at).then(right.id.cmp(&left.id)));
            Ok(deleted)
        })
        .await
    }

    async fn merge_metadata_by_protocol_message_id(
        &self,
        app_id: i64,
        protocol_message_id: i32,
        metadata_patch: serde_json::Value,
    ) -> Result<usize, RepositoryError> {
        if protocol_message_id <= 0 {
            return Ok(0);
        }
        self.observe_slow_query(
            "message_repository.scylladb.merge_metadata_by_protocol_message_id",
            async move {
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT id FROM protocol_messages_by_protocol_id WHERE app_id = ? AND protocol_message_id = ?",
                (app_id, protocol_message_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let mut updated = 0usize;
        for row in rows
            .rows::<ProtocolMessageIndexRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let (storage_id,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            let Some(message) = self.find_by_id(storage_id).await? else {
                continue;
            };
            let metadata = merge_message_metadata(message.metadata, metadata_patch.clone())
                .map_err(RepositoryError::Validation)?;
            let metadata_json = serde_json::to_string(&metadata)
                .map_err(|e| RepositoryError::Serialization(e.to_string()))?;
            self.session
                .query_unpaged(
                    "UPDATE protocol_messages SET metadata_json = ? WHERE id = ?",
                    (metadata_json, storage_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            updated += 1;
        }
        Ok(updated)
            },
        )
        .await
    }

    async fn mark_contents_read_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
        user_id: i64,
        read_at: i64,
    ) -> Result<usize, RepositoryError> {
        self.observe_slow_query(
            "message_repository.scylladb.mark_contents_read_by_protocol_message_ids",
            async move {
                let mut updated = 0usize;
                for protocol_message_id in protocol_message_ids.iter().copied().filter(|id| *id > 0)
                {
                    updated += self
                        .merge_metadata_by_protocol_message_id(
                            app_id,
                            protocol_message_id,
                            message_content_read_metadata_patch(user_id, read_at),
                        )
                        .await?;
                }
                Ok(updated)
            },
        )
        .await
    }

    async fn store_offline_message(&self, message: &OfflineMessage) -> Result<(), RepositoryError> {
        self.observe_slow_query("message_repository.scylladb.store_offline_message", async move {
        self.init_schema().await?;
        let payload_json = serde_json::to_string(message)
            .map_err(|e| RepositoryError::Serialization(e.to_string()))?;
        self.session
            .query_unpaged(
                "INSERT INTO protocol_offline_messages (id, target_user_id, payload_json, updated_at) VALUES (?, ?, ?, ?)",
                (message.id, message.target_user_id, payload_json, Utc::now()),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
        })
        .await
    }

    async fn update_offline_message(
        &self,
        message: &OfflineMessage,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "message_repository.scylladb.update_offline_message",
            async move { self.store_offline_message(message).await },
        )
        .await
    }

    async fn delete_offline_message(&self, message_id: Uuid) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "message_repository.scylladb.delete_offline_message",
            async move {
                self.init_schema().await?;
                self.session
                    .query_unpaged(
                        "DELETE FROM protocol_offline_messages WHERE id = ?",
                        (message_id,),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                Ok(())
            },
        )
        .await
    }

    async fn load_all_offline_messages(&self) -> Result<Vec<OfflineMessage>, RepositoryError> {
        self.observe_slow_query(
            "message_repository.scylladb.load_all_offline_messages",
            async move {
                self.init_schema().await?;

                let query = format!(
                    "SELECT {} FROM protocol_offline_messages",
                    OFFLINE_SELECT_COLUMNS
                );
                let result = self
                    .session
                    .query_unpaged(query.as_str(), &[])
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                let mut items = Vec::new();
                for row in rows
                    .rows::<OfflineRow>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                {
                    let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                    items.push(Self::parse_offline(row)?);
                }
                Ok(items)
            },
        )
        .await
    }

    async fn load_user_offline_messages(
        &self,
        user_id: i64,
    ) -> Result<Vec<OfflineMessage>, RepositoryError> {
        self.observe_slow_query(
            "message_repository.scylladb.load_user_offline_messages",
            async move {
                self.init_schema().await?;

                let query = format!(
            "SELECT {} FROM protocol_offline_messages WHERE target_user_id = ? ALLOW FILTERING",
            OFFLINE_SELECT_COLUMNS
        );
                let result = self
                    .session
                    .query_unpaged(query.as_str(), (user_id,))
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                let mut items = Vec::new();
                for row in rows
                    .rows::<OfflineRow>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                {
                    let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                    items.push(Self::parse_offline(row)?);
                }
                Ok(items)
            },
        )
        .await
    }
}
