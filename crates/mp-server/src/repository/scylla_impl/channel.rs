//! ScyllaDB Channel and ChannelParticipant repositories (native implementation)

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use std::sync::Arc;

use crate::repository::chat_channel_entities::{
    ChannelEntity, ChannelParticipantEntity, ChannelParticipantRole, ChannelType, NewChannelEntity,
    NewChannelParticipantEntity, UpdateChannelEntity,
};
use crate::repository::chat_channel_traits::{
    channel_participant_repository_slow_query_threshold, channel_repository_slow_query_threshold,
    log_channel_participant_repository_slow_operation, log_channel_repository_slow_operation,
    ChannelFilter, ChannelParticipantRepository, ChannelRepository,
};
use crate::repository::{PagedResult, Pagination, RepositoryError};

type ChannelCoreRow = (
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    i32,
    i64,
    i32,
    bool,
    bool,
    bool,
    Option<String>,
    i64,
    i64,
);

type ChannelMetaRow = (i64, DateTime<Utc>, DateTime<Utc>, Option<DateTime<Utc>>);

type ChannelParticipantRow = (
    i64,
    i64,
    String,
    i64,
    i64,
    Option<i64>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

type ChannelByUserRow = (i64, DateTime<Utc>);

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

#[derive(Clone)]
pub struct ScyllaChannelRepository {
    session: Arc<Session>,
}

#[derive(Clone)]
pub struct ScyllaChannelParticipantRepository {
    session: Arc<Session>,
}

fn normalize_public_username(username: &str) -> String {
    username.trim().to_ascii_lowercase()
}

fn is_blocked_public_username(username: &str) -> bool {
    let normalized = normalize_public_username(username);
    BLOCKED_USERNAMES
        .iter()
        .any(|blocked| *blocked == normalized)
}

impl ScyllaChannelRepository {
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
        log_channel_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            channel_repository_slow_query_threshold(),
        );
        result
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS channels (\
                    app_id bigint,\
                    id bigint,\
                    title text,\
                    channel_type text,\
                    username text,\
                    photo_id text,\
                    about text,\
                    creator_id bigint,\
                    participant_count int,\
                    pts bigint,\
                    slowmode_seconds int,\
                    forum_enabled boolean,\
                    antispam_enabled boolean,\
                    join_request_required boolean,\
                    invite_link text,\
                    admin_rights_default bigint,\
                    banned_rights_default bigint,\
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

    fn map_channel_type_to_db(channel_type: ChannelType) -> &'static str {
        match channel_type {
            ChannelType::Broadcast => "broadcast",
            ChannelType::Megagroup => "megagroup",
        }
    }

    fn map_channel_type_from_db(raw: &str) -> Result<ChannelType, RepositoryError> {
        match raw {
            "broadcast" => Ok(ChannelType::Broadcast),
            "megagroup" => Ok(ChannelType::Megagroup),
            other => Err(RepositoryError::Serialization(format!(
                "invalid channel_type: {}",
                other
            ))),
        }
    }

    fn merge_rows(
        core: ChannelCoreRow,
        meta: ChannelMetaRow,
    ) -> Result<ChannelEntity, RepositoryError> {
        Ok(ChannelEntity {
            id: core.0,
            title: core.1,
            channel_type: Self::map_channel_type_from_db(&core.2)?,
            username: core.3,
            photo_id: core.4,
            about: core.5,
            creator_id: core.6,
            participant_count: core.7,
            pts: core.8,
            slowmode_seconds: core.9,
            forum_enabled: core.10,
            antispam_enabled: core.11,
            join_request_required: core.12,
            invite_link: core.13,
            admin_rights_default: core.14,
            banned_rights_default: core.15,
            created_at: meta.1,
            updated_at: meta.2,
            deleted_at: meta.3,
        })
    }

    async fn get_raw(
        &self,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        self.init_schema().await?;
        let core_result = self
            .session
            .query_unpaged(
                "SELECT id, title, channel_type, username, photo_id, about, creator_id, participant_count, pts, slowmode_seconds, forum_enabled, antispam_enabled, join_request_required, invite_link, admin_rights_default, banned_rights_default FROM channels WHERE app_id = ? AND id = ?",
                (app_id, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let core_rows = core_result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let meta_result = self
            .session
            .query_unpaged(
                "SELECT id, created_at, updated_at, deleted_at FROM channels WHERE app_id = ? AND id = ?",
                (app_id, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let meta_rows = meta_result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let Some(core) = core_rows
            .maybe_first_row::<ChannelCoreRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        else {
            return Ok(None);
        };
        let Some(meta) = meta_rows
            .maybe_first_row::<ChannelMetaRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        else {
            return Ok(None);
        };
        Ok(Some(Self::merge_rows(core, meta)?))
    }

    async fn load_all_active(&self, app_id: i64) -> Result<Vec<ChannelEntity>, RepositoryError> {
        self.init_schema().await?;
        let core_result = self
            .session
            .query_unpaged(
                "SELECT id, title, channel_type, username, photo_id, about, creator_id, participant_count, pts, slowmode_seconds, forum_enabled, antispam_enabled, join_request_required, invite_link, admin_rights_default, banned_rights_default FROM channels WHERE app_id = ?",
                (app_id,),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let core_rows = core_result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let meta_result = self
            .session
            .query_unpaged(
                "SELECT id, created_at, updated_at, deleted_at FROM channels WHERE app_id = ?",
                (app_id,),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let meta_rows = meta_result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let mut meta_by_id = std::collections::HashMap::new();
        for row in meta_rows
            .rows::<ChannelMetaRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            meta_by_id.insert(row.0, row);
        }
        let mut items = Vec::new();
        for row in core_rows
            .rows::<ChannelCoreRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            let Some(meta) = meta_by_id.get(&row.0).cloned() else {
                continue;
            };
            let entity = Self::merge_rows(row, meta)?;
            if entity.deleted_at.is_none() {
                items.push(entity);
            }
        }
        Ok(items)
    }

    async fn username_conflict(
        &self,
        app_id: i64,
        username: &str,
        excluded_channel_id: Option<i64>,
    ) -> Result<bool, RepositoryError> {
        let normalized = normalize_public_username(username);
        let channels = self.load_all_active(app_id).await?;
        Ok(channels.into_iter().any(|channel| {
            if excluded_channel_id == Some(channel.id) {
                return false;
            }
            channel
                .username
                .as_deref()
                .map(|value| normalize_public_username(value) == normalized)
                .unwrap_or(false)
        }))
    }

    async fn save_channel(&self, channel: &ChannelEntity) -> Result<(), RepositoryError> {
        self.save_channel_for_app(crate::config::get_default_app_id(), channel)
            .await
    }

    async fn save_channel_for_app(
        &self,
        app_id: i64,
        channel: &ChannelEntity,
    ) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "INSERT INTO channels (app_id, id, title, channel_type, username, photo_id, about, creator_id, participant_count, pts, slowmode_seconds, forum_enabled, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (
                    app_id,
                    channel.id,
                    &channel.title,
                    Self::map_channel_type_to_db(channel.channel_type),
                    channel.username.clone(),
                    channel.photo_id.clone(),
                    channel.about.clone(),
                    channel.creator_id,
                    channel.participant_count,
                    channel.pts,
                    channel.slowmode_seconds,
                    channel.forum_enabled,
                    channel.created_at,
                    channel.updated_at,
                    channel.deleted_at,
                ),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        self.session
            .query_unpaged(
                "UPDATE channels SET antispam_enabled = ?, join_request_required = ?, invite_link = ?, admin_rights_default = ?, banned_rights_default = ? WHERE app_id = ? AND id = ?",
                (
                    channel.antispam_enabled,
                    channel.join_request_required,
                    channel.invite_link.clone(),
                    channel.admin_rights_default,
                    channel.banned_rights_default,
                    app_id,
                    channel.id,
                ),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(())
    }
}

impl ScyllaChannelParticipantRepository {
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
        log_channel_participant_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            channel_participant_repository_slow_query_threshold(),
        );
        result
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS channel_participants (\
                    app_id bigint,\
                    channel_id bigint,\
                    user_id bigint,\
                    role text,\
                    admin_rights bigint,\
                    banned_rights bigint,\
                    inviter_id bigint,\
                    joined_at timestamp,\
                    banned_until timestamp,\
                    PRIMARY KEY ((app_id, channel_id), user_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS channel_participants_by_user (\
                    app_id bigint,\
                    user_id bigint,\
                    channel_id bigint,\
                    joined_at timestamp,\
                    PRIMARY KEY ((app_id, user_id), channel_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    fn map_role_to_db(role: ChannelParticipantRole) -> &'static str {
        match role {
            ChannelParticipantRole::Subscriber => "subscriber",
            ChannelParticipantRole::Admin => "admin",
            ChannelParticipantRole::Creator => "creator",
            ChannelParticipantRole::Banned => "banned",
        }
    }

    fn map_role_from_db(raw: &str) -> Result<ChannelParticipantRole, RepositoryError> {
        match raw {
            "subscriber" => Ok(ChannelParticipantRole::Subscriber),
            "admin" => Ok(ChannelParticipantRole::Admin),
            "creator" => Ok(ChannelParticipantRole::Creator),
            "banned" => Ok(ChannelParticipantRole::Banned),
            other => Err(RepositoryError::Serialization(format!(
                "invalid channel participant role: {}",
                other
            ))),
        }
    }

    fn row_to_entity(
        row: ChannelParticipantRow,
    ) -> Result<ChannelParticipantEntity, RepositoryError> {
        Ok(ChannelParticipantEntity {
            channel_id: row.0,
            user_id: row.1,
            role: Self::map_role_from_db(&row.2)?,
            admin_rights: row.3,
            banned_rights: row.4,
            inviter_id: row.5,
            joined_at: row.6,
            banned_until: row.7,
        })
    }

    async fn get_raw(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until FROM channel_participants WHERE app_id = ? AND channel_id = ? AND user_id = ?",
                (app_id, channel_id, user_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        rows.maybe_first_row::<ChannelParticipantRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .map(Self::row_to_entity)
            .transpose()
    }

    async fn channel_exists(&self, app_id: i64, channel_id: i64) -> Result<bool, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT id, created_at, updated_at, deleted_at FROM channels WHERE app_id = ? AND id = ?",
                (app_id, channel_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let found = rows
            .maybe_first_row::<ChannelMetaRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .map(|x| x.3.is_none());
        Ok(found.unwrap_or(false))
    }
}

#[async_trait]
impl ChannelRepository for ScyllaChannelRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<ChannelEntity>, RepositoryError> {
        self.observe_slow_query("channel_repository.scylladb.find_by_id", async move {
            let app_id = crate::config::get_default_app_id();
            let found = self.get_raw(app_id, id).await?;
            Ok(found.filter(|channel| channel.deleted_at.is_none()))
        })
        .await
    }

    async fn find_by_id_for_app(
        &self,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_repository.scylladb.find_by_id_for_app",
            async move {
                if app_id <= 0 || id <= 0 {
                    return Ok(None);
                }
                Ok(self
                    .get_raw(app_id, id)
                    .await?
                    .filter(|channel| channel.deleted_at.is_none()))
            },
        )
        .await
    }

    async fn list_by_ids(&self, ids: &[i64]) -> Result<Vec<ChannelEntity>, RepositoryError> {
        let requested_ids = ids.to_vec();
        self.observe_slow_query("channel_repository.scylladb.list_by_ids", async move {
            let app_id = crate::config::get_default_app_id();
            if requested_ids.is_empty() {
                return Ok(Vec::new());
            }
            let mut by_id = std::collections::HashMap::new();
            for channel in self.load_all_active(app_id).await? {
                by_id.insert(channel.id, channel);
            }
            let mut seen_ids = std::collections::HashSet::new();
            let mut items = Vec::new();
            for id in &requested_ids {
                if !seen_ids.insert(*id) {
                    continue;
                }
                if let Some(channel) = by_id.get(id) {
                    items.push(channel.clone());
                }
            }
            Ok(items)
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
            "channel_repository.scylladb.list_by_ids_for_app",
            async move {
                if app_id <= 0 || requested_ids.is_empty() {
                    return Ok(Vec::new());
                }
                let mut by_id = std::collections::HashMap::new();
                for channel in self.load_all_active(app_id).await? {
                    by_id.insert(channel.id, channel);
                }
                let mut seen = std::collections::HashSet::new();
                Ok(requested_ids
                    .into_iter()
                    .filter(|id| seen.insert(*id))
                    .filter_map(|id| by_id.remove(&id))
                    .collect())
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
            "channel_repository.scylladb.list_by_creator_for_app",
            async move {
                if app_id <= 0 || creator_id <= 0 {
                    return Ok(PagedResult::new(Vec::new(), 0, &pagination));
                }
                let mut items = self
                    .load_all_active(app_id)
                    .await?
                    .into_iter()
                    .filter(|channel| channel.creator_id == creator_id)
                    .collect::<Vec<_>>();
                items.sort_by(|left, right| {
                    right
                        .updated_at
                        .cmp(&left.updated_at)
                        .then(right.id.cmp(&left.id))
                });
                let total = items.len() as i64;
                let page = pagination.page.max(1);
                let page_size = pagination.page_size.max(1);
                let offset = ((page - 1) * page_size) as usize;
                Ok(PagedResult {
                    items: items
                        .into_iter()
                        .skip(offset)
                        .take(page_size as usize)
                        .collect(),
                    total,
                    page,
                    page_size,
                })
            },
        )
        .await
    }

    async fn list_for_app(
        &self,
        app_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        self.observe_slow_query("channel_repository.scylladb.list_for_app", async move {
            if app_id <= 0 {
                return Ok(PagedResult::new(Vec::new(), 0, &pagination));
            }
            let mut items = self.load_all_active(app_id).await?;
            items.sort_by(|left, right| {
                right
                    .updated_at
                    .cmp(&left.updated_at)
                    .then(right.id.cmp(&left.id))
            });
            let total = items.len() as i64;
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let offset = ((page - 1) * page_size) as usize;
            Ok(PagedResult {
                items: items
                    .into_iter()
                    .skip(offset)
                    .take(page_size as usize)
                    .collect(),
                total,
                page,
                page_size,
            })
        })
        .await
    }

    async fn find_by_username(
        &self,
        username: &str,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        let username = username.to_string();
        self.observe_slow_query("channel_repository.scylladb.find_by_username", async move {
            let app_id = crate::config::get_default_app_id();
            let normalized = normalize_public_username(&username);
            for channel in self.load_all_active(app_id).await? {
                if channel
                    .username
                    .as_deref()
                    .map(|value| normalize_public_username(value) == normalized)
                    .unwrap_or(false)
                {
                    return Ok(Some(channel));
                }
            }
            Ok(None)
        })
        .await
    }

    async fn create(&self, channel: NewChannelEntity) -> Result<ChannelEntity, RepositoryError> {
        self.observe_slow_query("channel_repository.scylladb.create", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();

            if let Some(ref username) = channel.username {
                if is_blocked_public_username(username) {
                    return Err(RepositoryError::Validation(format!(
                        "channel username '{}' is blocked",
                        username
                    )));
                }
                if self.username_conflict(app_id, username, None).await? {
                    return Err(RepositoryError::AlreadyExists(format!(
                        "channel username '{}' already exists",
                        username
                    )));
                }
            }

            let now = Utc::now();
            let id = now.timestamp_micros();
            let entity = ChannelEntity {
                id,
                title: channel.title,
                channel_type: channel.channel_type,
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
                deleted_at: None,
            };

            self.save_channel(&entity).await?;
            Ok(entity)
        })
        .await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateChannelEntity,
    ) -> Result<ChannelEntity, RepositoryError> {
        self.observe_slow_query("channel_repository.scylladb.update", async move {
            let app_id = crate::config::get_default_app_id();
            let current = self
                .find_by_id(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound(format!("channel {} not found", id)))?;

            if let Some(ref username) = update.username {
                if is_blocked_public_username(username) {
                    return Err(RepositoryError::Validation(format!(
                        "channel username '{}' is blocked",
                        username
                    )));
                }
                if self.username_conflict(app_id, username, Some(id)).await? {
                    return Err(RepositoryError::AlreadyExists(format!(
                        "channel username '{}' already exists",
                        username
                    )));
                }
            }

            let next_username = if update.clear_username.unwrap_or(false) {
                None
            } else {
                update.username.or(current.username)
            };

            let next = ChannelEntity {
                id: current.id,
                title: update.title.unwrap_or(current.title),
                channel_type: update.channel_type.unwrap_or(current.channel_type),
                username: next_username,
                photo_id: update.photo_id.or(current.photo_id),
                about: update.about.or(current.about),
                creator_id: update.creator_id.unwrap_or(current.creator_id),
                participant_count: current.participant_count,
                pts: current.pts,
                slowmode_seconds: update.slowmode_seconds.unwrap_or(current.slowmode_seconds),
                forum_enabled: update.forum_enabled.unwrap_or(current.forum_enabled),
                antispam_enabled: update.antispam_enabled.unwrap_or(current.antispam_enabled),
                join_request_required: update
                    .join_request_required
                    .unwrap_or(current.join_request_required),
                invite_link: current.invite_link,
                admin_rights_default: update
                    .admin_rights_default
                    .unwrap_or(current.admin_rights_default),
                banned_rights_default: update
                    .banned_rights_default
                    .unwrap_or(current.banned_rights_default),
                created_at: current.created_at,
                updated_at: Utc::now(),
                deleted_at: None,
            };

            self.save_channel(&next).await?;
            Ok(next)
        })
        .await
    }

    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("channel_repository.scylladb.soft_delete", async move {
            let current = self
                .find_by_id(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound(format!("channel {} not found", id)))?;
            let now = Utc::now();
            self.save_channel(&ChannelEntity {
                updated_at: now,
                deleted_at: Some(now),
                ..current
            })
            .await?;
            Ok(())
        })
        .await
    }

    async fn username_exists(&self, username: &str) -> Result<bool, RepositoryError> {
        let username = username.to_string();
        self.observe_slow_query("channel_repository.scylladb.username_exists", async move {
            if is_blocked_public_username(&username) {
                return Ok(true);
            }
            let app_id = crate::config::get_default_app_id();
            self.username_conflict(app_id, &username, None).await
        })
        .await
    }

    async fn increment_pts(&self, channel_id: i64) -> Result<i64, RepositoryError> {
        self.observe_slow_query("channel_repository.scylladb.increment_pts", async move {
            let mut current = self.find_by_id(channel_id).await?.ok_or_else(|| {
                RepositoryError::NotFound(format!("channel {} not found", channel_id))
            })?;
            current.pts += 1;
            current.updated_at = Utc::now();
            self.save_channel(&current).await?;
            Ok(current.pts)
        })
        .await
    }

    async fn update_participant_count(
        &self,
        channel_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe_slow_query(
            "channel_repository.scylladb.update_participant_count",
            async move {
                let mut current = self.find_by_id(channel_id).await?.ok_or_else(|| {
                    RepositoryError::NotFound(format!("channel {} not found", channel_id))
                })?;
                current.participant_count = current.participant_count.saturating_add(delta).max(0);
                current.updated_at = Utc::now();
                self.save_channel(&current).await?;
                Ok(current.participant_count)
            },
        )
        .await
    }

    async fn update_participant_count_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe_slow_query(
            "channel_repository.scylladb.update_participant_count_for_app",
            async move {
                if app_id <= 0 || channel_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id and channel_id must be positive".to_string(),
                    ));
                }
                let mut current = self
                    .find_by_id_for_app(app_id, channel_id)
                    .await?
                    .ok_or_else(|| {
                        RepositoryError::NotFound(format!("channel {channel_id} not found"))
                    })?;
                current.participant_count = current.participant_count.saturating_add(delta).max(0);
                current.updated_at = Utc::now();
                self.save_channel_for_app(app_id, &current).await?;
                Ok(current.participant_count)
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
        self.observe_slow_query("channel_repository.scylladb.search", async move {
            let mut items = self
                .load_all_active(crate::config::get_default_app_id())
                .await?;
            let query_text = query.trim().to_ascii_lowercase();
            let username_filter = filter.username.as_deref().map(normalize_public_username);
            items.retain(|channel| {
                if let Some(channel_type) = filter.channel_type {
                    if channel.channel_type != channel_type {
                        return false;
                    }
                }
                if let Some(creator_id) = filter.creator_id {
                    if channel.creator_id != creator_id {
                        return false;
                    }
                }
                if let Some(forum_enabled) = filter.forum_enabled {
                    if channel.forum_enabled != forum_enabled {
                        return false;
                    }
                }
                if let Some(ref expected_username) = username_filter {
                    let matched = channel
                        .username
                        .as_deref()
                        .map(|value| normalize_public_username(value) == *expected_username)
                        .unwrap_or(false);
                    if !matched {
                        return false;
                    }
                }
                if query_text.is_empty() {
                    return true;
                }
                channel.title.to_ascii_lowercase().contains(&query_text)
            });
            items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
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
                Vec::new()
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
}

#[async_trait]
impl ChannelParticipantRepository for ScyllaChannelParticipantRepository {
    async fn add(
        &self,
        participant: NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, RepositoryError> {
        self.observe_slow_query("channel_participant_repository.scylladb.add", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();
            if !self.channel_exists(app_id, participant.channel_id).await? {
                return Err(RepositoryError::NotFound(format!(
                    "channel {} not found",
                    participant.channel_id
                )));
            }
            let now = Utc::now();
            self.session
                .query_unpaged(
                    "INSERT INTO channel_participants (app_id, channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        app_id,
                        participant.channel_id,
                        participant.user_id,
                        Self::map_role_to_db(participant.role),
                        0_i64,
                        0_i64,
                        participant.inviter_id,
                        now,
                        Option::<DateTime<Utc>>::None,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            self.session
                .query_unpaged(
                    "INSERT INTO channel_participants_by_user (app_id, user_id, channel_id, joined_at) VALUES (?, ?, ?, ?)",
                    (app_id, participant.user_id, participant.channel_id, now),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            Ok(ChannelParticipantEntity {
                channel_id: participant.channel_id,
                user_id: participant.user_id,
                role: participant.role,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: participant.inviter_id,
                joined_at: now,
                banned_until: None,
            })
        })
        .await
    }

    async fn add_for_app(
        &self,
        app_id: i64,
        participant: NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, RepositoryError> {
        self.observe_slow_query("channel_participant_repository.scylladb.add_for_app", async move {
            if app_id <= 0 || participant.channel_id <= 0 || participant.user_id <= 0 { return Err(RepositoryError::Validation("app_id, channel_id, and user_id must be positive".to_string())); }
            self.init_schema().await?;
            if !self.channel_exists(app_id, participant.channel_id).await? { return Err(RepositoryError::NotFound(format!("channel {} not found", participant.channel_id))); }
            let now = Utc::now();
            self.session.query_unpaged(
                "INSERT INTO channel_participants (app_id, channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (app_id, participant.channel_id, participant.user_id, Self::map_role_to_db(participant.role), 0_i64, 0_i64, participant.inviter_id, now, Option::<DateTime<Utc>>::None),
            ).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
            self.session.query_unpaged(
                "INSERT INTO channel_participants_by_user (app_id, user_id, channel_id, joined_at) VALUES (?, ?, ?, ?)",
                (app_id, participant.user_id, participant.channel_id, now),
            ).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
            Ok(ChannelParticipantEntity { channel_id: participant.channel_id, user_id: participant.user_id, role: participant.role, admin_rights: 0, banned_rights: 0, inviter_id: participant.inviter_id, joined_at: now, banned_until: None })
        }).await
    }

    async fn remove(&self, channel_id: i64, user_id: i64) -> Result<(), RepositoryError> {
        self.observe_slow_query("channel_participant_repository.scylladb.remove", async move {
            self.init_schema().await?;
            let app_id = crate::config::get_default_app_id();
            self.session
                .query_unpaged(
                    "DELETE FROM channel_participants WHERE app_id = ? AND channel_id = ? AND user_id = ?",
                    (app_id, channel_id, user_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            self.session
                .query_unpaged(
                    "DELETE FROM channel_participants_by_user WHERE app_id = ? AND user_id = ? AND channel_id = ?",
                    (app_id, user_id, channel_id),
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
        channel_id: i64,
        user_id: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query("channel_participant_repository.scylladb.remove_for_app", async move {
            if app_id <= 0 || channel_id <= 0 || user_id <= 0 { return Err(RepositoryError::Validation("app_id, channel_id, and user_id must be positive".to_string())); }
            self.init_schema().await?;
            self.session.query_unpaged("DELETE FROM channel_participants WHERE app_id = ? AND channel_id = ? AND user_id = ?", (app_id, channel_id, user_id)).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
            self.session.query_unpaged("DELETE FROM channel_participants_by_user WHERE app_id = ? AND user_id = ? AND channel_id = ?", (app_id, user_id, channel_id)).await.map_err(|error| RepositoryError::Query(error.to_string()))?;
            Ok(())
        }).await
    }

    async fn get(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query("channel_participant_repository.scylladb.get", async move {
            self.get_raw(crate::config::get_default_app_id(), channel_id, user_id)
                .await
        })
        .await
    }

    async fn get_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.get_for_app",
            async move {
                if app_id <= 0 {
                    return Ok(None);
                }
                self.get_raw(app_id, channel_id, user_id).await
            },
        )
        .await
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.list_by_channel",
            async move {
                self.init_schema().await?;
                let app_id = crate::config::get_default_app_id();
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until FROM channel_participants WHERE app_id = ? AND channel_id = ?",
                        (app_id, channel_id),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let mut items = Vec::new();
                for row in rows
                    .rows::<ChannelParticipantRow>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                {
                    let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                    items.push(Self::row_to_entity(row)?);
                }
                items.sort_by(|a, b| a.joined_at.cmp(&b.joined_at));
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
                    Vec::new()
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

    async fn list_by_channel_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.list_by_channel_for_app",
            async move {
                if app_id <= 0 || channel_id <= 0 {
                    return Ok(PagedResult::new(Vec::new(), 0, &pagination));
                }
                self.init_schema().await?;
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until FROM channel_participants WHERE app_id = ? AND channel_id = ?",
                        (app_id, channel_id),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                let mut items = rows
                    .rows::<ChannelParticipantRow>()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?
                    .map(|row| {
                        row.map_err(|error| RepositoryError::Query(error.to_string()))
                            .and_then(Self::row_to_entity)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                items.sort_by(|left, right| left.joined_at.cmp(&right.joined_at));

                let total = items.len() as i64;
                let page = pagination.page.max(1);
                let page_size = pagination.page_size.max(1);
                let offset = ((page - 1) * page_size) as usize;
                Ok(PagedResult {
                    items: items
                        .into_iter()
                        .skip(offset)
                        .take(page_size as usize)
                        .collect(),
                    total,
                    page,
                    page_size,
                })
            },
        )
        .await
    }

    async fn list_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.list_by_user",
            async move {
                self.init_schema().await?;
                let app_id = crate::config::get_default_app_id();
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT channel_id, joined_at FROM channel_participants_by_user WHERE app_id = ? AND user_id = ?",
                        (app_id, user_id),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                let mut ids = Vec::new();
                for row in rows
                    .rows::<ChannelByUserRow>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                {
                    ids.push(row.map_err(|e| RepositoryError::Query(e.to_string()))?);
                }
                ids.sort_by(|a, b| b.1.cmp(&a.1));
                let mut items = Vec::new();
                for (channel_id, _) in ids {
                    if let Some(entity) = self.get(channel_id, user_id).await? {
                        if entity.role != ChannelParticipantRole::Banned {
                            items.push(entity);
                        }
                    }
                }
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
                    Vec::new()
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

    async fn list_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.list_by_user_for_app",
            async move {
                if app_id <= 0 || user_id <= 0 {
                    return Ok(PagedResult::new(Vec::new(), 0, &pagination));
                }
                self.init_schema().await?;
                let result = self
                    .session
                    .query_unpaged(
                        "SELECT channel_id, joined_at FROM channel_participants_by_user WHERE app_id = ? AND user_id = ?",
                        (app_id, user_id),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                let mut ids = rows
                    .rows::<ChannelByUserRow>()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                ids.sort_by(|left, right| right.1.cmp(&left.1));
                let mut items = Vec::new();
                for (channel_id, _) in ids {
                    if let Some(entity) = self.get_for_app(app_id, channel_id, user_id).await? {
                        if entity.role != ChannelParticipantRole::Banned {
                            items.push(entity);
                        }
                    }
                }
                let total = items.len() as i64;
                let page = pagination.page.max(1);
                let page_size = pagination.page_size.max(1);
                let offset = ((page - 1) * page_size) as usize;
                Ok(PagedResult {
                    items: items
                        .into_iter()
                        .skip(offset)
                        .take(page_size as usize)
                        .collect(),
                    total,
                    page,
                    page_size,
                })
            },
        )
        .await
    }

    async fn count(&self, channel_id: i64) -> Result<i64, RepositoryError> {
        self.observe_slow_query("channel_participant_repository.scylladb.count", async move {
            let app_id = crate::config::get_default_app_id();
            let result = self
                .session
                .query_unpaged(
                    "SELECT channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until FROM channel_participants WHERE app_id = ? AND channel_id = ?",
                    (app_id, channel_id),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;
            let mut count = 0_i64;
            for row in rows
                .rows::<ChannelParticipantRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let entity =
                    Self::row_to_entity(row.map_err(|e| RepositoryError::Query(e.to_string()))?)?;
                if entity.role != ChannelParticipantRole::Banned {
                    count += 1;
                }
            }
            Ok(count)
        })
        .await
    }

    async fn count_for_app(&self, app_id: i64, channel_id: i64) -> Result<i64, RepositoryError> {
        Ok(self
            .list_by_channel_for_app(
                app_id,
                channel_id,
                Pagination {
                    page: 1,
                    page_size: u32::MAX,
                },
            )
            .await?
            .items
            .into_iter()
            .filter(|item| item.role != ChannelParticipantRole::Banned)
            .count() as i64)
    }

    async fn update_role(
        &self,
        channel_id: i64,
        user_id: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.update_role",
            async move {
                let app_id = crate::config::get_default_app_id();
                let Some(mut current) = self.get_raw(app_id, channel_id, user_id).await? else {
                    return Err(RepositoryError::NotFound(format!(
                        "channel participant ({}, {}) not found",
                        channel_id, user_id
                    )));
                };
                current.role = role;
                current.admin_rights = admin_rights;
                current.banned_rights = banned_rights;
                if role != ChannelParticipantRole::Banned {
                    current.banned_until = None;
                }
                self.session
                    .query_unpaged(
                        "INSERT INTO channel_participants (app_id, channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        (
                            app_id,
                            current.channel_id,
                            current.user_id,
                            Self::map_role_to_db(current.role),
                            current.admin_rights,
                            current.banned_rights,
                            current.inviter_id,
                            current.joined_at,
                            current.banned_until,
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
        channel_id: i64,
        user_id: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.update_role_for_app",
            async move {
                if app_id <= 0 || channel_id <= 0 || user_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, channel_id, and user_id must be positive".to_string(),
                    ));
                }
                let Some(mut current) = self.get_raw(app_id, channel_id, user_id).await? else {
                    return Err(RepositoryError::NotFound(format!(
                        "channel participant ({channel_id}, {user_id}) not found"
                    )));
                };
                current.role = role;
                current.admin_rights = admin_rights;
                current.banned_rights = banned_rights;
                if role != ChannelParticipantRole::Banned {
                    current.banned_until = None;
                }
                self.session
                    .query_unpaged(
                        "INSERT INTO channel_participants (app_id, channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        (app_id, current.channel_id, current.user_id, Self::map_role_to_db(current.role), current.admin_rights, current.banned_rights, current.inviter_id, current.joined_at, current.banned_until),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                Ok(())
            },
        )
        .await
    }

    async fn set_banned(
        &self,
        channel_id: i64,
        user_id: i64,
        banned_rights: i64,
        banned_until: Option<DateTime<Utc>>,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.set_banned",
            async move {
                let app_id = crate::config::get_default_app_id();
                if let Some(mut current) = self.get_raw(app_id, channel_id, user_id).await? {
                    if banned_rights == 0 && banned_until.is_none() {
                        current.role = ChannelParticipantRole::Subscriber;
                        current.banned_rights = 0;
                        current.banned_until = None;
                    } else {
                        current.role = ChannelParticipantRole::Banned;
                        current.banned_rights = banned_rights;
                        current.banned_until = banned_until;
                    }
                    self.session
                        .query_unpaged(
                            "INSERT INTO channel_participants (app_id, channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                            (
                                app_id,
                                current.channel_id,
                                current.user_id,
                                Self::map_role_to_db(current.role),
                                current.admin_rights,
                                current.banned_rights,
                                current.inviter_id,
                                current.joined_at,
                                current.banned_until,
                            ),
                        )
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;
                    return Ok(());
                }
                if banned_rights == 0 && banned_until.is_none() {
                    return Ok(());
                }
                let now = Utc::now();
                self.session
                    .query_unpaged(
                        "INSERT INTO channel_participants (app_id, channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        (
                            app_id,
                            channel_id,
                            user_id,
                            "banned",
                            0_i64,
                            banned_rights,
                            Option::<i64>::None,
                            now,
                            banned_until,
                        ),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                self.session
                    .query_unpaged(
                        "INSERT INTO channel_participants_by_user (app_id, user_id, channel_id, joined_at) VALUES (?, ?, ?, ?)",
                        (app_id, user_id, channel_id, now),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                Ok(())
            },
        )
        .await
    }

    async fn set_banned_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
        banned_rights: i64,
        banned_until: Option<DateTime<Utc>>,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.set_banned_for_app",
            async move {
                if app_id <= 0 || channel_id <= 0 || user_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, channel_id, and user_id must be positive".to_string(),
                    ));
                }
                if let Some(mut current) = self.get_raw(app_id, channel_id, user_id).await? {
                    if banned_rights == 0 && banned_until.is_none() {
                        current.role = ChannelParticipantRole::Subscriber;
                        current.banned_rights = 0;
                        current.banned_until = None;
                    } else {
                        current.role = ChannelParticipantRole::Banned;
                        current.banned_rights = banned_rights;
                        current.banned_until = banned_until;
                    }
                    self.session
                        .query_unpaged(
                            "INSERT INTO channel_participants (app_id, channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                            (app_id, current.channel_id, current.user_id, Self::map_role_to_db(current.role), current.admin_rights, current.banned_rights, current.inviter_id, current.joined_at, current.banned_until),
                        )
                        .await
                        .map_err(|error| RepositoryError::Query(error.to_string()))?;
                    return Ok(());
                }
                if banned_rights == 0 && banned_until.is_none() {
                    return Ok(());
                }
                let now = Utc::now();
                self.session
                    .query_unpaged(
                        "INSERT INTO channel_participants (app_id, channel_id, user_id, role, admin_rights, banned_rights, inviter_id, joined_at, banned_until) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        (app_id, channel_id, user_id, "banned", 0_i64, banned_rights, Option::<i64>::None, now, banned_until),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                self.session
                    .query_unpaged(
                        "INSERT INTO channel_participants_by_user (app_id, user_id, channel_id, joined_at) VALUES (?, ?, ?, ?)",
                        (app_id, user_id, channel_id, now),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                Ok(())
            },
        )
        .await
    }

    async fn is_member(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.is_member",
            async move {
                Ok(self
                    .get(channel_id, user_id)
                    .await?
                    .map(|entity| entity.role != ChannelParticipantRole::Banned)
                    .unwrap_or(false))
            },
        )
        .await
    }

    async fn is_member_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe_slow_query(
            "channel_participant_repository.scylladb.is_member_for_app",
            async move {
                if app_id <= 0 || channel_id <= 0 || user_id <= 0 {
                    return Err(RepositoryError::Validation(
                        "app_id, channel_id, and user_id must be positive".to_string(),
                    ));
                }
                Ok(self
                    .get_raw(app_id, channel_id, user_id)
                    .await?
                    .map(|participant| participant.role != ChannelParticipantRole::Banned)
                    .unwrap_or(false))
            },
        )
        .await
    }
}
