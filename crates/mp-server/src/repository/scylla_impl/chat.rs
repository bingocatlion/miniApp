//! ScyllaDB Chat and ChatParticipant repositories (native implementation)

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use std::sync::Arc;

use crate::repository::chat_channel_entities::{
    ChatEntity, ChatParticipantEntity, ChatType, NewChatEntity, NewChatParticipantEntity,
    ParticipantRole, UpdateChatEntity,
};
use crate::repository::chat_channel_traits::{
    chat_participant_repository_slow_query_threshold, chat_repository_slow_query_threshold,
    log_chat_participant_repository_slow_operation, log_chat_repository_slow_operation, ChatFilter,
    ChatParticipantRepository, ChatRepository,
};
use crate::repository::{PagedResult, Pagination, RepositoryError};

type ChatRow = (
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    i64,
    i32,
    i32,
    i64,
    i64,
    i64,
    DateTime<Utc>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

type ChatParticipantRow = (i64, i64, String, i64, i64, Option<i64>, DateTime<Utc>);

type ChatIdByUserRow = (i64, DateTime<Utc>);

#[derive(Clone)]
pub struct ScyllaChatRepository {
    session: Arc<Session>,
}

#[derive(Clone)]
pub struct ScyllaChatParticipantRepository {
    session: Arc<Session>,
}

impl ScyllaChatRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS chats (\
                    app_id bigint,\
                    id bigint,\
                    title text,\
                    chat_type text,\
                    photo_id text,\
                    about text,\
                    creator_id bigint,\
                    participant_count int,\
                    max_participants int,\
                    admin_rights_default bigint,\
                    banned_rights_default bigint,\
                    pts bigint,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    deleted_at timestamp,\
                    PRIMARY KEY ((app_id), id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(())
    }

    fn map_chat_type_to_db(chat_type: ChatType) -> &'static str {
        match chat_type {
            ChatType::Private => "private",
            ChatType::Public => "public",
        }
    }

    fn map_chat_type_from_db(raw: &str) -> Result<ChatType, RepositoryError> {
        match raw {
            "private" => Ok(ChatType::Private),
            "public" => Ok(ChatType::Public),
            other => Err(RepositoryError::Serialization(format!(
                "invalid chat_type: {}",
                other
            ))),
        }
    }

    fn row_to_entity(row: ChatRow) -> Result<ChatEntity, RepositoryError> {
        Ok(ChatEntity {
            id: row.0,
            title: row.1,
            chat_type: Self::map_chat_type_from_db(&row.2)?,
            photo_id: row.3,
            about: row.4,
            creator_id: row.5,
            participant_count: row.6,
            max_participants: row.7,
            admin_rights_default: row.8,
            banned_rights_default: row.9,
            pts: row.10,
            created_at: row.11,
            updated_at: row.12,
            deleted_at: row.13,
        })
    }

    async fn get_chat_raw(
        &self,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ChatEntity>, RepositoryError> {
        self.init_schema().await?;

        let result = self
            .session
            .query_unpaged(
                "SELECT id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at FROM chats WHERE app_id = ? AND id = ?",
                (app_id, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        rows.maybe_first_row::<ChatRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .map(Self::row_to_entity)
            .transpose()
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_chat_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            chat_repository_slow_query_threshold(),
        );
        result
    }
}

impl ScyllaChatParticipantRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS chat_participants (\
                    app_id bigint,\
                    chat_id bigint,\
                    user_id bigint,\
                    role text,\
                    admin_rights bigint,\
                    banned_rights bigint,\
                    inviter_id bigint,\
                    joined_at timestamp,\
                    PRIMARY KEY ((app_id, chat_id), user_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS chat_participants_by_user (\
                    app_id bigint,\
                    user_id bigint,\
                    chat_id bigint,\
                    joined_at timestamp,\
                    PRIMARY KEY ((app_id, user_id), chat_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(())
    }

    fn map_role_to_db(role: ParticipantRole) -> &'static str {
        match role {
            ParticipantRole::Member => "member",
            ParticipantRole::Admin => "admin",
            ParticipantRole::Creator => "creator",
        }
    }

    fn map_role_from_db(raw: &str) -> Result<ParticipantRole, RepositoryError> {
        match raw {
            "member" => Ok(ParticipantRole::Member),
            "admin" => Ok(ParticipantRole::Admin),
            "creator" => Ok(ParticipantRole::Creator),
            other => Err(RepositoryError::Serialization(format!(
                "invalid participant role: {}",
                other
            ))),
        }
    }

    fn row_to_entity(row: ChatParticipantRow) -> Result<ChatParticipantEntity, RepositoryError> {
        Ok(ChatParticipantEntity {
            chat_id: row.0,
            user_id: row.1,
            role: Self::map_role_from_db(&row.2)?,
            admin_rights: row.3,
            banned_rights: row.4,
            inviter_id: row.5,
            joined_at: row.6,
        })
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_chat_participant_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            chat_participant_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl ChatRepository for ScyllaChatRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<ChatEntity>, RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.find_by_id", async move {
            let app_id = crate::config::get_default_app_id();
            let found = self.get_chat_raw(app_id, id).await?;
            Ok(found.filter(|chat| chat.deleted_at.is_none()))
        })
        .await
    }

    async fn create(&self, chat: NewChatEntity) -> Result<ChatEntity, RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.create", async move {
            self.init_schema().await?;

            let app_id = crate::config::get_default_app_id();
            let now = Utc::now();
            let id = now.timestamp_micros();

            self.session
                .query_unpaged(
                    "INSERT INTO chats (app_id, id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        app_id,
                        id,
                        &chat.title,
                        Self::map_chat_type_to_db(chat.chat_type),
                        Option::<String>::None,
                        chat.about.clone(),
                        chat.creator_id,
                        0_i32,
                        chat.max_participants,
                        0_i64,
                        0_i64,
                        0_i64,
                        now,
                        now,
                        Option::<DateTime<Utc>>::None,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(ChatEntity {
                id,
                title: chat.title,
                chat_type: chat.chat_type,
                photo_id: None,
                about: chat.about,
                creator_id: chat.creator_id,
                participant_count: 0,
                max_participants: chat.max_participants,
                admin_rights_default: 0,
                banned_rights_default: 0,
                pts: 0,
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
        update: UpdateChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.update", async move {
            let app_id = crate::config::get_default_app_id();
            let current = self
                .find_by_id(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", id)))?;

            let next = ChatEntity {
                id: current.id,
                title: update.title.unwrap_or(current.title),
                chat_type: current.chat_type,
                photo_id: update.photo_id.or(current.photo_id),
                about: update.about.or(current.about),
                creator_id: current.creator_id,
                participant_count: current.participant_count,
                max_participants: current.max_participants,
                admin_rights_default: update
                    .admin_rights_default
                    .unwrap_or(current.admin_rights_default),
                banned_rights_default: update
                    .banned_rights_default
                    .unwrap_or(current.banned_rights_default),
                pts: current.pts,
                created_at: current.created_at,
                updated_at: Utc::now(),
                deleted_at: None,
            };

            self.session
                .query_unpaged(
                    "INSERT INTO chats (app_id, id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        app_id,
                        next.id,
                        &next.title,
                        Self::map_chat_type_to_db(next.chat_type),
                        next.photo_id.clone(),
                        next.about.clone(),
                        next.creator_id,
                        next.participant_count,
                        next.max_participants,
                        next.admin_rights_default,
                        next.banned_rights_default,
                        next.pts,
                        next.created_at,
                        next.updated_at,
                        Option::<DateTime<Utc>>::None,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(next)
        })
        .await
    }

    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.soft_delete", async move {
            let app_id = crate::config::get_default_app_id();
            let current = self
                .find_by_id(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", id)))?;
            let now = Utc::now();

            self.session
                .query_unpaged(
                    "INSERT INTO chats (app_id, id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        app_id,
                        current.id,
                        current.title,
                        Self::map_chat_type_to_db(current.chat_type),
                        current.photo_id,
                        current.about,
                        current.creator_id,
                        current.participant_count,
                        current.max_participants,
                        current.admin_rights_default,
                        current.banned_rights_default,
                        current.pts,
                        current.created_at,
                        now,
                        Some(now),
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn find_by_id_for_app(
        &self,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ChatEntity>, RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.find_by_id_for_app", async move {
            if app_id <= 0 || id <= 0 {
                return Ok(None);
            }
            Ok(self
                .get_chat_raw(app_id, id)
                .await?
                .filter(|chat| chat.deleted_at.is_none()))
        })
        .await
    }

    async fn create_for_app(
        &self,
        app_id: i64,
        chat: NewChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.create_for_app", async move {
            if app_id <= 0 { return Err(RepositoryError::Validation("app_id must be positive".to_string())); }
            self.init_schema().await?;
            let now = Utc::now(); let id = now.timestamp_micros();
            self.session.query_unpaged(
                "INSERT INTO chats (app_id, id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (app_id, id, &chat.title, Self::map_chat_type_to_db(chat.chat_type), Option::<String>::None, chat.about.clone(), chat.creator_id, 0_i32, chat.max_participants, 0_i64, 0_i64, 0_i64, now, now, Option::<DateTime<Utc>>::None),
            ).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
            Ok(ChatEntity { id, title: chat.title, chat_type: chat.chat_type, photo_id: None, about: chat.about, creator_id: chat.creator_id, participant_count: 0, max_participants: chat.max_participants, admin_rights_default: 0, banned_rights_default: 0, pts: 0, created_at: now, updated_at: now, deleted_at: None })
        }).await
    }

    async fn update_for_app(
        &self,
        app_id: i64,
        id: i64,
        update: UpdateChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.update_for_app", async move {
            let current = self.find_by_id_for_app(app_id, id).await?.ok_or_else(|| RepositoryError::NotFound(format!("chat {id} not found")))?;
            let next = ChatEntity { id: current.id, title: update.title.unwrap_or(current.title), chat_type: current.chat_type, photo_id: update.photo_id.or(current.photo_id), about: update.about.or(current.about), creator_id: current.creator_id, participant_count: current.participant_count, max_participants: current.max_participants, admin_rights_default: update.admin_rights_default.unwrap_or(current.admin_rights_default), banned_rights_default: update.banned_rights_default.unwrap_or(current.banned_rights_default), pts: current.pts, created_at: current.created_at, updated_at: Utc::now(), deleted_at: None };
            self.session.query_unpaged(
                "INSERT INTO chats (app_id, id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (app_id, next.id, &next.title, Self::map_chat_type_to_db(next.chat_type), next.photo_id.clone(), next.about.clone(), next.creator_id, next.participant_count, next.max_participants, next.admin_rights_default, next.banned_rights_default, next.pts, next.created_at, next.updated_at, Option::<DateTime<Utc>>::None),
            ).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
            Ok(next)
        }).await
    }

    async fn soft_delete_for_app(&self, app_id: i64, id: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.soft_delete_for_app", async move {
            let current = self.find_by_id_for_app(app_id, id).await?.ok_or_else(|| RepositoryError::NotFound(format!("chat {id} not found")))?;
            let now = Utc::now();
            self.session.query_unpaged(
                "INSERT INTO chats (app_id, id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (app_id, current.id, current.title, Self::map_chat_type_to_db(current.chat_type), current.photo_id, current.about, current.creator_id, current.participant_count, current.max_participants, current.admin_rights_default, current.banned_rights_default, current.pts, current.created_at, now, Some(now)),
            ).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
            Ok(())
        }).await
    }

    async fn list_by_user(&self, user_id: i64) -> Result<Vec<ChatEntity>, RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.list_by_user", async move {
            if user_id <= 0 {
                return Ok(vec![]);
            }
            self.init_schema().await?;

            let app_id = crate::config::get_default_app_id();
            let result = self
                .session
                .query_unpaged(
                    "SELECT chat_id, joined_at FROM chat_participants_by_user WHERE app_id = ? AND user_id = ?",
                    (app_id, user_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let mut chat_ids = Vec::new();
            for row in rows
                .rows::<ChatIdByUserRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let (chat_id, _joined_at) =
                    row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                chat_ids.push(chat_id);
            }

            let mut chats = Vec::new();
            for chat_id in chat_ids {
                if let Some(chat) = self.find_by_id(chat_id).await? {
                    chats.push(chat);
                }
            }

            chats.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
            Ok(chats)
        })
        .await
    }

    async fn list_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Vec<ChatEntity>, RepositoryError> {
        self.observe_slow_query(
            "chat_repository.scylladb.list_by_user_for_app",
            async move {
                if app_id <= 0 || user_id <= 0 {
                    return Ok(Vec::new());
                }
                self.init_schema().await?;
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT chat_id, joined_at FROM chat_participants_by_user WHERE app_id = ? AND user_id = ?",
                        (app_id, user_id),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let mut chats = Vec::new();
                for row in rows
                    .rows::<ChatIdByUserRow>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                {
                    let (chat_id, _) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                    if let Some(chat) = self.get_chat_raw(app_id, chat_id).await? {
                        if chat.deleted_at.is_none() {
                            chats.push(chat);
                        }
                    }
                }
                chats.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
                Ok(chats)
            },
        )
        .await
    }

    async fn search(
        &self,
        query: &str,
        filter: ChatFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatEntity>, RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.search", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();
            let query_text = query.trim().to_ascii_lowercase();

            let result = self
                .session
                .query_unpaged(
                    "SELECT id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at FROM chats WHERE app_id = ?",
                    (app_id,),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let mut items = Vec::new();
            for row in rows
                .rows::<ChatRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                let entity = Self::row_to_entity(row)?;
                if entity.deleted_at.is_some() {
                    continue;
                }
                if let Some(chat_type) = filter.chat_type {
                    if entity.chat_type != chat_type {
                        continue;
                    }
                }
                if let Some(creator_id) = filter.creator_id {
                    if entity.creator_id != creator_id {
                        continue;
                    }
                }
                if !query_text.is_empty() {
                    let title_hit = entity.title.to_ascii_lowercase().contains(&query_text);
                    let about_hit = entity
                        .about
                        .as_deref()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .contains(&query_text);
                    if !title_hit && !about_hit {
                        continue;
                    }
                }
                items.push(entity);
            }

            items.sort_by_key(|item| std::cmp::Reverse(item.updated_at));

            let total = items.len() as i64;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let offset = ((page - 1) * page_size) as usize;
            let paged = if offset < items.len() {
                items
                    .into_iter()
                    .skip(offset)
                    .take(page_size as usize)
                    .collect()
            } else {
                vec![]
            };

            Ok(PagedResult {
                items: paged,
                total,
                page,
                page_size,
            })
        })
        .await
    }

    async fn increment_pts(&self, chat_id: i64) -> Result<i64, RepositoryError> {
        self.observe_slow_query("chat_repository.scylladb.increment_pts", async move {
            let mut chat = self
                .find_by_id(chat_id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", chat_id)))?;
            chat.pts += 1;

            let app_id = crate::config::get_default_app_id();
            let now = Utc::now();
            self.session
                .query_unpaged(
                    "INSERT INTO chats (app_id, id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        app_id,
                        chat.id,
                        chat.title,
                        Self::map_chat_type_to_db(chat.chat_type),
                        chat.photo_id,
                        chat.about,
                        chat.creator_id,
                        chat.participant_count,
                        chat.max_participants,
                        chat.admin_rights_default,
                        chat.banned_rights_default,
                        chat.pts,
                        chat.created_at,
                        now,
                        Option::<DateTime<Utc>>::None,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(chat.pts)
        })
        .await
    }

    async fn update_participant_count(
        &self,
        chat_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe_slow_query(
            "chat_repository.scylladb.update_participant_count",
            async move {
                let mut chat = self
                    .find_by_id(chat_id)
                    .await?
                    .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", chat_id)))?;
                chat.participant_count = chat.participant_count.saturating_add(delta).max(0);

                let app_id = crate::config::get_default_app_id();
                let now = Utc::now();
                self.session
                    .query_unpaged(
                        "INSERT INTO chats (app_id, id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        (
                            app_id,
                            chat.id,
                            chat.title,
                            Self::map_chat_type_to_db(chat.chat_type),
                            chat.photo_id,
                            chat.about,
                            chat.creator_id,
                            chat.participant_count,
                            chat.max_participants,
                            chat.admin_rights_default,
                            chat.banned_rights_default,
                            chat.pts,
                            chat.created_at,
                            now,
                            Option::<DateTime<Utc>>::None,
                        ),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                Ok(chat.participant_count)
            },
        )
        .await
    }

    async fn update_participant_count_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe_slow_query(
            "chat_repository.scylladb.update_participant_count_for_app",
            async move {
                if app_id <= 0 || chat_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id and chat_id must be positive".to_string(),
                    ));
                }
                let mut chat = self
                    .get_chat_raw(app_id, chat_id)
                    .await?
                    .filter(|chat| chat.deleted_at.is_none())
                    .ok_or_else(|| RepositoryError::NotFound(format!("chat {chat_id} not found")))?;
                chat.participant_count = chat.participant_count.saturating_add(delta).max(0);
                let count = chat.participant_count;
                chat.updated_at = Utc::now();
                self.session
                    .query_unpaged(
                        "INSERT INTO chats (app_id, id, title, chat_type, photo_id, about, creator_id, participant_count, max_participants, admin_rights_default, banned_rights_default, pts, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        (app_id, chat.id, chat.title, Self::map_chat_type_to_db(chat.chat_type), chat.photo_id, chat.about, chat.creator_id, chat.participant_count, chat.max_participants, chat.admin_rights_default, chat.banned_rights_default, chat.pts, chat.created_at, chat.updated_at, chat.deleted_at),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                Ok(count)
            },
        )
        .await
    }
}

#[async_trait]
impl ChatParticipantRepository for ScyllaChatParticipantRepository {
    async fn add(
        &self,
        participant: NewChatParticipantEntity,
    ) -> Result<ChatParticipantEntity, RepositoryError> {
        self.observe_slow_query("chat_participant_repository.scylladb.add", async move {
            if participant.chat_id <= 0 || participant.user_id <= 0 {
                return Err(RepositoryError::Validation(
                    "chat_id and user_id must be positive".to_string(),
                ));
            }
            self.init_schema().await?;

            let app_id = crate::config::get_default_app_id();
            let now = Utc::now();
            let role = Self::map_role_to_db(participant.role);

            self.session
                .query_unpaged(
                    "INSERT INTO chat_participants (app_id, chat_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        app_id,
                        participant.chat_id,
                        participant.user_id,
                        role,
                        0_i64,
                        0_i64,
                        participant.inviter_id,
                        now,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            self.session
                .query_unpaged(
                    "INSERT INTO chat_participants_by_user (app_id, user_id, chat_id, joined_at) VALUES (?, ?, ?, ?)",
                    (app_id, participant.user_id, participant.chat_id, now),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(ChatParticipantEntity {
                chat_id: participant.chat_id,
                user_id: participant.user_id,
                role: participant.role,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: participant.inviter_id,
                joined_at: now,
            })
        })
        .await
    }

    async fn add_for_app(
        &self,
        app_id: i64,
        participant: NewChatParticipantEntity,
    ) -> Result<ChatParticipantEntity, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.scylladb.add_for_app",
            async move {
                if app_id <= 0 || participant.chat_id <= 0 || participant.user_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, chat_id, and user_id must be positive".to_string(),
                    ));
                }
                self.init_schema().await?;
                let chat = self
                    .session
                    .query_unpaged(
                        "SELECT deleted_at FROM chats WHERE app_id = ? AND id = ?",
                        (app_id, participant.chat_id),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?
                    .into_rows_result()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?
                    .maybe_first_row::<(Option<DateTime<Utc>>, )>()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                if !matches!(chat, Some((None,))) {
                    return Err(RepositoryError::NotFound(format!(
                        "chat {} not found",
                        participant.chat_id
                    )));
                }
                let now = Utc::now();
                self.session
                    .query_unpaged(
                        "INSERT INTO chat_participants (app_id, chat_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                        (app_id, participant.chat_id, participant.user_id, Self::map_role_to_db(participant.role), 0_i64, 0_i64, participant.inviter_id, now),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                self.session
                    .query_unpaged(
                        "INSERT INTO chat_participants_by_user (app_id, user_id, chat_id, joined_at) VALUES (?, ?, ?, ?)",
                        (app_id, participant.user_id, participant.chat_id, now),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                Ok(ChatParticipantEntity {
                    chat_id: participant.chat_id,
                    user_id: participant.user_id,
                    role: participant.role,
                    admin_rights: 0,
                    banned_rights: 0,
                    inviter_id: participant.inviter_id,
                    joined_at: now,
                })
            },
        )
        .await
    }

    async fn remove(&self, chat_id: i64, user_id: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("chat_participant_repository.scylladb.remove", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();

            self.session
                .query_unpaged(
                    "DELETE FROM chat_participants WHERE app_id = ? AND chat_id = ? AND user_id = ?",
                    (app_id, chat_id, user_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            self.session
                .query_unpaged(
                    "DELETE FROM chat_participants_by_user WHERE app_id = ? AND user_id = ? AND chat_id = ?",
                    (app_id, user_id, chat_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn remove_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        user_id: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.scylladb.remove_for_app",
            async move {
                if app_id <= 0 || chat_id <= 0 || user_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, chat_id, and user_id must be positive".to_string(),
                    ));
                }
                self.init_schema().await?;
                self.session
                    .query_unpaged(
                        "DELETE FROM chat_participants WHERE app_id = ? AND chat_id = ? AND user_id = ?",
                        (app_id, chat_id, user_id),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                self.session
                    .query_unpaged(
                        "DELETE FROM chat_participants_by_user WHERE app_id = ? AND user_id = ? AND chat_id = ?",
                        (app_id, user_id, chat_id),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                Ok(())
            },
        )
        .await
    }

    async fn get(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
        self.observe_slow_query("chat_participant_repository.scylladb.get", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();

            let result = self
                .session
                .query_unpaged(
                    "SELECT chat_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at FROM chat_participants WHERE app_id = ? AND chat_id = ? AND user_id = ?",
                    (app_id, chat_id, user_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            rows.maybe_first_row::<ChatParticipantRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
                .map(Self::row_to_entity)
                .transpose()
        })
        .await
    }

    async fn get_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        user_id: i64,
    ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.scylladb.get_for_app",
            async move {
                if app_id <= 0 || chat_id <= 0 || user_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, chat_id, and user_id must be positive".to_string(),
                    ));
                }
                self.init_schema().await?;
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT chat_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at FROM chat_participants WHERE app_id = ? AND chat_id = ? AND user_id = ?",
                        (app_id, chat_id, user_id),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                result
                    .into_rows_result()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?
                    .maybe_first_row::<ChatParticipantRow>()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?
                    .map(Self::row_to_entity)
                    .transpose()
            },
        )
        .await
    }

    async fn list_by_chat(
        &self,
        chat_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.scylladb.list_by_chat",
            async move {
                self.init_schema().await?;
                let app_id = crate::config::get_default_app_id();

                let result = self
                    .session
                    .query_unpaged(
                        "SELECT chat_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at FROM chat_participants WHERE app_id = ? AND chat_id = ?",
                        (app_id, chat_id),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                let rows = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                let mut items = Vec::new();
                for row in rows
                    .rows::<ChatParticipantRow>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                {
                    let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                    items.push(Self::row_to_entity(row)?);
                }

                items.sort_by_key(|a| a.joined_at);

                let total = items.len() as i64;
                let page = pagination.page.max(1);
                let page_size = pagination.page_size.max(1);
                let offset = ((page - 1) * page_size) as usize;
                let paged = if offset < items.len() {
                    items
                        .into_iter()
                        .skip(offset)
                        .take(page_size as usize)
                        .collect()
                } else {
                    vec![]
                };

                Ok(PagedResult {
                    items: paged,
                    total,
                    page,
                    page_size,
                })
            },
        )
        .await
    }

    async fn list_by_chat_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.scylladb.list_by_chat_for_app",
            async move {
                if app_id <= 0 || chat_id <= 0 {
                    return Ok(PagedResult::new(Vec::new(), 0, &pagination));
                }
                self.init_schema().await?;
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT chat_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at FROM chat_participants WHERE app_id = ? AND chat_id = ?",
                        (app_id, chat_id),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                let mut items = rows
                    .rows::<ChatParticipantRow>()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?
                    .map(|row| row.map_err(|error| RepositoryError::Query(error.to_string())).and_then(Self::row_to_entity))
                    .collect::<Result<Vec<_>, _>>()?;
                items.sort_by_key(|member| (member.joined_at, member.user_id));
                let total = items.len() as i64;
                let page = pagination.page.max(1);
                let page_size = pagination.page_size.max(1);
                let offset = ((page - 1) * page_size) as usize;
                let items = items.into_iter().skip(offset).take(page_size as usize).collect();
                Ok(PagedResult { items, total, page, page_size })
            },
        )
        .await
    }

    async fn count(&self, chat_id: i64) -> Result<i64, RepositoryError> {
        self.observe_slow_query("chat_participant_repository.scylladb.count", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();

            let result = self
                .session
                .query_unpaged(
                    "SELECT chat_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at FROM chat_participants WHERE app_id = ? AND chat_id = ?",
                    (app_id, chat_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let count = rows
                .rows::<ChatParticipantRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
                .count() as i64;
            Ok(count)
        })
        .await
    }

    async fn update_role(
        &self,
        chat_id: i64,
        user_id: i64,
        role: ParticipantRole,
        admin_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.scylladb.update_role",
            async move {
                let Some(mut participant) = self.get(chat_id, user_id).await? else {
                    return Err(RepositoryError::NotFound(format!(
                        "chat participant ({}, {}) not found",
                        chat_id, user_id
                    )));
                };

                participant.role = role;
                participant.admin_rights = admin_rights;

                let app_id = crate::config::get_default_app_id();
                self.session
                    .query_unpaged(
                        "INSERT INTO chat_participants (app_id, chat_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                        (
                            app_id,
                            participant.chat_id,
                            participant.user_id,
                            Self::map_role_to_db(participant.role),
                            participant.admin_rights,
                            participant.banned_rights,
                            participant.inviter_id,
                            participant.joined_at,
                        ),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                Ok(())
            },
        )
        .await
    }

    async fn update_role_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        user_id: i64,
        role: ParticipantRole,
        admin_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.scylladb.update_role_for_app",
            async move {
                let Some(mut participant) = self.get_for_app(app_id, chat_id, user_id).await? else {
                    return Err(RepositoryError::NotFound(format!(
                        "chat participant ({chat_id}, {user_id}) not found"
                    )));
                };
                participant.role = role;
                participant.admin_rights = admin_rights;
                self.session
                    .query_unpaged(
                        "INSERT INTO chat_participants (app_id, chat_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                        (app_id, participant.chat_id, participant.user_id, Self::map_role_to_db(participant.role), participant.admin_rights, participant.banned_rights, participant.inviter_id, participant.joined_at),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                Ok(())
            },
        )
        .await
    }

    async fn is_member(&self, chat_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.scylladb.is_member",
            async move { Ok(self.get(chat_id, user_id).await?.is_some()) },
        )
        .await
    }

    async fn is_member_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.scylladb.is_member_for_app",
            async move { Ok(self.get_for_app(app_id, chat_id, user_id).await?.is_some()) },
        )
        .await
    }
}
