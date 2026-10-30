//! Diesel Chat/Channel/ForumTopic Repository 实现

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;

use crate::db::{DbConnection, DbPool};
use crate::repository::chat_channel_entities::{
    ChannelEntity, ChannelParticipantEntity, ChannelParticipantRole, ChannelType, ChatEntity,
    ChatParticipantEntity, ChatType, ForumTopicEntity, NewChannelEntity,
    NewChannelParticipantEntity, NewChatEntity, NewChatParticipantEntity, NewForumTopicEntity,
    ParticipantRole, UpdateChannelEntity, UpdateForumTopicEntity,
};
use crate::repository::chat_channel_traits::{
    channel_participant_repository_slow_query_threshold, channel_repository_slow_query_threshold,
    chat_participant_repository_slow_query_threshold, chat_repository_slow_query_threshold,
    forum_topic_repository_slow_query_threshold, log_channel_participant_repository_slow_operation,
    log_channel_repository_slow_operation, log_chat_participant_repository_slow_operation,
    log_chat_repository_slow_operation, log_forum_topic_repository_slow_operation, ChannelFilter,
    ChannelParticipantRepository, ChannelRepository, ChatFilter, ChatParticipantRepository,
    ChatRepository, ForumTopicRepository,
};
use crate::repository::diesel_impl::group_membership;
use crate::repository::GroupPeer;
use crate::repository::{PagedResult, Pagination, RepositoryError};
use crate::schema::{channel_participants, channels, chat_participants, chats, forum_topics};

use super::like_utils::escape_like_contains_pattern;

const BLOCKED_USERNAMES: &[&str] = &[
    "admin",
    "administrator",
    "support",
    "system",
    "root",
    "api",
    "official",
    "security",
    "help",
];

fn normalize_public_username(username: &str) -> String {
    username.trim().to_ascii_lowercase()
}

fn is_blocked_public_username(username: &str) -> bool {
    let normalized = normalize_public_username(username);
    BLOCKED_USERNAMES
        .iter()
        .any(|blocked| *blocked == normalized)
}

fn chat_type_to_db(chat_type: ChatType) -> &'static str {
    match chat_type {
        ChatType::Private => "private",
        ChatType::Public => "public",
    }
}

fn chat_type_from_db(raw: &str) -> Result<ChatType, RepositoryError> {
    match raw {
        "private" => Ok(ChatType::Private),
        "public" => Ok(ChatType::Public),
        _ => Err(RepositoryError::Serialization(format!(
            "invalid chat_type in db: {}",
            raw
        ))),
    }
}

fn participant_role_to_db(role: ParticipantRole) -> &'static str {
    match role {
        ParticipantRole::Member => "member",
        ParticipantRole::Admin => "admin",
        ParticipantRole::Creator => "creator",
    }
}

fn participant_role_from_db(raw: &str) -> Result<ParticipantRole, RepositoryError> {
    match raw {
        "member" => Ok(ParticipantRole::Member),
        "admin" => Ok(ParticipantRole::Admin),
        "creator" => Ok(ParticipantRole::Creator),
        _ => Err(RepositoryError::Serialization(format!(
            "invalid participant role in db: {}",
            raw
        ))),
    }
}

fn channel_type_to_db(channel_type: ChannelType) -> &'static str {
    match channel_type {
        ChannelType::Broadcast => "broadcast",
        ChannelType::Megagroup => "megagroup",
    }
}

fn channel_type_from_db(raw: &str) -> Result<ChannelType, RepositoryError> {
    match raw {
        "broadcast" => Ok(ChannelType::Broadcast),
        "megagroup" => Ok(ChannelType::Megagroup),
        _ => Err(RepositoryError::Serialization(format!(
            "invalid channel_type in db: {}",
            raw
        ))),
    }
}

fn channel_participant_role_to_db(role: ChannelParticipantRole) -> &'static str {
    match role {
        ChannelParticipantRole::Subscriber => "subscriber",
        ChannelParticipantRole::Admin => "admin",
        ChannelParticipantRole::Creator => "creator",
        ChannelParticipantRole::Banned => "banned",
    }
}

fn channel_participant_role_from_db(raw: &str) -> Result<ChannelParticipantRole, RepositoryError> {
    match raw {
        "subscriber" => Ok(ChannelParticipantRole::Subscriber),
        "admin" => Ok(ChannelParticipantRole::Admin),
        "creator" => Ok(ChannelParticipantRole::Creator),
        "banned" => Ok(ChannelParticipantRole::Banned),
        _ => Err(RepositoryError::Serialization(format!(
            "invalid channel participant role in db: {}",
            raw
        ))),
    }
}

fn normalize_pagination(pagination: Pagination) -> (u32, u32, i64) {
    let page = pagination.page.max(1);
    let page_size = pagination.page_size.max(1);
    let offset = ((page - 1) * page_size) as i64;
    (page, page_size, offset)
}

fn username_conflict(
    conn: &mut DbConnection,
    username: &str,
    excluded_channel_id: Option<i64>,
) -> Result<bool, RepositoryError> {
    let normalized = normalize_public_username(username);

    let rows = channels::table
        .filter(channels::deleted_at.is_null())
        .filter(channels::username.is_not_null())
        .select((channels::id, channels::username))
        .load::<(i64, Option<String>)>(conn)?;

    for (channel_id, current) in rows {
        if excluded_channel_id == Some(channel_id) {
            continue;
        }
        if let Some(current_username) = current {
            if normalize_public_username(&current_username) == normalized {
                return Ok(true);
            }
        }
    }

    Ok(false)
}

#[allow(dead_code)] // trailing ab_im columns (S4-C02/C06) are read positionally, not all mapped yet
#[derive(Debug, Clone, Queryable)]
struct ChatRow {
    pub id: i64,
    pub title: String,
    pub chat_type: String,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub creator_id: i64,
    pub participant_count: i32,
    pub max_participants: i32,
    pub admin_rights_default: i64,
    pub banned_rights_default: i64,
    pub pts: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub deleted_at: Option<chrono::DateTime<chrono::Utc>>,
    pub app_id: i64,
    pub tenant_id: uuid::Uuid,
    pub member_revision: i64,
    pub revision: i64,
    pub migrated_to_channel_id: Option<i64>,
    pub cut_message_id: Option<i64>,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = chats)]
struct NewChatRow {
    pub app_id: i64,
    pub title: String,
    pub chat_type: String,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub creator_id: i64,
    pub participant_count: i32,
    pub max_participants: i32,
    pub admin_rights_default: i64,
    pub banned_rights_default: i64,
    pub pts: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, AsChangeset, Default)]
#[diesel(table_name = chats)]
struct UpdateChatRow {
    pub title: Option<String>,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub admin_rights_default: Option<i64>,
    pub banned_rights_default: Option<i64>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

fn to_chat_entity(row: ChatRow) -> Result<ChatEntity, RepositoryError> {
    Ok(ChatEntity {
        id: row.id,
        title: row.title,
        chat_type: chat_type_from_db(&row.chat_type)?,
        photo_id: row.photo_id,
        about: row.about,
        creator_id: row.creator_id,
        participant_count: row.participant_count,
        max_participants: row.max_participants,
        admin_rights_default: row.admin_rights_default,
        banned_rights_default: row.banned_rights_default,
        pts: row.pts,
        created_at: row.created_at,
        updated_at: row.updated_at,
        deleted_at: row.deleted_at,
    })
}

#[allow(dead_code)] // trailing ab_im columns (S4-C02/C06) are read positionally, not all mapped yet
#[derive(Debug, Clone, Queryable)]
struct ChatParticipantRow {
    pub chat_id: i64,
    pub user_id: i64,
    pub role: String,
    pub admin_rights: i64,
    pub banned_rights: i64,
    pub inviter_id: Option<i64>,
    pub joined_at: chrono::DateTime<chrono::Utc>,
    pub app_id: i64,
    pub tenant_id: uuid::Uuid,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = chat_participants)]
struct NewChatParticipantRow {
    pub app_id: i64,
    pub chat_id: i64,
    pub user_id: i64,
    pub role: String,
    pub admin_rights: i64,
    pub banned_rights: i64,
    pub inviter_id: Option<i64>,
    pub joined_at: chrono::DateTime<chrono::Utc>,
}

fn to_chat_participant_entity(
    row: ChatParticipantRow,
) -> Result<ChatParticipantEntity, RepositoryError> {
    Ok(ChatParticipantEntity {
        chat_id: row.chat_id,
        user_id: row.user_id,
        role: participant_role_from_db(&row.role)?,
        admin_rights: row.admin_rights,
        banned_rights: row.banned_rights,
        inviter_id: row.inviter_id,
        joined_at: row.joined_at,
    })
}

#[allow(dead_code)] // trailing ab_im columns (S4-C02/C06) are read positionally, not all mapped yet
#[derive(Debug, Clone, Queryable)]
struct ChannelRow {
    pub id: i64,
    pub title: String,
    pub channel_type: String,
    pub username: Option<String>,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub creator_id: i64,
    pub participant_count: i32,
    pub pts: i64,
    pub slowmode_seconds: i32,
    pub forum_enabled: bool,
    pub antispam_enabled: bool,
    pub join_request_required: bool,
    pub invite_link: Option<String>,
    pub admin_rights_default: i64,
    pub banned_rights_default: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub deleted_at: Option<chrono::DateTime<chrono::Utc>>,
    pub app_id: i64,
    pub tenant_id: uuid::Uuid,
    pub member_revision: i64,
    pub revision: i64,
    pub migrated_from_chat_id: Option<i64>,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = channels)]
struct NewChannelRow {
    pub app_id: i64,
    pub title: String,
    pub channel_type: String,
    pub username: Option<String>,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub creator_id: i64,
    pub participant_count: i32,
    pub pts: i64,
    pub slowmode_seconds: i32,
    pub forum_enabled: bool,
    pub antispam_enabled: bool,
    pub join_request_required: bool,
    pub invite_link: Option<String>,
    pub admin_rights_default: i64,
    pub banned_rights_default: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, AsChangeset, Default)]
#[diesel(table_name = channels)]
struct UpdateChannelRow {
    pub title: Option<String>,
    pub creator_id: Option<i64>,
    pub channel_type: Option<String>,
    pub username: Option<Option<String>>,
    pub photo_id: Option<String>,
    pub about: Option<String>,
    pub slowmode_seconds: Option<i32>,
    pub forum_enabled: Option<bool>,
    pub antispam_enabled: Option<bool>,
    pub join_request_required: Option<bool>,
    pub admin_rights_default: Option<i64>,
    pub banned_rights_default: Option<i64>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

fn to_channel_entity(row: ChannelRow) -> Result<ChannelEntity, RepositoryError> {
    Ok(ChannelEntity {
        id: row.id,
        title: row.title,
        channel_type: channel_type_from_db(&row.channel_type)?,
        username: row.username,
        photo_id: row.photo_id,
        about: row.about,
        creator_id: row.creator_id,
        participant_count: row.participant_count,
        pts: row.pts,
        slowmode_seconds: row.slowmode_seconds,
        forum_enabled: row.forum_enabled,
        antispam_enabled: row.antispam_enabled,
        join_request_required: row.join_request_required,
        invite_link: row.invite_link,
        admin_rights_default: row.admin_rights_default,
        banned_rights_default: row.banned_rights_default,
        created_at: row.created_at,
        updated_at: row.updated_at,
        deleted_at: row.deleted_at,
    })
}

#[allow(dead_code)] // trailing ab_im columns (S4-C02/C06) are read positionally, not all mapped yet
#[derive(Debug, Clone, Queryable)]
struct ChannelParticipantRow {
    pub channel_id: i64,
    pub user_id: i64,
    pub role: String,
    pub admin_rights: i64,
    pub banned_rights: i64,
    pub inviter_id: Option<i64>,
    pub joined_at: chrono::DateTime<chrono::Utc>,
    pub banned_until: Option<chrono::DateTime<chrono::Utc>>,
    pub app_id: i64,
    pub tenant_id: uuid::Uuid,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = channel_participants)]
struct NewChannelParticipantRow {
    pub app_id: i64,
    pub channel_id: i64,
    pub user_id: i64,
    pub role: String,
    pub admin_rights: i64,
    pub banned_rights: i64,
    pub inviter_id: Option<i64>,
    pub joined_at: chrono::DateTime<chrono::Utc>,
    pub banned_until: Option<chrono::DateTime<chrono::Utc>>,
}

fn to_channel_participant_entity(
    row: ChannelParticipantRow,
) -> Result<ChannelParticipantEntity, RepositoryError> {
    Ok(ChannelParticipantEntity {
        channel_id: row.channel_id,
        user_id: row.user_id,
        role: channel_participant_role_from_db(&row.role)?,
        admin_rights: row.admin_rights,
        banned_rights: row.banned_rights,
        inviter_id: row.inviter_id,
        joined_at: row.joined_at,
        banned_until: row.banned_until,
    })
}

#[allow(dead_code)] // trailing ab_im columns (S4-C02/C06) are read positionally, not all mapped yet
#[derive(Debug, Clone, Queryable)]
struct ForumTopicRow {
    pub id: i64,
    pub channel_id: i64,
    pub title: String,
    pub icon_color: Option<i32>,
    pub icon_emoji_id: Option<i64>,
    pub creator_id: i64,
    pub pinned: bool,
    pub closed: bool,
    pub message_count: i64,
    pub last_message_id: Option<i64>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub app_id: i64,
    pub tenant_id: uuid::Uuid,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = forum_topics)]
struct NewForumTopicRow {
    pub app_id: i64,
    pub channel_id: i64,
    pub title: String,
    pub icon_color: Option<i32>,
    pub icon_emoji_id: Option<i64>,
    pub creator_id: i64,
    pub pinned: bool,
    pub closed: bool,
    pub message_count: i64,
    pub last_message_id: Option<i64>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, AsChangeset, Default)]
#[diesel(table_name = forum_topics)]
struct UpdateForumTopicRow {
    pub title: Option<String>,
    pub icon_color: Option<i32>,
    pub icon_emoji_id: Option<i64>,
    pub pinned: Option<bool>,
    pub closed: Option<bool>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

fn to_forum_topic_entity(row: ForumTopicRow) -> ForumTopicEntity {
    ForumTopicEntity {
        id: row.id,
        channel_id: row.channel_id,
        title: row.title,
        icon_color: row.icon_color,
        icon_emoji_id: row.icon_emoji_id,
        creator_id: row.creator_id,
        pinned: row.pinned,
        closed: row.closed,
        message_count: row.message_count,
        last_message_id: row.last_message_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

pub struct DieselChatRepository {
    pool: DbPool,
}

impl DieselChatRepository {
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
        log_chat_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            chat_repository_slow_query_threshold(),
        );
        result
    }
}

pub struct DieselChatParticipantRepository {
    pool: DbPool,
}

impl DieselChatParticipantRepository {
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
        log_chat_participant_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            chat_participant_repository_slow_query_threshold(),
        );
        result
    }
}

pub struct DieselChannelRepository {
    pool: DbPool,
}

impl DieselChannelRepository {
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
        log_channel_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            channel_repository_slow_query_threshold(),
        );
        result
    }
}

pub struct DieselChannelParticipantRepository {
    pool: DbPool,
}

impl DieselChannelParticipantRepository {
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
        log_channel_participant_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            channel_participant_repository_slow_query_threshold(),
        );
        result
    }
}

pub struct DieselForumTopicRepository {
    pool: DbPool,
}

impl DieselForumTopicRepository {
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
        log_forum_topic_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            forum_topic_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl ChatRepository for DieselChatRepository {
    async fn find_by_id(&self, id_value: i64) -> Result<Option<ChatEntity>, RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.find_by_id", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let row = chats::table
                    .filter(chats::id.eq(id_value))
                    .filter(chats::deleted_at.is_null())
                    .first::<ChatRow>(&mut conn)
                    .optional()?;

                row.map(to_chat_entity).transpose()
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn create(&self, chat: NewChatEntity) -> Result<ChatEntity, RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.create", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let now = Utc::now();

                let row = NewChatRow {
                    app_id: crate::config::get_default_app_id(),
                    title: chat.title,
                    chat_type: chat_type_to_db(chat.chat_type).to_string(),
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
                };

                let inserted = diesel::insert_into(chats::table)
                    .values(row)
                    .get_result::<ChatRow>(&mut conn)?;

                to_chat_entity(inserted)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update(
        &self,
        id_value: i64,
        update: crate::repository::chat_channel_entities::UpdateChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.update", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let update_row = UpdateChatRow {
                    title: update.title,
                    photo_id: update.photo_id,
                    about: update.about,
                    admin_rights_default: update.admin_rights_default,
                    banned_rights_default: update.banned_rights_default,
                    updated_at: Some(Utc::now()),
                };

                let updated = diesel::update(
                    chats::table
                        .filter(chats::id.eq(id_value))
                        .filter(chats::deleted_at.is_null()),
                )
                .set(update_row)
                .get_result::<ChatRow>(&mut conn)
                .optional()?;

                match updated {
                    Some(row) => to_chat_entity(row),
                    None => Err(RepositoryError::NotFound(format!(
                        "chat {} not found",
                        id_value
                    ))),
                }
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn soft_delete(&self, id_value: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.soft_delete", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let now = Utc::now();
                let affected = diesel::update(
                    chats::table
                        .filter(chats::id.eq(id_value))
                        .filter(chats::deleted_at.is_null()),
                )
                .set((
                    chats::deleted_at.eq(Some(crate::db_types::as_db_time(now))),
                    chats::updated_at.eq(crate::db_types::as_db_time(now)),
                ))
                .execute(&mut conn)?;

                if affected == 0 {
                    return Err(RepositoryError::NotFound(format!(
                        "chat {} not found",
                        id_value
                    )));
                }

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn find_by_id_for_app(
        &self,
        app_id: i64,
        id_value: i64,
    ) -> Result<Option<ChatEntity>, RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.find_by_id_for_app", async move {
            if app_id <= 0 || id_value <= 0 {
                return Ok(None);
            }
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let row = chats::table
                    .filter(chats::app_id.eq(app_id))
                    .filter(chats::id.eq(id_value))
                    .filter(chats::deleted_at.is_null())
                    .first::<ChatRow>(&mut conn)
                    .optional()?;
                row.map(to_chat_entity).transpose()
            })
            .await
            .map_err(|error| RepositoryError::Internal(error.to_string()))?
        })
        .await
    }

    async fn create_for_app(
        &self,
        app_id: i64,
        chat: NewChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.create_for_app", async move {
            if app_id <= 0 {
                return Err(RepositoryError::Validation(
                    "app_id must be positive".to_string(),
                ));
            }
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let now = Utc::now();
                let row = NewChatRow {
                    app_id,
                    title: chat.title,
                    chat_type: chat_type_to_db(chat.chat_type).to_string(),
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
                };
                let inserted = diesel::insert_into(chats::table)
                    .values(row)
                    .get_result::<ChatRow>(&mut conn)?;
                to_chat_entity(inserted)
            })
            .await
            .map_err(|error| RepositoryError::Internal(error.to_string()))?
        })
        .await
    }

    async fn update_for_app(
        &self,
        app_id: i64,
        id_value: i64,
        update: crate::repository::chat_channel_entities::UpdateChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.update_for_app", async move {
            if app_id <= 0 || id_value <= 0 {
                return Err(RepositoryError::NotFound(format!(
                    "chat {id_value} not found"
                )));
            }
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let update_row = UpdateChatRow {
                    title: update.title,
                    photo_id: update.photo_id,
                    about: update.about,
                    admin_rights_default: update.admin_rights_default,
                    banned_rights_default: update.banned_rights_default,
                    updated_at: Some(Utc::now()),
                };
                let query = chats::table
                    .filter(chats::app_id.eq(app_id))
                    .filter(chats::id.eq(id_value))
                    .filter(chats::deleted_at.is_null());
                let updated = diesel::update(query)
                    .set(update_row)
                    .get_result::<ChatRow>(&mut conn)
                    .optional()?;
                updated
                    .map(to_chat_entity)
                    .transpose()?
                    .ok_or_else(|| RepositoryError::NotFound(format!("chat {id_value} not found")))
            })
            .await
            .map_err(|error| RepositoryError::Internal(error.to_string()))?
        })
        .await
    }

    async fn soft_delete_for_app(&self, app_id: i64, id_value: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.soft_delete_for_app", async move {
            if app_id <= 0 || id_value <= 0 {
                return Err(RepositoryError::NotFound(format!(
                    "chat {id_value} not found"
                )));
            }
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let now = Utc::now();
                let affected = diesel::update(
                    chats::table
                        .filter(chats::app_id.eq(app_id))
                        .filter(chats::id.eq(id_value))
                        .filter(chats::deleted_at.is_null()),
                )
                .set((
                    chats::deleted_at.eq(Some(crate::db_types::as_db_time(now))),
                    chats::updated_at.eq(crate::db_types::as_db_time(now)),
                ))
                .execute(&mut conn)?;
                if affected == 0 {
                    return Err(RepositoryError::NotFound(format!(
                        "chat {id_value} not found"
                    )));
                }
                Ok(())
            })
            .await
            .map_err(|error| RepositoryError::Internal(error.to_string()))?
        })
        .await
    }

    async fn list_by_user(&self, user_id: i64) -> Result<Vec<ChatEntity>, RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.list_by_user", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let rows = chats::table
                    .inner_join(
                        chat_participants::table.on(chat_participants::chat_id.eq(chats::id)),
                    )
                    .filter(chat_participants::user_id.eq(user_id))
                    .filter(chats::deleted_at.is_null())
                    .select(chats::all_columns)
                    .load::<ChatRow>(&mut conn)?;

                let mut result = Vec::with_capacity(rows.len());
                for row in rows {
                    result.push(to_chat_entity(row)?);
                }
                Ok(result)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Vec<ChatEntity>, RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.list_by_user_for_app", async move {
            if app_id <= 0 || user_id <= 0 {
                return Ok(Vec::new());
            }
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let rows = chats::table
                    .inner_join(
                        chat_participants::table.on(chat_participants::chat_id.eq(chats::id)),
                    )
                    .filter(chats::app_id.eq(app_id))
                    .filter(chat_participants::app_id.eq(app_id))
                    .filter(chat_participants::user_id.eq(user_id))
                    .filter(chats::deleted_at.is_null())
                    .order(chats::updated_at.desc())
                    .select(chats::all_columns)
                    .load::<ChatRow>(&mut conn)?;

                rows.into_iter().map(to_chat_entity).collect()
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn search(
        &self,
        query: &str,
        filter: ChatFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatEntity>, RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.search", async move {
            let pool = self.pool.clone();
            let query_text = query.trim().to_string();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let mut sql_query = chats::table
                    .filter(chats::deleted_at.is_null())
                    .into_boxed();

                if let Some(chat_type) = filter.chat_type {
                    sql_query = sql_query.filter(chats::chat_type.eq(chat_type_to_db(chat_type)));
                }

                if let Some(creator_id) = filter.creator_id {
                    sql_query = sql_query.filter(chats::creator_id.eq(creator_id));
                }

                if !query_text.is_empty() {
                    let like_pattern = format!("%{}%", escape_like_contains_pattern(&query_text));
                    sql_query = sql_query.filter(
                        chats::title
                            .like(like_pattern.clone())
                            .escape('\\')
                            .or(chats::about.like(like_pattern).escape('\\')),
                    );
                }

                let rows = sql_query
                    .order((chats::updated_at.desc(), chats::id.desc()))
                    .load::<ChatRow>(&mut conn)?;

                let mut entities = Vec::with_capacity(rows.len());
                for row in rows {
                    entities.push(to_chat_entity(row)?);
                }

                let total = entities.len() as i64;
                let page = if pagination.page == 0 {
                    1
                } else {
                    pagination.page
                };
                let page_size = if pagination.page_size == 0 {
                    20
                } else {
                    pagination.page_size
                };
                let start = ((page - 1) * page_size) as usize;
                let items = if start >= entities.len() {
                    Vec::new()
                } else {
                    entities
                        .into_iter()
                        .skip(start)
                        .take(page_size as usize)
                        .collect()
                };

                Ok(PagedResult {
                    items,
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

    async fn increment_pts(&self, chat_id_value: i64) -> Result<i64, RepositoryError> {
        self.observe_slow_query("chat_repository.diesel.increment_pts", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let affected = diesel::update(
                    chats::table
                        .filter(chats::id.eq(chat_id_value))
                        .filter(chats::deleted_at.is_null()),
                )
                .set((
                    chats::pts.eq(chats::pts + 1),
                    chats::updated_at.eq(crate::db_types::as_db_time(Utc::now())),
                ))
                .execute(&mut conn)?;

                if affected == 0 {
                    return Err(RepositoryError::NotFound(format!(
                        "chat {} not found",
                        chat_id_value
                    )));
                }

                chats::table
                    .filter(chats::id.eq(chat_id_value))
                    .filter(chats::deleted_at.is_null())
                    .select(chats::pts)
                    .first::<i64>(&mut conn)
                    .map_err(RepositoryError::from)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update_participant_count(
        &self,
        chat_id_value: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe_slow_query(
            "chat_repository.diesel.update_participant_count",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let current = chats::table
                        .filter(chats::id.eq(chat_id_value))
                        .filter(chats::deleted_at.is_null())
                        .select(chats::participant_count)
                        .first::<i32>(&mut conn)
                        .optional()?;

                    let Some(current_value) = current else {
                        return Err(RepositoryError::NotFound(format!(
                            "chat {} not found",
                            chat_id_value
                        )));
                    };

                    let new_count = current_value.saturating_add(delta).max(0);

                    diesel::update(chats::table.filter(chats::id.eq(chat_id_value)))
                        .set((
                            chats::participant_count.eq(new_count),
                            chats::updated_at.eq(crate::db_types::as_db_time(Utc::now())),
                        ))
                        .execute(&mut conn)?;

                    Ok(new_count)
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn update_participant_count_for_app(
        &self,
        app_id: i64,
        chat_id_value: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe_slow_query(
            "chat_repository.diesel.update_participant_count_for_app",
            async move {
                if app_id <= 0 || chat_id_value <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id and chat_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let current = chats::table
                        .filter(chats::app_id.eq(app_id))
                        .filter(chats::id.eq(chat_id_value))
                        .filter(chats::deleted_at.is_null())
                        .select(chats::participant_count)
                        .first::<i32>(&mut conn)
                        .optional()?
                        .ok_or_else(|| {
                            RepositoryError::NotFound(format!("chat {chat_id_value} not found"))
                        })?;
                    let count = current.saturating_add(delta).max(0);
                    diesel::update(
                        chats::table
                            .filter(chats::app_id.eq(app_id))
                            .filter(chats::id.eq(chat_id_value))
                            .filter(chats::deleted_at.is_null()),
                    )
                    .set((
                        chats::participant_count.eq(count),
                        chats::updated_at.eq(crate::db_types::as_db_time(Utc::now())),
                    ))
                    .execute(&mut conn)?;
                    Ok(count)
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }
}

#[async_trait]
impl ChatParticipantRepository for DieselChatParticipantRepository {
    async fn add(
        &self,
        participant: NewChatParticipantEntity,
    ) -> Result<ChatParticipantEntity, RepositoryError> {
        self.observe_slow_query("chat_participant_repository.diesel.add", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let chat_exists = chats::table
                    .filter(chats::id.eq(participant.chat_id))
                    .filter(chats::deleted_at.is_null())
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result::<bool>(&mut conn)?;

                if !chat_exists {
                    return Err(RepositoryError::NotFound(format!(
                        "chat {} not found",
                        participant.chat_id
                    )));
                }

                let row = NewChatParticipantRow {
                    app_id: crate::config::get_default_app_id(),
                    chat_id: participant.chat_id,
                    user_id: participant.user_id,
                    role: participant_role_to_db(participant.role).to_string(),
                    admin_rights: 0,
                    banned_rights: 0,
                    inviter_id: participant.inviter_id,
                    joined_at: Utc::now(),
                };

                // S4-C06/C07: participant row, member interval and member_revision commit together; the 201st chat
                // member triggers CutoverGroup in the same transaction.
                let inserted = conn.transaction::<_, RepositoryError, _>(|conn| {
                    let inserted = diesel::insert_into(chat_participants::table)
                        .values(row)
                        .get_result::<ChatParticipantRow>(conn)?;
                    group_membership::member_joined_in_tx(
                        conn,
                        inserted.app_id,
                        GroupPeer::Chat(inserted.chat_id),
                        inserted.user_id,
                    )?;
                    group_membership::cutover_if_over_capacity_in_tx(
                        conn,
                        inserted.app_id,
                        inserted.chat_id,
                    )?;
                    Ok(inserted)
                })?;

                to_chat_participant_entity(inserted)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn add_for_app(
        &self,
        app_id: i64,
        participant: NewChatParticipantEntity,
    ) -> Result<ChatParticipantEntity, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.diesel.add_for_app",
            async move {
                if app_id <= 0 || participant.chat_id <= 0 || participant.user_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, chat_id, and user_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let chat_exists = chats::table
                        .filter(chats::app_id.eq(app_id))
                        .filter(chats::id.eq(participant.chat_id))
                        .filter(chats::deleted_at.is_null())
                        .select(diesel::dsl::count_star().gt(0))
                        .get_result::<bool>(&mut conn)?;
                    if !chat_exists {
                        return Err(RepositoryError::NotFound(format!(
                            "chat {} not found",
                            participant.chat_id
                        )));
                    }
                    let row = NewChatParticipantRow {
                        app_id,
                        chat_id: participant.chat_id,
                        user_id: participant.user_id,
                        role: participant_role_to_db(participant.role).to_string(),
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: participant.inviter_id,
                        joined_at: Utc::now(),
                    };
                    // S4-C06/C07: participant row, member interval and member_revision commit together; the 201st chat
                    // member triggers CutoverGroup in the same transaction.
                    let inserted = conn.transaction::<_, RepositoryError, _>(|conn| {
                        let inserted = diesel::insert_into(chat_participants::table)
                            .values(row)
                            .get_result::<ChatParticipantRow>(conn)?;
                        group_membership::member_joined_in_tx(
                            conn,
                            inserted.app_id,
                            GroupPeer::Chat(inserted.chat_id),
                            inserted.user_id,
                        )?;
                        group_membership::cutover_if_over_capacity_in_tx(
                            conn,
                            inserted.app_id,
                            inserted.chat_id,
                        )?;
                        Ok(inserted)
                    })?;
                    to_chat_participant_entity(inserted)
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn remove(&self, chat_id_value: i64, user_id_value: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("chat_participant_repository.diesel.remove", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                // S4-C07: closing the member interval commits with the participant row removal.
                conn.transaction::<_, RepositoryError, _>(|conn| {
                    group_membership::member_left_in_tx(
                        conn,
                        crate::config::get_default_app_id(),
                        GroupPeer::Chat(chat_id_value),
                        user_id_value,
                        false,
                    )?;
                    let _ = diesel::delete(
                        chat_participants::table
                            .filter(chat_participants::chat_id.eq(chat_id_value))
                            .filter(chat_participants::user_id.eq(user_id_value)),
                    )
                    .execute(conn)?;
                    Ok(())
                })
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn remove_for_app(
        &self,
        app_id: i64,
        chat_id_value: i64,
        user_id_value: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.diesel.remove_for_app",
            async move {
                if app_id <= 0 || chat_id_value <= 0 || user_id_value <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, chat_id, and user_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    // S4-C07: closing the member interval commits with the participant row removal.
                    conn.transaction::<_, RepositoryError, _>(|conn| {
                        group_membership::member_left_in_tx(
                            conn,
                            app_id,
                            GroupPeer::Chat(chat_id_value),
                            user_id_value,
                            false,
                        )?;
                        diesel::delete(
                            chat_participants::table
                                .filter(chat_participants::app_id.eq(app_id))
                                .filter(chat_participants::chat_id.eq(chat_id_value))
                                .filter(chat_participants::user_id.eq(user_id_value)),
                        )
                        .execute(conn)?;
                        Ok(())
                    })
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn get(
        &self,
        chat_id_value: i64,
        user_id_value: i64,
    ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
        self.observe_slow_query("chat_participant_repository.diesel.get", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let row = chat_participants::table
                    .filter(chat_participants::chat_id.eq(chat_id_value))
                    .filter(chat_participants::user_id.eq(user_id_value))
                    .first::<ChatParticipantRow>(&mut conn)
                    .optional()?;

                row.map(to_chat_participant_entity).transpose()
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn get_for_app(
        &self,
        app_id: i64,
        chat_id_value: i64,
        user_id_value: i64,
    ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.diesel.get_for_app",
            async move {
                if app_id <= 0 || chat_id_value <= 0 || user_id_value <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, chat_id, and user_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let row = chat_participants::table
                        .filter(chat_participants::app_id.eq(app_id))
                        .filter(chat_participants::chat_id.eq(chat_id_value))
                        .filter(chat_participants::user_id.eq(user_id_value))
                        .first::<ChatParticipantRow>(&mut conn)
                        .optional()?;
                    row.map(to_chat_participant_entity).transpose()
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn list_by_chat(
        &self,
        chat_id_value: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.diesel.list_by_chat",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let total = chat_participants::table
                        .filter(chat_participants::chat_id.eq(chat_id_value))
                        .count()
                        .get_result::<i64>(&mut conn)?;

                    let (page, page_size, offset) = normalize_pagination(pagination);

                    let rows = chat_participants::table
                        .filter(chat_participants::chat_id.eq(chat_id_value))
                        .order(chat_participants::joined_at.asc())
                        .offset(offset)
                        .limit(page_size as i64)
                        .load::<ChatParticipantRow>(&mut conn)?;

                    let mut items = Vec::with_capacity(rows.len());
                    for row in rows {
                        items.push(to_chat_participant_entity(row)?);
                    }

                    Ok(PagedResult {
                        items,
                        total,
                        page,
                        page_size,
                    })
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn list_by_chat_for_app(
        &self,
        app_id: i64,
        chat_id_value: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.diesel.list_by_chat_for_app",
            async move {
                if app_id <= 0 || chat_id_value <= 0 {
                    return Ok(PagedResult::new(Vec::new(), 0, &pagination));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let total = chat_participants::table
                        .filter(chat_participants::app_id.eq(app_id))
                        .filter(chat_participants::chat_id.eq(chat_id_value))
                        .count()
                        .get_result::<i64>(&mut conn)?;
                    let (page, page_size, offset) = normalize_pagination(pagination);
                    let rows = chat_participants::table
                        .filter(chat_participants::app_id.eq(app_id))
                        .filter(chat_participants::chat_id.eq(chat_id_value))
                        .order(chat_participants::joined_at.asc())
                        .offset(offset)
                        .limit(page_size as i64)
                        .load::<ChatParticipantRow>(&mut conn)?;
                    let items = rows
                        .into_iter()
                        .map(to_chat_participant_entity)
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(PagedResult {
                        items,
                        total,
                        page,
                        page_size,
                    })
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn count(&self, chat_id_value: i64) -> Result<i64, RepositoryError> {
        self.observe_slow_query("chat_participant_repository.diesel.count", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let count = chat_participants::table
                    .filter(chat_participants::chat_id.eq(chat_id_value))
                    .count()
                    .get_result::<i64>(&mut conn)?;
                Ok(count)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update_role(
        &self,
        chat_id_value: i64,
        user_id_value: i64,
        role: ParticipantRole,
        admin_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.diesel.update_role",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let affected = diesel::update(
                        chat_participants::table
                            .filter(chat_participants::chat_id.eq(chat_id_value))
                            .filter(chat_participants::user_id.eq(user_id_value)),
                    )
                    .set((
                        chat_participants::role.eq(participant_role_to_db(role)),
                        chat_participants::admin_rights.eq(admin_rights),
                    ))
                    .execute(&mut conn)?;

                    if affected == 0 {
                        return Err(RepositoryError::NotFound(format!(
                            "chat participant ({}, {}) not found",
                            chat_id_value, user_id_value
                        )));
                    }

                    Ok(())
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn update_role_for_app(
        &self,
        app_id: i64,
        chat_id_value: i64,
        user_id_value: i64,
        role: ParticipantRole,
        admin_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.diesel.update_role_for_app",
            async move {
                if app_id <= 0 || chat_id_value <= 0 || user_id_value <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, chat_id, and user_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let affected = diesel::update(
                        chat_participants::table
                            .filter(chat_participants::app_id.eq(app_id))
                            .filter(chat_participants::chat_id.eq(chat_id_value))
                            .filter(chat_participants::user_id.eq(user_id_value)),
                    )
                    .set((
                        chat_participants::role.eq(participant_role_to_db(role)),
                        chat_participants::admin_rights.eq(admin_rights),
                    ))
                    .execute(&mut conn)?;
                    if affected == 0 {
                        return Err(RepositoryError::NotFound(format!(
                            "chat participant ({chat_id_value}, {user_id_value}) not found"
                        )));
                    }
                    Ok(())
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn is_member(
        &self,
        chat_id_value: i64,
        user_id_value: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query("chat_participant_repository.diesel.is_member", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let exists = chat_participants::table
                    .filter(chat_participants::chat_id.eq(chat_id_value))
                    .filter(chat_participants::user_id.eq(user_id_value))
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result::<bool>(&mut conn)?;
                Ok(exists)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn is_member_for_app(
        &self,
        app_id: i64,
        chat_id_value: i64,
        user_id_value: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "chat_participant_repository.diesel.is_member_for_app",
            async move {
                if app_id <= 0 || chat_id_value <= 0 || user_id_value <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, chat_id, and user_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    chat_participants::table
                        .filter(chat_participants::app_id.eq(app_id))
                        .filter(chat_participants::chat_id.eq(chat_id_value))
                        .filter(chat_participants::user_id.eq(user_id_value))
                        .select(diesel::dsl::count_star().gt(0))
                        .get_result::<bool>(&mut conn)
                        .map_err(Into::into)
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }
}

#[async_trait]
impl ChannelRepository for DieselChannelRepository {
    async fn find_by_id(&self, id_value: i64) -> Result<Option<ChannelEntity>, RepositoryError> {
        self.observe_slow_query("channel_repository.diesel.find_by_id", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let row = channels::table
                    .filter(channels::id.eq(id_value))
                    .filter(channels::deleted_at.is_null())
                    .first::<ChannelRow>(&mut conn)
                    .optional()?;

                row.map(to_channel_entity).transpose()
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn find_by_id_for_app(
        &self,
        app_id: i64,
        id_value: i64,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        self.observe_slow_query("channel_repository.diesel.find_by_id_for_app", async move {
            if app_id <= 0 || id_value <= 0 {
                return Ok(None);
            }
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let row = channels::table
                    .filter(channels::app_id.eq(app_id))
                    .filter(channels::id.eq(id_value))
                    .filter(channels::deleted_at.is_null())
                    .first::<ChannelRow>(&mut conn)
                    .optional()?;
                row.map(to_channel_entity).transpose()
            })
            .await
            .map_err(|error| RepositoryError::Internal(error.to_string()))?
        })
        .await
    }

    async fn list_by_ids(&self, ids: &[i64]) -> Result<Vec<ChannelEntity>, RepositoryError> {
        let requested_ids = ids.to_vec();
        self.observe_slow_query("channel_repository.diesel.list_by_ids", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                if requested_ids.is_empty() {
                    return Ok(Vec::new());
                }

                let mut conn = pool.get()?;
                let rows = channels::table
                    .filter(channels::id.eq_any(&requested_ids))
                    .filter(channels::deleted_at.is_null())
                    .load::<ChannelRow>(&mut conn)?;

                let mut by_id = HashMap::new();
                for row in rows {
                    let entity = to_channel_entity(row)?;
                    by_id.insert(entity.id, entity);
                }

                let mut seen_ids = std::collections::HashSet::new();
                let mut items = Vec::new();
                for id in requested_ids {
                    if !seen_ids.insert(id) {
                        continue;
                    }
                    if let Some(channel) = by_id.get(&id) {
                        items.push(channel.clone());
                    }
                }
                Ok(items)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list_by_ids_for_app(
        &self,
        app_id: i64,
        ids: &[i64],
    ) -> Result<Vec<ChannelEntity>, RepositoryError> {
        let requested_ids = ids.to_vec();
        self.observe_slow_query(
            "channel_repository.diesel.list_by_ids_for_app",
            async move {
                if app_id <= 0 || requested_ids.is_empty() {
                    return Ok(Vec::new());
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let rows = channels::table
                        .filter(channels::app_id.eq(app_id))
                        .filter(channels::id.eq_any(&requested_ids))
                        .filter(channels::deleted_at.is_null())
                        .load::<ChannelRow>(&mut conn)?;
                    let mut by_id = HashMap::new();
                    for row in rows {
                        let entity = to_channel_entity(row)?;
                        by_id.insert(entity.id, entity);
                    }
                    let mut seen = std::collections::HashSet::new();
                    Ok(requested_ids
                        .into_iter()
                        .filter(|id| seen.insert(*id))
                        .filter_map(|id| by_id.remove(&id))
                        .collect())
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn list_by_creator_for_app(
        &self,
        app_id: i64,
        creator_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_repository.diesel.list_by_creator_for_app",
            async move {
                if app_id <= 0 || creator_id <= 0 {
                    return Ok(PagedResult::new(Vec::new(), 0, &pagination));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let base = channels::app_id
                        .eq(app_id)
                        .and(channels::creator_id.eq(creator_id))
                        .and(channels::deleted_at.is_null());
                    let total = channels::table
                        .filter(base.clone())
                        .count()
                        .get_result::<i64>(&mut conn)?;
                    let (page, page_size, offset) = normalize_pagination(pagination);
                    let rows = channels::table
                        .filter(base)
                        .order(channels::updated_at.desc())
                        .then_order_by(channels::id.desc())
                        .offset(offset)
                        .limit(page_size as i64)
                        .load::<ChannelRow>(&mut conn)?;
                    Ok(PagedResult {
                        items: rows
                            .into_iter()
                            .map(to_channel_entity)
                            .collect::<Result<Vec<_>, _>>()?,
                        total,
                        page,
                        page_size,
                    })
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn list_for_app(
        &self,
        app_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        self.observe_slow_query("channel_repository.diesel.list_for_app", async move {
            if app_id <= 0 {
                return Ok(PagedResult::new(Vec::new(), 0, &pagination));
            }
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let base = channels::app_id
                    .eq(app_id)
                    .and(channels::deleted_at.is_null());
                let total = channels::table
                    .filter(base.clone())
                    .count()
                    .get_result::<i64>(&mut conn)?;
                let (page, page_size, offset) = normalize_pagination(pagination);
                let rows = channels::table
                    .filter(base)
                    .order(channels::updated_at.desc())
                    .then_order_by(channels::id.desc())
                    .offset(offset)
                    .limit(page_size as i64)
                    .load::<ChannelRow>(&mut conn)?;
                Ok(PagedResult {
                    items: rows
                        .into_iter()
                        .map(to_channel_entity)
                        .collect::<Result<Vec<_>, _>>()?,
                    total,
                    page,
                    page_size,
                })
            })
            .await
            .map_err(|error| RepositoryError::Internal(error.to_string()))?
        })
        .await
    }

    async fn find_by_username(
        &self,
        username: &str,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        let username = username.to_string();
        self.observe_slow_query("channel_repository.diesel.find_by_username", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let normalized = normalize_public_username(&username);

                let rows = channels::table
                    .filter(channels::deleted_at.is_null())
                    .filter(channels::username.is_not_null())
                    .load::<ChannelRow>(&mut conn)?;

                for row in rows {
                    if row
                        .username
                        .as_ref()
                        .map(|value| normalize_public_username(value) == normalized)
                        .unwrap_or(false)
                    {
                        return Ok(Some(to_channel_entity(row)?));
                    }
                }

                Ok(None)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn create(&self, channel: NewChannelEntity) -> Result<ChannelEntity, RepositoryError> {
        self.observe_slow_query("channel_repository.diesel.create", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                if let Some(ref username) = channel.username {
                    if is_blocked_public_username(username) {
                        return Err(RepositoryError::Validation(format!(
                            "channel username '{}' is blocked",
                            username
                        )));
                    }

                    if username_conflict(&mut conn, username, None)? {
                        return Err(RepositoryError::AlreadyExists(format!(
                            "channel username '{}' already exists",
                            username
                        )));
                    }
                }

                let now = Utc::now();
                let row = NewChannelRow {
                    app_id: crate::config::get_default_app_id(),
                    title: channel.title,
                    channel_type: channel_type_to_db(channel.channel_type).to_string(),
                    username: channel.username,
                    photo_id: None,
                    about: channel.about,
                    creator_id: channel.creator_id,
                    participant_count: 0,
                    pts: 0,
                    slowmode_seconds: 0,
                    forum_enabled: false,
                    antispam_enabled: false,
                    join_request_required: false,
                    invite_link: None,
                    admin_rights_default: 0,
                    banned_rights_default: 0,
                    created_at: now,
                    updated_at: now,
                };

                let inserted = diesel::insert_into(channels::table)
                    .values(row)
                    .get_result::<ChannelRow>(&mut conn)?;

                to_channel_entity(inserted)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update(
        &self,
        id_value: i64,
        update: UpdateChannelEntity,
    ) -> Result<ChannelEntity, RepositoryError> {
        self.observe_slow_query("channel_repository.diesel.update", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                if let Some(ref username) = update.username {
                    if is_blocked_public_username(username) {
                        return Err(RepositoryError::Validation(format!(
                            "channel username '{}' is blocked",
                            username
                        )));
                    }

                    if username_conflict(&mut conn, username, Some(id_value))? {
                        return Err(RepositoryError::AlreadyExists(format!(
                            "channel username '{}' already exists",
                            username
                        )));
                    }
                }

                let update_row = UpdateChannelRow {
                    title: update.title,
                    creator_id: update.creator_id,
                    channel_type: update
                        .channel_type
                        .map(channel_type_to_db)
                        .map(|value| value.to_string()),
                    username: if update.clear_username.unwrap_or(false) {
                        Some(None)
                    } else {
                        update.username.map(Some)
                    },
                    photo_id: update.photo_id,
                    about: update.about,
                    slowmode_seconds: update.slowmode_seconds,
                    forum_enabled: update.forum_enabled,
                    antispam_enabled: update.antispam_enabled,
                    join_request_required: update.join_request_required,
                    admin_rights_default: update.admin_rights_default,
                    banned_rights_default: update.banned_rights_default,
                    updated_at: Some(Utc::now()),
                };

                let updated = diesel::update(
                    channels::table
                        .filter(channels::id.eq(id_value))
                        .filter(channels::deleted_at.is_null()),
                )
                .set(update_row)
                .get_result::<ChannelRow>(&mut conn)
                .optional()?;

                match updated {
                    Some(row) => to_channel_entity(row),
                    None => Err(RepositoryError::NotFound(format!(
                        "channel {} not found",
                        id_value
                    ))),
                }
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn soft_delete(&self, id_value: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("channel_repository.diesel.soft_delete", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let now = Utc::now();

                let affected = diesel::update(
                    channels::table
                        .filter(channels::id.eq(id_value))
                        .filter(channels::deleted_at.is_null()),
                )
                .set((
                    channels::deleted_at.eq(Some(crate::db_types::as_db_time(now))),
                    channels::updated_at.eq(crate::db_types::as_db_time(now)),
                ))
                .execute(&mut conn)?;

                if affected == 0 {
                    return Err(RepositoryError::NotFound(format!(
                        "channel {} not found",
                        id_value
                    )));
                }

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn username_exists(&self, username: &str) -> Result<bool, RepositoryError> {
        let username = username.to_string();
        self.observe_slow_query("channel_repository.diesel.username_exists", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                if is_blocked_public_username(&username) {
                    return Ok(true);
                }

                let mut conn = pool.get()?;
                username_conflict(&mut conn, &username, None)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn increment_pts(&self, channel_id_value: i64) -> Result<i64, RepositoryError> {
        self.observe_slow_query("channel_repository.diesel.increment_pts", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let affected = diesel::update(
                    channels::table
                        .filter(channels::id.eq(channel_id_value))
                        .filter(channels::deleted_at.is_null()),
                )
                .set((
                    channels::pts.eq(channels::pts + 1),
                    channels::updated_at.eq(crate::db_types::as_db_time(Utc::now())),
                ))
                .execute(&mut conn)?;

                if affected == 0 {
                    return Err(RepositoryError::NotFound(format!(
                        "channel {} not found",
                        channel_id_value
                    )));
                }

                channels::table
                    .filter(channels::id.eq(channel_id_value))
                    .filter(channels::deleted_at.is_null())
                    .select(channels::pts)
                    .first::<i64>(&mut conn)
                    .map_err(RepositoryError::from)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update_participant_count(
        &self,
        channel_id_value: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe_slow_query(
            "channel_repository.diesel.update_participant_count",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let current = channels::table
                        .filter(channels::id.eq(channel_id_value))
                        .filter(channels::deleted_at.is_null())
                        .select(channels::participant_count)
                        .first::<i32>(&mut conn)
                        .optional()?;

                    let Some(current_value) = current else {
                        return Err(RepositoryError::NotFound(format!(
                            "channel {} not found",
                            channel_id_value
                        )));
                    };

                    let new_count = current_value.saturating_add(delta).max(0);

                    diesel::update(channels::table.filter(channels::id.eq(channel_id_value)))
                        .set((
                            channels::participant_count.eq(new_count),
                            channels::updated_at.eq(crate::db_types::as_db_time(Utc::now())),
                        ))
                        .execute(&mut conn)?;

                    Ok(new_count)
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn update_participant_count_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe_slow_query(
            "channel_repository.diesel.update_participant_count_for_app",
            async move {
                if app_id <= 0 || channel_id_value <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id and channel_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let current = channels::table
                        .filter(channels::app_id.eq(app_id))
                        .filter(channels::id.eq(channel_id_value))
                        .filter(channels::deleted_at.is_null())
                        .select(channels::participant_count)
                        .first::<i32>(&mut conn)
                        .optional()?;
                    let Some(current_value) = current else {
                        return Err(RepositoryError::NotFound(format!(
                            "channel {channel_id_value} not found"
                        )));
                    };
                    let new_count = current_value.saturating_add(delta).max(0);
                    diesel::update(
                        channels::table
                            .filter(channels::app_id.eq(app_id))
                            .filter(channels::id.eq(channel_id_value)),
                    )
                    .set((
                        channels::participant_count.eq(new_count),
                        channels::updated_at.eq(crate::db_types::as_db_time(Utc::now())),
                    ))
                    .execute(&mut conn)?;
                    Ok(new_count)
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn search(
        &self,
        query: &str,
        filter: ChannelFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        let query = query.to_string();
        self.observe_slow_query("channel_repository.diesel.search", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let search_term = query.trim().to_string();

                let mut count_query = channels::table
                    .filter(channels::deleted_at.is_null())
                    .into_boxed();

                if !search_term.is_empty() {
                    let pattern = format!("%{}%", escape_like_contains_pattern(&search_term));
                    count_query = count_query.filter(channels::title.like(pattern).escape('\\'));
                }

                if let Some(channel_type) = filter.channel_type {
                    count_query = count_query
                        .filter(channels::channel_type.eq(channel_type_to_db(channel_type)));
                }

                if let Some(creator_id) = filter.creator_id {
                    count_query = count_query.filter(channels::creator_id.eq(creator_id));
                }

                if let Some(forum_enabled) = filter.forum_enabled {
                    count_query = count_query.filter(channels::forum_enabled.eq(forum_enabled));
                }

                let username_filter = filter
                    .username
                    .clone()
                    .map(|v| normalize_public_username(&v));

                let total = count_query.count().get_result::<i64>(&mut conn)?;

                let (page, page_size, offset) = normalize_pagination(pagination);

                let mut list_query = channels::table
                    .filter(channels::deleted_at.is_null())
                    .into_boxed();

                if !search_term.is_empty() {
                    let pattern = format!("%{}%", escape_like_contains_pattern(&search_term));
                    list_query = list_query.filter(channels::title.like(pattern).escape('\\'));
                }

                if let Some(channel_type) = filter.channel_type {
                    list_query = list_query
                        .filter(channels::channel_type.eq(channel_type_to_db(channel_type)));
                }

                if let Some(creator_id) = filter.creator_id {
                    list_query = list_query.filter(channels::creator_id.eq(creator_id));
                }

                if let Some(forum_enabled) = filter.forum_enabled {
                    list_query = list_query.filter(channels::forum_enabled.eq(forum_enabled));
                }

                let rows = list_query
                    .order((channels::updated_at.desc(), channels::id.desc()))
                    .offset(offset)
                    .limit(page_size as i64)
                    .load::<ChannelRow>(&mut conn)?;

                let mut items = Vec::new();
                for row in rows {
                    if let Some(ref expected_username) = username_filter {
                        let matched = row
                            .username
                            .as_ref()
                            .map(|value| normalize_public_username(value) == *expected_username)
                            .unwrap_or(false);
                        if !matched {
                            continue;
                        }
                    }
                    items.push(to_channel_entity(row)?);
                }

                Ok(PagedResult {
                    items,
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
}

#[async_trait]
impl ChannelParticipantRepository for DieselChannelParticipantRepository {
    async fn add(
        &self,
        participant: NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, RepositoryError> {
        self.observe_slow_query("channel_participant_repository.diesel.add", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let channel_exists = channels::table
                    .filter(channels::id.eq(participant.channel_id))
                    .filter(channels::deleted_at.is_null())
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result::<bool>(&mut conn)?;

                if !channel_exists {
                    return Err(RepositoryError::NotFound(format!(
                        "channel {} not found",
                        participant.channel_id
                    )));
                }

                let row = NewChannelParticipantRow {
                    app_id: crate::config::get_default_app_id(),
                    channel_id: participant.channel_id,
                    user_id: participant.user_id,
                    role: channel_participant_role_to_db(participant.role).to_string(),
                    admin_rights: 0,
                    banned_rights: 0,
                    inviter_id: participant.inviter_id,
                    joined_at: Utc::now(),
                    banned_until: None,
                };

                // S4-C06/C07: participant row, member interval and member_revision commit together; the 201st chat
                // member triggers CutoverGroup in the same transaction.
                let inserted = conn.transaction::<_, RepositoryError, _>(|conn| {
                    let inserted = diesel::insert_into(channel_participants::table)
                        .values(row)
                        .get_result::<ChannelParticipantRow>(conn)?;
                    group_membership::member_joined_in_tx(
                        conn,
                        inserted.app_id,
                        GroupPeer::Channel(inserted.channel_id),
                        inserted.user_id,
                    )?;
                    Ok(inserted)
                })?;

                to_channel_participant_entity(inserted)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn add_for_app(
        &self,
        app_id: i64,
        participant: NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.add_for_app",
            async move {
                if app_id <= 0 || participant.channel_id <= 0 || participant.user_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, channel_id, and user_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let channel_exists = channels::table
                        .filter(channels::app_id.eq(app_id))
                        .filter(channels::id.eq(participant.channel_id))
                        .filter(channels::deleted_at.is_null())
                        .select(diesel::dsl::count_star().gt(0))
                        .get_result::<bool>(&mut conn)?;
                    if !channel_exists {
                        return Err(RepositoryError::NotFound(format!(
                            "channel {} not found",
                            participant.channel_id
                        )));
                    }
                    let row = NewChannelParticipantRow {
                        app_id,
                        channel_id: participant.channel_id,
                        user_id: participant.user_id,
                        role: channel_participant_role_to_db(participant.role).to_string(),
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: participant.inviter_id,
                        joined_at: Utc::now(),
                        banned_until: None,
                    };
                    // S4-C06/C07: participant row, member interval and member_revision commit together; the 201st chat
                    // member triggers CutoverGroup in the same transaction.
                    let inserted = conn.transaction::<_, RepositoryError, _>(|conn| {
                        let inserted = diesel::insert_into(channel_participants::table)
                            .values(row)
                            .get_result::<ChannelParticipantRow>(conn)?;
                        group_membership::member_joined_in_tx(
                            conn,
                            inserted.app_id,
                            GroupPeer::Channel(inserted.channel_id),
                            inserted.user_id,
                        )?;
                        Ok(inserted)
                    })?;
                    to_channel_participant_entity(inserted)
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn remove(
        &self,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query("channel_participant_repository.diesel.remove", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                // S4-C07: closing the member interval commits with the participant row removal.
                conn.transaction::<_, RepositoryError, _>(|conn| {
                    group_membership::member_left_in_tx(
                        conn,
                        crate::config::get_default_app_id(),
                        GroupPeer::Channel(channel_id_value),
                        user_id_value,
                        false,
                    )?;
                    let _ = diesel::delete(
                        channel_participants::table
                            .filter(channel_participants::channel_id.eq(channel_id_value))
                            .filter(channel_participants::user_id.eq(user_id_value)),
                    )
                    .execute(conn)?;
                    Ok(())
                })
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn remove_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.remove_for_app",
            async move {
                if app_id <= 0 || channel_id_value <= 0 || user_id_value <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, channel_id, and user_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    // S4-C07: closing the member interval commits with the participant row removal.
                    conn.transaction::<_, RepositoryError, _>(|conn| {
                        group_membership::member_left_in_tx(
                            conn,
                            app_id,
                            GroupPeer::Channel(channel_id_value),
                            user_id_value,
                            false,
                        )?;
                        diesel::delete(
                            channel_participants::table
                                .filter(channel_participants::app_id.eq(app_id))
                                .filter(channel_participants::channel_id.eq(channel_id_value))
                                .filter(channel_participants::user_id.eq(user_id_value)),
                        )
                        .execute(conn)?;
                        Ok(())
                    })
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn get(
        &self,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query("channel_participant_repository.diesel.get", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let row = channel_participants::table
                    .filter(channel_participants::channel_id.eq(channel_id_value))
                    .filter(channel_participants::user_id.eq(user_id_value))
                    .first::<ChannelParticipantRow>(&mut conn)
                    .optional()?;

                row.map(to_channel_participant_entity).transpose()
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn get_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.get_for_app",
            async move {
                if app_id <= 0 || channel_id_value <= 0 || user_id_value <= 0 {
                    return Ok(None);
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let row = channel_participants::table
                        .filter(channel_participants::app_id.eq(app_id))
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .filter(channel_participants::user_id.eq(user_id_value))
                        .first::<ChannelParticipantRow>(&mut conn)
                        .optional()?;
                    row.map(to_channel_participant_entity).transpose()
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn list_by_channel(
        &self,
        channel_id_value: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.list_by_channel",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let total = channel_participants::table
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .count()
                        .get_result::<i64>(&mut conn)?;

                    let (page, page_size, offset) = normalize_pagination(pagination);

                    let rows = channel_participants::table
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .order(channel_participants::joined_at.asc())
                        .offset(offset)
                        .limit(page_size as i64)
                        .load::<ChannelParticipantRow>(&mut conn)?;

                    let mut items = Vec::with_capacity(rows.len());
                    for row in rows {
                        items.push(to_channel_participant_entity(row)?);
                    }

                    Ok(PagedResult {
                        items,
                        total,
                        page,
                        page_size,
                    })
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn list_by_channel_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.list_by_channel_for_app",
            async move {
                if app_id <= 0 || channel_id_value <= 0 {
                    return Ok(PagedResult::new(Vec::new(), 0, &pagination));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let total = channel_participants::table
                        .filter(channel_participants::app_id.eq(app_id))
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .count()
                        .get_result::<i64>(&mut conn)?;
                    let (page, page_size, offset) = normalize_pagination(pagination);
                    let rows = channel_participants::table
                        .filter(channel_participants::app_id.eq(app_id))
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .order(channel_participants::joined_at.asc())
                        .offset(offset)
                        .limit(page_size as i64)
                        .load::<ChannelParticipantRow>(&mut conn)?;
                    Ok(PagedResult {
                        items: rows
                            .into_iter()
                            .map(to_channel_participant_entity)
                            .collect::<Result<Vec<_>, _>>()?,
                        total,
                        page,
                        page_size,
                    })
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn list_by_user(
        &self,
        user_id_value: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.list_by_user",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let total = channel_participants::table
                        .filter(channel_participants::user_id.eq(user_id_value))
                        .filter(channel_participants::role.ne("banned"))
                        .count()
                        .get_result::<i64>(&mut conn)?;

                    let (page, page_size, offset) = normalize_pagination(pagination);

                    let rows = channel_participants::table
                        .filter(channel_participants::user_id.eq(user_id_value))
                        .filter(channel_participants::role.ne("banned"))
                        .order(channel_participants::joined_at.desc())
                        .offset(offset)
                        .limit(page_size as i64)
                        .load::<ChannelParticipantRow>(&mut conn)?;

                    let mut items = Vec::with_capacity(rows.len());
                    for row in rows {
                        items.push(to_channel_participant_entity(row)?);
                    }

                    Ok(PagedResult {
                        items,
                        total,
                        page,
                        page_size,
                    })
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn list_by_user_for_app(
        &self,
        app_id: i64,
        user_id_value: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.list_by_user_for_app",
            async move {
                if app_id <= 0 || user_id_value <= 0 {
                    return Ok(PagedResult::new(Vec::new(), 0, &pagination));
                }
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let base = channel_participants::app_id
                        .eq(app_id)
                        .and(channel_participants::user_id.eq(user_id_value))
                        .and(channel_participants::role.ne("banned"));
                    let total = channel_participants::table
                        .filter(base.clone())
                        .count()
                        .get_result::<i64>(&mut conn)?;
                    let (page, page_size, offset) = normalize_pagination(pagination);
                    let rows = channel_participants::table
                        .filter(base)
                        .order(channel_participants::joined_at.desc())
                        .offset(offset)
                        .limit(page_size as i64)
                        .load::<ChannelParticipantRow>(&mut conn)?;
                    Ok(PagedResult {
                        items: rows
                            .into_iter()
                            .map(to_channel_participant_entity)
                            .collect::<Result<Vec<_>, _>>()?,
                        total,
                        page,
                        page_size,
                    })
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn count(&self, channel_id_value: i64) -> Result<i64, RepositoryError> {
        self.observe_slow_query("channel_participant_repository.diesel.count", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let count = channel_participants::table
                    .filter(channel_participants::channel_id.eq(channel_id_value))
                    .filter(channel_participants::role.ne("banned"))
                    .count()
                    .get_result::<i64>(&mut conn)?;
                Ok(count)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn count_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
    ) -> Result<i64, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.count_for_app",
            async move {
                if app_id <= 0 || channel_id_value <= 0 {
                    return Ok(0);
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    channel_participants::table
                        .filter(channel_participants::app_id.eq(app_id))
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .filter(channel_participants::role.ne("banned"))
                        .count()
                        .get_result::<i64>(&mut conn)
                        .map_err(RepositoryError::from)
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn update_role(
        &self,
        channel_id_value: i64,
        user_id_value: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.update_role",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let target = channel_participants::table
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .filter(channel_participants::user_id.eq(user_id_value));

                    let affected = if role == ChannelParticipantRole::Banned {
                        diesel::update(target)
                            .set((
                                channel_participants::role.eq(channel_participant_role_to_db(role)),
                                channel_participants::admin_rights.eq(admin_rights),
                                channel_participants::banned_rights.eq(banned_rights),
                            ))
                            .execute(&mut conn)?
                    } else {
                        let clear_banned_until =
                            channel_participants::banned_until
                                .eq::<Option<chrono::DateTime<chrono::Utc>>>(None);

                        diesel::update(target)
                            .set((
                                channel_participants::role.eq(channel_participant_role_to_db(role)),
                                channel_participants::admin_rights.eq(admin_rights),
                                channel_participants::banned_rights.eq(banned_rights),
                                clear_banned_until,
                            ))
                            .execute(&mut conn)?
                    };

                    if affected == 0 {
                        return Err(RepositoryError::NotFound(format!(
                            "channel participant ({}, {}) not found",
                            channel_id_value, user_id_value
                        )));
                    }

                    Ok(())
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn update_role_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        user_id_value: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.update_role_for_app",
            async move {
                if app_id <= 0 || channel_id_value <= 0 || user_id_value <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, channel_id, and user_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let target = channel_participants::table
                        .filter(channel_participants::app_id.eq(app_id))
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .filter(channel_participants::user_id.eq(user_id_value));
                    let affected = if role == ChannelParticipantRole::Banned {
                        diesel::update(target)
                            .set((
                                channel_participants::role.eq(channel_participant_role_to_db(role)),
                                channel_participants::admin_rights.eq(admin_rights),
                                channel_participants::banned_rights.eq(banned_rights),
                            ))
                            .execute(&mut conn)?
                    } else {
                        let clear_banned_until =
                            channel_participants::banned_until
                                .eq::<Option<chrono::DateTime<chrono::Utc>>>(None);
                        diesel::update(target)
                            .set((
                                channel_participants::role.eq(channel_participant_role_to_db(role)),
                                channel_participants::admin_rights.eq(admin_rights),
                                channel_participants::banned_rights.eq(banned_rights),
                                clear_banned_until,
                            ))
                            .execute(&mut conn)?
                    };
                    if affected == 0 {
                        return Err(RepositoryError::NotFound(format!(
                            "channel participant ({channel_id_value}, {user_id_value}) not found"
                        )));
                    }
                    Ok(())
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn set_banned(
        &self,
        channel_id_value: i64,
        user_id_value: i64,
        banned_rights: i64,
        banned_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.set_banned",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let existing = channel_participants::table
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .filter(channel_participants::user_id.eq(user_id_value))
                        .select(diesel::dsl::count_star().gt(0))
                        .get_result::<bool>(&mut conn)?;

                    if existing {
                        if banned_rights == 0 && banned_until.is_none() {
                            let clear_banned_until = channel_participants::banned_until
                                .eq::<Option<chrono::DateTime<chrono::Utc>>>(None);

                            diesel::update(
                                channel_participants::table
                                    .filter(channel_participants::channel_id.eq(channel_id_value))
                                    .filter(channel_participants::user_id.eq(user_id_value)),
                            )
                            .set((
                                channel_participants::role.eq("subscriber"),
                                channel_participants::banned_rights.eq(0_i64),
                                clear_banned_until,
                            ))
                            .execute(&mut conn)?;
                        } else {
                            let db_banned_until = banned_until.map(crate::db_types::as_db_time);
                            diesel::update(
                                channel_participants::table
                                    .filter(channel_participants::channel_id.eq(channel_id_value))
                                    .filter(channel_participants::user_id.eq(user_id_value)),
                            )
                            .set((
                                channel_participants::role.eq("banned"),
                                channel_participants::banned_rights.eq(banned_rights),
                                channel_participants::banned_until.eq(db_banned_until),
                            ))
                            .execute(&mut conn)?;
                        }
                        return Ok(());
                    }

                    if banned_rights == 0 && banned_until.is_none() {
                        return Ok(());
                    }

                    let row = NewChannelParticipantRow {
                        app_id: crate::config::get_default_app_id(),
                        channel_id: channel_id_value,
                        user_id: user_id_value,
                        role: "banned".to_string(),
                        admin_rights: 0,
                        banned_rights,
                        inviter_id: None,
                        joined_at: Utc::now(),
                        banned_until,
                    };

                    diesel::insert_into(channel_participants::table)
                        .values(row)
                        .execute(&mut conn)?;

                    Ok(())
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn set_banned_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        user_id_value: i64,
        banned_rights: i64,
        banned_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.set_banned_for_app",
            async move {
                if app_id <= 0 || channel_id_value <= 0 || user_id_value <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, channel_id, and user_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let target = channel_participants::table
                        .filter(channel_participants::app_id.eq(app_id))
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .filter(channel_participants::user_id.eq(user_id_value));
                    let exists = target
                        .select(diesel::dsl::count_star().gt(0))
                        .get_result::<bool>(&mut conn)?;
                    if exists {
                        if banned_rights == 0 && banned_until.is_none() {
                            let clear_banned_until = channel_participants::banned_until
                                .eq::<Option<chrono::DateTime<chrono::Utc>>>(None);
                            diesel::update(target)
                                .set((
                                    channel_participants::role.eq("subscriber"),
                                    channel_participants::banned_rights.eq(0_i64),
                                    clear_banned_until,
                                ))
                                .execute(&mut conn)?;
                        } else {
                            diesel::update(target)
                                .set((
                                    channel_participants::role.eq("banned"),
                                    channel_participants::banned_rights.eq(banned_rights),
                                    channel_participants::banned_until
                                        .eq(banned_until.map(crate::db_types::as_db_time)),
                                ))
                                .execute(&mut conn)?;
                        }
                        return Ok(());
                    }
                    if banned_rights == 0 && banned_until.is_none() {
                        return Ok(());
                    }
                    diesel::insert_into(channel_participants::table)
                        .values(NewChannelParticipantRow {
                            app_id,
                            channel_id: channel_id_value,
                            user_id: user_id_value,
                            role: "banned".to_string(),
                            admin_rights: 0,
                            banned_rights,
                            inviter_id: None,
                            joined_at: Utc::now(),
                            banned_until,
                        })
                        .execute(&mut conn)?;
                    Ok(())
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }

    async fn is_member(
        &self,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.is_member",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let role = channel_participants::table
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .filter(channel_participants::user_id.eq(user_id_value))
                        .select(channel_participants::role)
                        .first::<String>(&mut conn)
                        .optional()?;

                    Ok(role.map(|v| v != "banned").unwrap_or(false))
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn is_member_for_app(
        &self,
        app_id: i64,
        channel_id_value: i64,
        user_id_value: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.diesel.is_member_for_app",
            async move {
                if app_id <= 0 || channel_id_value <= 0 || user_id_value <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, channel_id, and user_id must be positive".to_string(),
                    ));
                }
                let pool = self.pool.clone();
                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;
                    let role = channel_participants::table
                        .filter(channel_participants::app_id.eq(app_id))
                        .filter(channel_participants::channel_id.eq(channel_id_value))
                        .filter(channel_participants::user_id.eq(user_id_value))
                        .select(channel_participants::role)
                        .first::<String>(&mut conn)
                        .optional()?;
                    Ok(role.map(|value| value != "banned").unwrap_or(false))
                })
                .await
                .map_err(|error| RepositoryError::Internal(error.to_string()))?
            },
        )
        .await
    }
}

#[async_trait]
impl ForumTopicRepository for DieselForumTopicRepository {
    async fn find_by_id(&self, id_value: i64) -> Result<Option<ForumTopicEntity>, RepositoryError> {
        self.observe_slow_query("forum_topic_repository.diesel.find_by_id", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let row = forum_topics::table
                    .filter(forum_topics::id.eq(id_value))
                    .first::<ForumTopicRow>(&mut conn)
                    .optional()?;

                Ok(row.map(to_forum_topic_entity))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn create(
        &self,
        topic: NewForumTopicEntity,
    ) -> Result<ForumTopicEntity, RepositoryError> {
        self.observe_slow_query("forum_topic_repository.diesel.create", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let channel_exists = channels::table
                    .filter(channels::id.eq(topic.channel_id))
                    .filter(channels::deleted_at.is_null())
                    .select(diesel::dsl::count_star().gt(0))
                    .get_result::<bool>(&mut conn)?;

                if !channel_exists {
                    return Err(RepositoryError::NotFound(format!(
                        "channel {} not found",
                        topic.channel_id
                    )));
                }

                let now = Utc::now();
                let row = NewForumTopicRow {
                    app_id: crate::config::get_default_app_id(),
                    channel_id: topic.channel_id,
                    title: topic.title,
                    icon_color: topic.icon_color,
                    icon_emoji_id: topic.icon_emoji_id,
                    creator_id: topic.creator_id,
                    pinned: false,
                    closed: false,
                    message_count: 0,
                    last_message_id: None,
                    created_at: now,
                    updated_at: now,
                };

                let inserted = diesel::insert_into(forum_topics::table)
                    .values(row)
                    .get_result::<ForumTopicRow>(&mut conn)?;

                Ok(to_forum_topic_entity(inserted))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update(
        &self,
        id_value: i64,
        update: UpdateForumTopicEntity,
    ) -> Result<ForumTopicEntity, RepositoryError> {
        self.observe_slow_query("forum_topic_repository.diesel.update", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let update_row = UpdateForumTopicRow {
                    title: update.title,
                    icon_color: update.icon_color,
                    icon_emoji_id: update.icon_emoji_id,
                    pinned: update.pinned,
                    closed: update.closed,
                    updated_at: Some(Utc::now()),
                };

                let updated =
                    diesel::update(forum_topics::table.filter(forum_topics::id.eq(id_value)))
                        .set(update_row)
                        .get_result::<ForumTopicRow>(&mut conn)
                        .optional()?;

                match updated {
                    Some(row) => Ok(to_forum_topic_entity(row)),
                    None => Err(RepositoryError::NotFound(format!(
                        "forum topic {} not found",
                        id_value
                    ))),
                }
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn delete(&self, id_value: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("forum_topic_repository.diesel.delete", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let affected =
                    diesel::delete(forum_topics::table.filter(forum_topics::id.eq(id_value)))
                        .execute(&mut conn)?;
                if affected == 0 {
                    return Err(RepositoryError::NotFound(format!(
                        "forum topic {} not found",
                        id_value
                    )));
                }
                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list_by_channel(
        &self,
        channel_id_value: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ForumTopicEntity>, RepositoryError> {
        self.observe_slow_query(
            "forum_topic_repository.diesel.list_by_channel",
            async move {
                let pool = self.pool.clone();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let total = forum_topics::table
                        .filter(forum_topics::channel_id.eq(channel_id_value))
                        .count()
                        .get_result::<i64>(&mut conn)?;

                    let (page, page_size, offset) = normalize_pagination(pagination);

                    let rows = forum_topics::table
                        .filter(forum_topics::channel_id.eq(channel_id_value))
                        .order(forum_topics::id.asc())
                        .offset(offset)
                        .limit(page_size as i64)
                        .load::<ForumTopicRow>(&mut conn)?;

                    let items = rows.into_iter().map(to_forum_topic_entity).collect();

                    Ok(PagedResult {
                        items,
                        total,
                        page,
                        page_size,
                    })
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn count(&self, channel_id_value: i64) -> Result<i64, RepositoryError> {
        self.observe_slow_query("forum_topic_repository.diesel.count", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let count = forum_topics::table
                    .filter(forum_topics::channel_id.eq(channel_id_value))
                    .count()
                    .get_result::<i64>(&mut conn)?;
                Ok(count)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }
}
