#![allow(dead_code)]

//! Diesel Message Repository 实现

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use uuid::Uuid;

use crate::db::DbPool;
use crate::messaging::offline_handler::OfflineMessage;
use crate::repository::diesel_impl::tenant_tx::TenantTx;
use crate::repository::{
    log_message_repository_slow_operation, merge_message_metadata,
    message_content_read_metadata_patch, message_repository_slow_query_threshold,
    EnvelopeHistoryPage, EnvelopeHistoryQuery, HistoryDeleteScope, MessageEntity,
    MessageRepository, NewMessageEntity, PagedResult, Pagination, PrivateHistoryQuery,
    RepositoryError,
};
use crate::schema::{domain_outbox, im_send_dedup, protocol_messages, protocol_offline_messages};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Queryable)]
struct ProtocolMessageRow {
    id: Uuid,
    message_type: String,
    target_type: String,
    target_id: Option<String>,
    content: String,
    metadata: Option<serde_json::Value>,
    protocol_message_id: Option<i32>,
    created_at: DateTime<Utc>,
    app_id: i64,
    sender_protocol_user_id: i64,
    // AB extension columns (S4-C02/C05), read positionally in schema.rs order.
    tenant_id: Uuid,
    client_message_id: String,
    sender_kind: String,
    bot_identity_ref: Option<String>,
    content_hash: Vec<u8>,
    content_state: String,
    revision: i32,
    edited_at: Option<DateTime<Utc>>,
    member_revision: i64,
    route_epoch: i32,
    is_test: bool,
    causation_ref: Option<String>,
    root_trigger_ref: Option<String>,
    hop_count: i16,
    origin_run_ref: Option<Uuid>,
    intent: String,
    deletion_generation: i64,
    tombstoned_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = protocol_messages)]
struct NewProtocolMessageRow {
    id: Uuid,
    app_id: i64,
    message_type: String,
    target_type: String,
    target_id: Option<String>,
    content: String,
    metadata: Option<serde_json::Value>,
    protocol_message_id: Option<i32>,
    sender_protocol_user_id: i64,
    tenant_id: Uuid,
    client_message_id: String,
    content_hash: Vec<u8>,
}

/// A validated message ready for [`DieselMessageRepository::accept_in_tx`] (built by `prepare`).
#[derive(Debug, Clone)]
pub(crate) struct PreparedMessage(NewProtocolMessageRow);

impl PreparedMessage {
    /// Message uuid (`msg_uid`) this send will get if it is not a retry.
    pub(crate) fn id(&self) -> Uuid {
        self.0.id
    }

    /// Sender protocol user id.
    pub(crate) fn sender(&self) -> i64 {
        self.0.sender_protocol_user_id
    }

    /// Client idempotency key (`client_message_id`).
    pub(crate) fn client_message_id(&self) -> &str {
        &self.0.client_message_id
    }

    /// SHA-256 of the content.
    pub(crate) fn content_hash(&self) -> &[u8] {
        &self.0.content_hash
    }

    /// Sets the protocol message id once it is allocated (inside the transaction).
    pub(crate) fn set_protocol_message_id(&mut self, protocol_message_id: i32) {
        self.0.protocol_message_id = Some(protocol_message_id);
        if let Some(metadata) = self
            .0
            .metadata
            .as_mut()
            .and_then(serde_json::Value::as_object_mut)
        {
            metadata.insert(
                "protocol_message_id".to_string(),
                serde_json::json!(protocol_message_id),
            );
        }
    }
}

/// The earlier send of an idempotency key (`im_send_dedup` row).
#[derive(Debug, Clone)]
pub(crate) struct PriorSend {
    pub(crate) msg_uid: Uuid,
    pub(crate) content_hash: Vec<u8>,
    pub(crate) protocol_message_id: i32,
    pub(crate) accepted_at: DateTime<Utc>,
}

/// One row of the send idempotency registry `ab_im.im_send_dedup` (S4-C05).
#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = im_send_dedup)]
struct SendDedupRow {
    app_id: i64,
    sender_protocol_user_id: i64,
    client_message_id: String,
    content_hash: Vec<u8>,
    msg_uid: Uuid,
    target_type: String,
    target_id: String,
    protocol_message_id: i32,
}

/// IM domain event written in the same transaction as the message (ADR-0006, S4-C16).
#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = domain_outbox)]
struct NewDomainOutboxRow {
    event_type: String,
    aggregate_ref: String,
    ordering_key: String,
    tenant_id: Option<Uuid>,
    payload: serde_json::Value,
}

#[derive(Debug, Clone, Queryable)]
struct ProtocolOfflineMessageRow {
    id: Uuid,
    payload: serde_json::Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    app_id: i64,
    target_protocol_user_id: i64,
    tenant_id: Uuid,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = protocol_offline_messages)]
struct NewProtocolOfflineMessageRow {
    id: Uuid,
    app_id: i64,
    target_protocol_user_id: i64,
    payload: serde_json::Value,
    updated_at: DateTime<Utc>,
}

pub struct DieselMessageRepository {
    pool: DbPool,
}

/// Selects the requested projection within one private dialog.
enum PrivateDialogPage {
    Recent,
    History,
    Replies(i32),
    Discussion(i32),
}

impl DieselMessageRepository {
    /// Selects live outgoing and private incoming records in a mapped account scope.
    fn live_account_messages(
        tenant: Uuid,
        app: i64,
        user: i64,
    ) -> protocol_messages::BoxedQuery<'static, diesel::pg::Pg> {
        use protocol_messages::dsl as messages;

        messages::protocol_messages
            .filter(messages::tenant_id.eq(tenant))
            .filter(messages::app_id.eq(app))
            .filter(messages::content_state.eq("live"))
            .filter(
                messages::sender_protocol_user_id
                    .eq(user)
                    .or(messages::target_type
                        .eq("user")
                        .and(messages::target_id.eq(Some(user.to_string())))),
            )
            .into_boxed()
    }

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
        log_message_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            message_repository_slow_query_threshold(),
        );
        result
    }

    fn metadata_i64(metadata: Option<&serde_json::Value>, key: &str) -> Option<i64> {
        metadata.and_then(|raw| raw.get(key)).and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_u64().map(|v| v as i64))
                .or_else(|| value.as_str().and_then(|v| v.parse::<i64>().ok()))
        })
    }

    fn protocol_sender_id_from_metadata(metadata: Option<&serde_json::Value>) -> Option<i64> {
        Self::metadata_i64(metadata, "protocol_sender_id").filter(|value| *value > 0)
    }

    fn protocol_message_id_from_metadata(metadata: Option<&serde_json::Value>) -> Option<i32> {
        Self::metadata_i64(metadata, "protocol_message_id").and_then(|value| {
            i32::try_from(value)
                .ok()
                .filter(|protocol_message_id| *protocol_message_id > 0)
        })
    }

    fn user_target_protocol_id_from_metadata(metadata: Option<&serde_json::Value>) -> Option<i64> {
        Self::metadata_i64(metadata, "protocol_peer_id").filter(|value| *value > 0)
    }

    fn normalize_user_target_id(
        target_id: Option<String>,
        metadata: Option<&serde_json::Value>,
    ) -> Result<Option<String>, RepositoryError> {
        if let Some(protocol_user_id) = target_id
            .as_deref()
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|value| *value > 0)
        {
            return Ok(Some(protocol_user_id.to_string()));
        }

        if let Some(protocol_user_id) = Self::user_target_protocol_id_from_metadata(metadata) {
            return Ok(Some(protocol_user_id.to_string()));
        }

        Err(RepositoryError::Validation(
            "Missing or invalid user target_id(protocol_user_id)".to_string(),
        ))
    }

    fn to_entity(row: ProtocolMessageRow) -> MessageEntity {
        let sender_id = Self::metadata_i64(row.metadata.as_ref(), "protocol_sender_id")
            .filter(|value| *value > 0)
            .or_else(|| (row.sender_protocol_user_id > 0).then_some(row.sender_protocol_user_id))
            .unwrap_or(0);

        MessageEntity {
            id: row.id,
            app_id: row.app_id,
            sender_id,
            message_type: row.message_type,
            target_type: row.target_type,
            target_id: row.target_id,
            content: row.content,
            metadata: row.metadata,
            protocol_message_id: row.protocol_message_id,
            created_at: row.created_at,
        }
    }

    /// Validates and normalizes a new message into the row that [`Self::accept_in_tx`] inserts: sender and user
    /// target protocol ids, the client idempotency key and the content hash. Writes nothing.
    pub(crate) fn prepare(message: NewMessageEntity) -> Result<PreparedMessage, RepositoryError> {
        let created_id = message.id;
        let metadata_ref = message.metadata.as_ref();
        let protocol_message_id = message.normalized_protocol_message_id();

        let sender_protocol_user_id = Self::protocol_sender_id_from_metadata(metadata_ref)
            .or((message.sender_id > 0).then_some(message.sender_id))
            .ok_or_else(|| {
                RepositoryError::Validation(format!(
                    "Missing protocol_user_id for sender {}",
                    message.sender_id
                ))
            })?;

        let normalized_target_id = if message.target_type.eq_ignore_ascii_case("user") {
            Self::normalize_user_target_id(message.target_id, metadata_ref)?
        } else {
            message.target_id
        };

        let client_message_id = Self::client_message_id(metadata_ref, created_id)?;
        let content_hash = Sha256::digest(message.content.as_bytes()).to_vec();
        let new_row = NewProtocolMessageRow {
            id: created_id,
            app_id: message.app_id,
            message_type: message.message_type,
            target_type: message.target_type,
            target_id: normalized_target_id,
            content: message.content,
            metadata: message.metadata,
            protocol_message_id,
            sender_protocol_user_id,
            tenant_id: Uuid::nil(),
            client_message_id,
            content_hash,
        };
        Ok(PreparedMessage(new_row))
    }

    /// The earlier send registered under `(app, sender, client_message_id)`, if any (read inside the caller's
    /// transaction; AB-H-24).
    pub(crate) fn find_send_dedup(
        conn: &mut PgConnection,
        app_id: i64,
        sender_protocol_user_id: i64,
        client_message_id: &str,
    ) -> Result<Option<PriorSend>, RepositoryError> {
        let row = im_send_dedup::table
            .filter(im_send_dedup::app_id.eq(app_id))
            .filter(im_send_dedup::sender_protocol_user_id.eq(sender_protocol_user_id))
            .filter(im_send_dedup::client_message_id.eq(client_message_id))
            .select((
                im_send_dedup::msg_uid,
                im_send_dedup::content_hash,
                im_send_dedup::protocol_message_id,
                im_send_dedup::accepted_at,
            ))
            .first::<(Uuid, Vec<u8>, i32, DateTime<Utc>)>(conn)
            .optional()?;
        tracing::debug!(
            app_id,
            sender_protocol_user_id,
            found = row.is_some(),
            "send dedup lookup"
        );
        Ok(row.map(
            |(msg_uid, content_hash, protocol_message_id, accepted_at)| PriorSend {
                msg_uid,
                content_hash,
                protocol_message_id,
                accepted_at,
            },
        ))
    }

    /// Accepts a prepared message inside the caller's tenant transaction (see `create_in_tx`). Returns the
    /// stored message; on an idempotent retry that is the earlier message, whose id differs from the prepared one.
    pub(crate) fn accept_in_tx(
        conn: &mut PgConnection,
        prepared: PreparedMessage,
        tenant_id: Uuid,
    ) -> Result<MessageEntity, RepositoryError> {
        Self::create_in_tx(
            conn,
            NewProtocolMessageRow {
                tenant_id,
                ..prepared.0
            },
        )
    }

    /// Client idempotency key of a send (S4-C05): metadata `client_message_id` (string) or the protocol
    /// `random_id` (non-zero integer); messages without one use their own msg_uid, so they never collide.
    fn client_message_id(
        metadata: Option<&serde_json::Value>,
        id: Uuid,
    ) -> Result<String, RepositoryError> {
        let explicit = metadata
            .and_then(|raw| raw.get("client_message_id"))
            .and_then(|v| v.as_str().map(str::to_string));
        let random_id = Self::metadata_i64(metadata, "random_id")
            .filter(|v| *v != 0)
            .map(|v| v.to_string());
        let key = explicit.or(random_id).unwrap_or_else(|| id.to_string());
        if key.is_empty() || key.chars().count() > 64 {
            return Err(RepositoryError::Validation(
                "client_message_id must be 1..64 characters".to_string(),
            ));
        }
        Ok(key)
    }

    /// Accepts one message inside the caller's TenantTx: send dedup registry, message row and the
    /// `im.message.accepted` domain event commit together (S4-C05/C16).
    ///
    /// The same (app, sender, client_message_id) with the same content hash returns the first message
    /// (idempotent retry); a different hash, or a protocol message id already used in the target, is
    /// `REQUEST_CONFLICT` (RepositoryError::AlreadyExists).
    fn create_in_tx(
        conn: &mut PgConnection,
        row: NewProtocolMessageRow,
    ) -> Result<MessageEntity, RepositoryError> {
        if let (Some(protocol_message_id), Some(target_id)) =
            (row.protocol_message_id, row.target_id.clone())
        {
            let dedup = SendDedupRow {
                app_id: row.app_id,
                sender_protocol_user_id: row.sender_protocol_user_id,
                client_message_id: row.client_message_id.clone(),
                content_hash: row.content_hash.clone(),
                msg_uid: row.id,
                target_type: row.target_type.clone(),
                target_id,
                protocol_message_id,
            };
            let inserted = diesel::insert_into(im_send_dedup::table)
                .values(&dedup)
                .on_conflict_do_nothing()
                .execute(conn)?;
            if inserted == 0 {
                let existing = im_send_dedup::table
                    .filter(im_send_dedup::app_id.eq(row.app_id))
                    .filter(im_send_dedup::sender_protocol_user_id.eq(row.sender_protocol_user_id))
                    .filter(im_send_dedup::client_message_id.eq(&row.client_message_id))
                    .select((im_send_dedup::msg_uid, im_send_dedup::content_hash))
                    .first::<(Uuid, Vec<u8>)>(conn)
                    .optional()?;
                return match existing {
                    Some((prior_uid, prior_hash)) if prior_hash == row.content_hash => {
                        tracing::debug!(app_id = row.app_id, msg_uid = %prior_uid, "send dedup: idempotent retry");
                        let first = protocol_messages::table
                            .find(prior_uid)
                            .first::<ProtocolMessageRow>(conn)?;
                        Ok(Self::to_entity(first))
                    }
                    _ => {
                        tracing::info!(app_id = row.app_id, "send dedup: REQUEST_CONFLICT");
                        Err(RepositoryError::AlreadyExists(
                            "REQUEST_CONFLICT: client_message_id or protocol_message_id already used with different content".to_string(),
                        ))
                    }
                };
            }
        }
        let event = NewDomainOutboxRow {
            event_type: "im.message.accepted".to_string(),
            aggregate_ref: row.id.to_string(),
            ordering_key: format!(
                "{}:{}:{}",
                row.app_id,
                row.target_type,
                row.target_id.clone().unwrap_or_default()
            ),
            tenant_id: Some(row.tenant_id),
            payload: serde_json::json!({
                "msg_uid": row.id,
                "app_id": row.app_id,
                "target_type": row.target_type,
                "target_id": row.target_id,
                "protocol_message_id": row.protocol_message_id,
                "sender_protocol_user_id": row.sender_protocol_user_id,
            }),
        };
        let created = diesel::insert_into(protocol_messages::table)
            .values(row)
            .get_result::<ProtocolMessageRow>(conn)?;
        diesel::insert_into(domain_outbox::table)
            .values(event)
            .execute(conn)?;
        Ok(Self::to_entity(created))
    }

    /// Applies the tenant, app, participants and live-content predicates for private reads.
    async fn read_private_page(
        &self,
        query: PrivateHistoryQuery,
        selection: PrivateDialogPage,
        operation: &'static str,
    ) -> Result<Option<Vec<MessageEntity>>, RepositoryError> {
        self.observe_slow_query(operation, async {
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                use diesel::dsl::{exists, select, sql};
                use diesel::sql_types::{Bool, Text};
                use protocol_messages::dsl as messages;

                let mut conn = pool.get()?;
                TenantTx::run(&mut conn, query.tenant_id, |tx| {
                    let dialog = || {
                        messages::protocol_messages
                            .filter(messages::tenant_id.eq(query.tenant_id))
                            .filter(messages::app_id.eq(query.app_id))
                            .filter(messages::target_type.eq("user"))
                            .filter(messages::content_state.eq("live"))
                            .filter(
                                messages::sender_protocol_user_id
                                    .eq(query.caller_id)
                                    .and(messages::target_id.eq(Some(query.peer_id.to_string())))
                                    .or(messages::sender_protocol_user_id.eq(query.peer_id).and(
                                        messages::target_id.eq(Some(query.caller_id.to_string())),
                                    )),
                            )
                    };
                    if matches!(selection, PrivateDialogPage::Recent) {
                        let rows = dialog()
                            .order((messages::created_at.desc(), messages::id.desc()))
                            .limit(i64::from(query.limit.min(1200)))
                            .load::<ProtocolMessageRow>(tx)?;
                        return Ok(Some(rows.into_iter().map(Self::to_entity).collect()));
                    }
                    let mut page = dialog()
                        .filter(messages::protocol_message_id.gt(query.after_id.max(0)))
                        .into_boxed();
                    if let Some(before_id) = query.before_id {
                        page = page.filter(messages::protocol_message_id.lt(before_id));
                    }
                    if let PrivateDialogPage::Replies(parent) | PrivateDialogPage::Discussion(parent) = selection {
                        let include_parent = matches!(selection, PrivateDialogPage::Discussion(_));
                        // Match legacy integer strings without casting malformed JSON.
                        let matches_reply = || {
                            sql::<Bool>(
                                "EXISTS (SELECT 1 FROM unnest(ARRAY[metadata->>'reply_to_msg_id', \
                                 metadata->>'reply_to_message_id', metadata#>>'{reply_to,msg_id}']) \
                                 AS reply(parent) WHERE reply.parent ~ ",
                            )
                            .bind::<Text, _>(format!("^[+]?0*{parent}$"))
                            .sql(")")
                        };
                        // The compatibility path resolves older IDs from metadata or storage UUIDs.
                        let mut unindexed = dialog()
                            .filter(messages::protocol_message_id.is_null().or(messages::protocol_message_id.le(0)))
                            .into_boxed();
                        if !include_parent {
                            unindexed = unindexed.filter(matches_reply());
                        }
                        if select(exists(unindexed)).get_result::<bool>(tx)? {
                            return Ok(None);
                        }
                        page = if include_parent {
                            page.filter(messages::protocol_message_id.eq(parent).or(matches_reply()))
                        } else {
                            page.filter(matches_reply())
                        };
                    }
                    let rows = page
                        .order((
                            messages::protocol_message_id.desc(),
                            messages::created_at.desc(),
                            messages::id.desc(),
                        ))
                        .offset(i64::from(query.skip))
                        .limit(i64::from(query.limit.min(100)))
                        .load::<ProtocolMessageRow>(tx)?;
                    Ok(Some(rows.into_iter().map(Self::to_entity).collect()))
                })
            })
            .await
            .map_err(|error| RepositoryError::Internal(error.to_string()))?
        })
        .await
    }

    fn parse_offline(row: ProtocolOfflineMessageRow) -> Result<OfflineMessage, RepositoryError> {
        let _ = row.created_at;
        let _ = row.updated_at;
        let mut offline = serde_json::from_value::<OfflineMessage>(row.payload)
            .map_err(|e| RepositoryError::Serialization(e.to_string()))?;
        offline.id = row.id;
        offline.target_user_id = row.target_protocol_user_id;
        offline
            .metadata
            .insert("storage_app_id".to_string(), row.app_id.to_string());
        Ok(offline)
    }
}

#[async_trait]
impl MessageRepository for DieselMessageRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<MessageEntity>, RepositoryError> {
        self.observe_slow_query("message_repository.diesel.find_by_id", async move {
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let row = protocol_messages::table
                    .find(crate::db_types::as_db_uuid(id))
                    .first::<ProtocolMessageRow>(&mut conn)
                    .optional()?;
                Ok(row.map(Self::to_entity))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    #[cfg(feature = "diesel-backend")]
    fn transactional_pool(&self) -> Option<crate::db::DbPool> {
        Some(self.pool.clone())
    }

    async fn create(&self, message: NewMessageEntity) -> Result<MessageEntity, RepositoryError> {
        self.observe_slow_query("message_repository.diesel.create", async move {
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let prepared = Self::prepare(message)?;
                let app_id = prepared.0.app_id;
                TenantTx::run_for_app(&mut conn, app_id, |c, tenant_id| {
                    Self::accept_in_tx(c, prepared, tenant_id)
                })
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn find_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<MessageEntity>, RepositoryError> {
        self.observe_slow_query("message_repository.diesel.find_by_user", async move {
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let app_id = crate::config::get_default_app_id();
                let page = pagination.page.max(1);
                let page_size = pagination.page_size.max(1);
                let offset = ((page - 1) * page_size) as i64;
                if user_id <= 0 {
                    return Ok(PagedResult {
                        items: Vec::new(),
                        total: 0,
                        page,
                        page_size,
                    });
                }
                let protocol_target_user_id = user_id.to_string();

                let total: i64 = protocol_messages::table
                    .filter(protocol_messages::app_id.eq(app_id))
                    .filter(protocol_messages::sender_protocol_user_id.eq(user_id).or(
                        protocol_messages::target_type.eq("user").and(
                            protocol_messages::target_id.eq(Some(protocol_target_user_id.clone())),
                        ),
                    ))
                    .count()
                    .get_result(&mut conn)?;

                let rows =
                    protocol_messages::table
                        .filter(protocol_messages::app_id.eq(app_id))
                        .filter(protocol_messages::sender_protocol_user_id.eq(user_id).or(
                            protocol_messages::target_type.eq("user").and(
                                protocol_messages::target_id.eq(Some(protocol_target_user_id)),
                            ),
                        ))
                        .order(protocol_messages::created_at.desc())
                        .offset(offset)
                        .limit(page_size as i64)
                        .load::<ProtocolMessageRow>(&mut conn)?;

                Ok(PagedResult {
                    items: rows.into_iter().map(Self::to_entity).collect(),
                    total,
                    page,
                    page_size,
                })
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    /// Reads the connected application's recent account rows before applying the limit.
    async fn find_recent_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        limit: u32,
    ) -> Result<Option<Vec<MessageEntity>>, RepositoryError> {
        if user_id <= 0 || limit == 0 {
            return Ok(Some(Vec::new()));
        }
        self.observe_slow_query(
            "message_repository.diesel.find_recent_by_user_for_app",
            async {
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    TenantTx::run_for_app(&mut conn, app_id, |tx, tenant_id| {
                        let page = Self::live_account_messages(tenant_id, app_id, user_id)
                            .order((
                                protocol_messages::created_at.desc(),
                                protocol_messages::id.desc(),
                            ))
                            .limit(i64::from(limit))
                            .load::<ProtocolMessageRow>(tx)?;
                        Ok(Some(page.into_iter().map(Self::to_entity).collect()))
                    })
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    /// Reads the native app-scoped DM feed used to reconstruct pre-existing conversations.
    async fn find_private_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<Option<PagedResult<MessageEntity>>, RepositoryError> {
        self.observe_slow_query(
            "message_repository.diesel.find_private_by_user_for_app",
            async {
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    use protocol_messages::dsl as messages;

                    let mut conn = pool.get()?;
                    TenantTx::run_for_app(&mut conn, app_id, |tx, tenant_id| {
                        let rows = || {
                            Self::live_account_messages(tenant_id, app_id, user_id)
                                .filter(messages::target_type.eq("user"))
                        };
                        let total = rows().count().get_result(tx)?;
                        let page = rows()
                            .order((messages::created_at.desc(), messages::id.desc()))
                            .offset(i64::from(pagination.offset()))
                            .limit(i64::from(pagination.page_size))
                            .load::<ProtocolMessageRow>(tx)?;
                        Ok(Some(PagedResult::new(
                            page.into_iter().map(Self::to_entity).collect(),
                            total,
                            &pagination,
                        )))
                    })
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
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
        self.observe_slow_query(
            "message_repository.diesel.find_latest_by_target",
            async move {
                let pool = self.pool.clone();
                let target_type = target_type.to_string();
                let target_id = target_id.to_string();
                tokio::task::spawn_blocking(move || {
                    let normalized_target_id = if target_type.eq_ignore_ascii_case("user") {
                        target_id
                            .parse::<i64>()
                            .ok()
                            .filter(|value| *value > 0)
                            .map(|value| value.to_string())
                    } else {
                        Some(target_id)
                    };

                    let Some(normalized_target_id) = normalized_target_id else {
                        return Ok(Vec::new());
                    };

                    let mut conn = pool.get()?;
                    let rows = protocol_messages::table
                        .filter(
                            protocol_messages::target_type
                                .eq(target_type)
                                .and(protocol_messages::target_id.eq(Some(normalized_target_id))),
                        )
                        .order(protocol_messages::created_at.desc())
                        .limit(limit as i64)
                        .load::<ProtocolMessageRow>(&mut conn)?;
                    Ok(rows.into_iter().map(Self::to_entity).collect::<Vec<_>>())
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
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
            "message_repository.diesel.find_latest_by_target_for_app",
            async move {
                let pool = self.pool.clone();
                let target_type = target_type.to_string();
                let target_id = target_id.to_string();
                tokio::task::spawn_blocking(move || {
                    let normalized_target_id = if target_type.eq_ignore_ascii_case("user") {
                        target_id
                            .parse::<i64>()
                            .ok()
                            .filter(|value| *value > 0)
                            .map(|value| value.to_string())
                    } else {
                        Some(target_id)
                    };

                    let Some(normalized_target_id) = normalized_target_id else {
                        return Ok(Vec::new());
                    };

                    let mut conn = pool.get()?;
                    TenantTx::run_for_app(&mut conn, app_id, |tx, tenant_id| {
                        let rows = protocol_messages::table
                            .filter(protocol_messages::tenant_id.eq(tenant_id))
                            .filter(protocol_messages::app_id.eq(app_id))
                            .filter(protocol_messages::target_type.eq(target_type))
                            .filter(protocol_messages::target_id.eq(Some(normalized_target_id)))
                            .filter(protocol_messages::content_state.eq("live"))
                            .order(protocol_messages::created_at.desc())
                            .limit(i64::from(limit))
                            .load::<ProtocolMessageRow>(tx)?;
                        Ok(rows.into_iter().map(Self::to_entity).collect())
                    })
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    /// Applies native page bounds to the two private message directions.
    async fn read_private_history(
        &self,
        query: PrivateHistoryQuery,
    ) -> Result<Option<Vec<MessageEntity>>, RepositoryError> {
        self.read_private_page(
            query,
            PrivateDialogPage::History,
            "message_repository.diesel.read_private_history",
        )
        .await
    }

    /// Applies the parent filter within the same authorized dialog before paging.
    async fn read_private_replies(
        &self,
        query: PrivateHistoryQuery,
        parent_id: i32,
    ) -> Result<Option<Vec<MessageEntity>>, RepositoryError> {
        if parent_id <= 0 {
            return Ok(Some(Vec::new()));
        }
        self.read_private_page(
            query,
            PrivateDialogPage::Replies(parent_id),
            "message_repository.diesel.read_private_replies",
        )
        .await
    }

    /// Selects the parent and direct replies from the same authorized private dialog.
    async fn read_private_discussion(
        &self,
        query: PrivateHistoryQuery,
        parent_id: i32,
    ) -> Result<Option<Vec<MessageEntity>>, RepositoryError> {
        self.read_private_page(
            query,
            PrivateDialogPage::Discussion(parent_id),
            "message_repository.diesel.read_private_discussion",
        )
        .await
    }

    /// Applies the chronological limit after scoping both DM directions, including legacy IDs.
    async fn read_recent_private_dialog(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        caller_id: i64,
        peer_id: i64,
        limit: u32,
    ) -> Result<Option<Vec<MessageEntity>>, RepositoryError> {
        self.read_private_page(
            PrivateHistoryQuery {
                tenant_id,
                app_id,
                caller_id,
                peer_id,
                before_id: None,
                after_id: 0,
                skip: 0,
                limit,
            },
            PrivateDialogPage::Recent,
            "message_repository.diesel.read_recent_private_dialog",
        )
        .await
    }

    /// Reads a canonical page within the authenticated host and participant scope.
    async fn read_envelope_history(
        &self,
        query: EnvelopeHistoryQuery,
    ) -> Result<Option<EnvelopeHistoryPage>, RepositoryError> {
        self.observe_slow_query("message_repository.diesel.read_envelope_history", async {
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                Ok(Some(mp_im::envelope::history::read_page(
                    &mut conn, &query,
                )?))
            })
            .await
            .map_err(|error| RepositoryError::Internal(error.to_string()))?
        })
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
            "message_repository.diesel.find_by_protocol_message_ids",
            async move {
                let pool = self.pool.clone();
                let ids = protocol_message_ids.to_vec();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    TenantTx::run_for_app(&mut conn, app_id, |conn, tenant_id| {
                        let rows = protocol_messages::table
                            .filter(protocol_messages::tenant_id.eq(tenant_id))
                            .filter(protocol_messages::app_id.eq(app_id))
                            .filter(protocol_messages::protocol_message_id.eq_any(ids))
                            .order(protocol_messages::created_at.desc())
                            .load::<ProtocolMessageRow>(conn)?;
                        Ok(rows.into_iter().map(Self::to_entity).collect())
                    })
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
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
            "message_repository.diesel.delete_by_protocol_message_ids",
            async move {
                let pool = self.pool.clone();
                let ids = protocol_message_ids.to_vec();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    TenantTx::run_for_app(&mut conn, app_id, |conn, tenant_id| {
                        Ok(diesel::delete(
                            protocol_messages::table
                                .filter(protocol_messages::tenant_id.eq(tenant_id))
                                .filter(protocol_messages::app_id.eq(app_id))
                                .filter(protocol_messages::protocol_message_id.eq_any(ids)),
                        )
                        .execute(conn)?)
                    })
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    /// Deletes the authorized UUIDs in one application transaction and returns the actual result.
    async fn delete_selected_messages(
        &self,
        app_id: i64,
        storage_ids: &[Uuid],
    ) -> Result<Vec<Uuid>, RepositoryError> {
        if storage_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.observe_slow_query(
            "message_repository.diesel.delete_selected_messages",
            async move {
                let pool = self.pool.clone();
                let ids = storage_ids.to_vec();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    TenantTx::run_for_app(&mut conn, app_id, |conn, tenant_id| {
                        Ok(diesel::delete(
                            protocol_messages::table
                                .filter(protocol_messages::tenant_id.eq(tenant_id))
                                .filter(protocol_messages::app_id.eq(app_id))
                                .filter(protocol_messages::id.eq_any(ids)),
                        )
                        .returning(protocol_messages::id)
                        .get_results(conn)?)
                    })
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn delete_history(
        &self,
        scope: HistoryDeleteScope,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        self.observe_slow_query("message_repository.diesel.delete_history", async move {
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let min_created_at = scope
                    .min_timestamp
                    .map(|timestamp| {
                        DateTime::<Utc>::from_timestamp(timestamp, 0).ok_or_else(|| {
                            RepositoryError::Validation(
                                "invalid history minimum timestamp".to_string(),
                            )
                        })
                    })
                    .transpose()?;
                let max_created_at = scope
                    .max_timestamp
                    .map(|timestamp| {
                        DateTime::<Utc>::from_timestamp(timestamp, 0).ok_or_else(|| {
                            RepositoryError::Validation(
                                "invalid history maximum timestamp".to_string(),
                            )
                        })
                    })
                    .transpose()?;
                let mut conn = pool.get()?;
                TenantTx::run_for_app(&mut conn, scope.app_id, |conn, tenant_id| {
                    let private_peer_id = scope
                        .target_type
                        .eq_ignore_ascii_case("user")
                        .then(|| scope.target_id.parse::<i64>())
                        .transpose()
                        .map_err(|_| {
                            RepositoryError::Validation(
                                "invalid private history peer id".to_string(),
                            )
                        })?;
                    let mut query = protocol_messages::table
                        .filter(protocol_messages::tenant_id.eq(tenant_id))
                        .filter(protocol_messages::app_id.eq(scope.app_id))
                        .filter(protocol_messages::target_type.eq(&scope.target_type))
                        .filter(
                            protocol_messages::protocol_message_id
                                .le(scope.max_protocol_message_id),
                        )
                        .into_boxed();
                    if let Some(peer_id) = private_peer_id {
                        let participant_id =
                            scope.participant_user_id.expect("validated participant id");
                        query = query.filter(
                            protocol_messages::sender_protocol_user_id
                                .eq(participant_id)
                                .and(protocol_messages::target_id.eq(Some(peer_id.to_string())))
                                .or(protocol_messages::sender_protocol_user_id.eq(peer_id).and(
                                    protocol_messages::target_id
                                        .eq(Some(participant_id.to_string())),
                                )),
                        );
                    } else {
                        query =
                            query.filter(protocol_messages::target_id.eq(Some(&scope.target_id)));
                    }
                    if let Some(min_created_at) = min_created_at {
                        query = query.filter(
                            protocol_messages::created_at
                                .ge(crate::db_types::as_db_time(min_created_at)),
                        );
                    }
                    if let Some(max_created_at) = max_created_at {
                        query = query.filter(
                            protocol_messages::created_at
                                .le(crate::db_types::as_db_time(max_created_at)),
                        );
                    }
                    if let Some(sender_id) = scope.sender_id {
                        query =
                            query.filter(protocol_messages::sender_protocol_user_id.eq(sender_id));
                    }
                    let rows = query
                        .order(protocol_messages::created_at.desc())
                        .load::<ProtocolMessageRow>(conn)?;
                    if rows.is_empty() {
                        return Ok(Vec::new());
                    }
                    let ids = rows
                        .iter()
                        .map(|row| crate::db_types::as_db_uuid(row.id))
                        .collect::<Vec<_>>();
                    diesel::delete(
                        protocol_messages::table
                            .filter(protocol_messages::tenant_id.eq(tenant_id))
                            .filter(protocol_messages::app_id.eq(scope.app_id))
                            .filter(protocol_messages::id.eq_any(ids)),
                    )
                    .execute(conn)?;
                    Ok(rows.into_iter().map(Self::to_entity).collect())
                })
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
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
            "message_repository.diesel.merge_metadata_by_protocol_message_id",
            async move {
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    TenantTx::run_for_app(&mut conn, app_id, |conn, tenant_id| {
                        let target = protocol_messages::table
                            .filter(protocol_messages::tenant_id.eq(tenant_id))
                            .filter(protocol_messages::app_id.eq(app_id));
                        let rows = target
                            .filter(protocol_messages::protocol_message_id.eq(protocol_message_id))
                            .order(protocol_messages::id.asc())
                            .for_update()
                            .load::<ProtocolMessageRow>(conn)?;
                        let mut updated = 0usize;
                        for row in rows {
                            let metadata =
                                merge_message_metadata(row.metadata, metadata_patch.clone())
                                    .map_err(RepositoryError::Validation)?;
                            updated += diesel::update(target.filter(
                                protocol_messages::id.eq(crate::db_types::as_db_uuid(row.id)),
                            ))
                            .set(protocol_messages::metadata.eq(metadata))
                            .execute(conn)?;
                        }
                        Ok(updated)
                    })
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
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
            "message_repository.diesel.mark_contents_read_by_protocol_message_ids",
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

    async fn mark_as_read(&self, _message_id: Uuid, _user_id: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("message_repository.diesel.mark_as_read", async { Ok(()) })
            .await
    }

    async fn store_offline_message(&self, message: &OfflineMessage) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "message_repository.diesel.store_offline_message",
            async move {
                let pool = self.pool.clone();
                let message = message.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let app_id = crate::config::get_default_app_id();
                    let payload = serde_json::to_value(&message)
                        .map_err(|e| RepositoryError::Serialization(e.to_string()))?;
                    let now = Utc::now();
                    let target_protocol_user_id = message.target_user_id;
                    if target_protocol_user_id <= 0 {
                        return Err(RepositoryError::Validation(
                            "Missing protocol_user_id for offline target".to_string(),
                        ));
                    }
                    let row = NewProtocolOfflineMessageRow {
                        app_id,
                        id: message.id,
                        target_protocol_user_id,
                        payload,
                        updated_at: now,
                    };
                    let affected = diesel::update(
                        protocol_offline_messages::table
                            .find(crate::db_types::as_db_uuid(message.id)),
                    )
                    .set((
                        protocol_offline_messages::target_protocol_user_id
                            .eq(row.target_protocol_user_id),
                        protocol_offline_messages::payload.eq(&row.payload),
                        protocol_offline_messages::updated_at
                            .eq(crate::db_types::as_db_time(row.updated_at)),
                    ))
                    .execute(&mut conn)?;
                    if affected == 0 {
                        diesel::insert_into(protocol_offline_messages::table)
                            .values(row)
                            .execute(&mut conn)?;
                    }
                    Ok(())
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn update_offline_message(
        &self,
        message: &OfflineMessage,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "message_repository.diesel.update_offline_message",
            async move { self.store_offline_message(message).await },
        )
        .await
    }

    async fn delete_offline_message(&self, message_id: Uuid) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "message_repository.diesel.delete_offline_message",
            async move {
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    diesel::delete(
                        protocol_offline_messages::table
                            .find(crate::db_types::as_db_uuid(message_id)),
                    )
                    .execute(&mut conn)?;
                    Ok(())
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn load_all_offline_messages(&self) -> Result<Vec<OfflineMessage>, RepositoryError> {
        self.observe_slow_query(
            "message_repository.diesel.load_all_offline_messages",
            async move {
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let rows = protocol_offline_messages::table
                        .order(protocol_offline_messages::updated_at.asc())
                        .load::<ProtocolOfflineMessageRow>(&mut conn)?;
                    let mut messages = Vec::with_capacity(rows.len());
                    for row in rows {
                        messages.push(Self::parse_offline(row)?);
                    }
                    Ok(messages)
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn load_user_offline_messages(
        &self,
        user_id: i64,
    ) -> Result<Vec<OfflineMessage>, RepositoryError> {
        self.observe_slow_query(
            "message_repository.diesel.load_user_offline_messages",
            async move {
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    if user_id <= 0 {
                        return Ok(Vec::new());
                    }
                    let mut conn = pool.get()?;
                    let app_id = crate::config::get_default_app_id();

                    let rows = protocol_offline_messages::table
                        .filter(protocol_offline_messages::app_id.eq(app_id))
                        .filter(protocol_offline_messages::target_protocol_user_id.eq(user_id))
                        .order(protocol_offline_messages::updated_at.asc())
                        .load::<ProtocolOfflineMessageRow>(&mut conn)?;

                    let mut messages = Vec::with_capacity(rows.len());
                    for row in rows {
                        messages.push(Self::parse_offline(row)?);
                    }
                    Ok(messages)
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }
}
