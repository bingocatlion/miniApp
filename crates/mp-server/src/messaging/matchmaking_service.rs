#![allow(dead_code)]

//! 组局 (Matchmaking) 服务
//!
//! 实现设计文档 §6 组局系统核心逻辑。
//!
//! ## 概述
//! 组局 = 在群聊中创建一个"开黑/拼车/桌游"等活动卡片，其他成员可以加入。
//! 组局数据存储在独立的 `matchmaking` 索引表中，通过 `(chat_id, message_id)` 关联群聊消息。
//!
//! ## 功能
//! - 创建组局（发送置顶卡片消息 + 写入索引）
//! - 加入/退出组局（席位管理）
//! - 查询组局列表（按游戏/状态/时间筛选）
//! - 201 人边界自动升级（群 → 超大群）
//! - 组局状态流转: Waiting → InProgress → Finished / Cancelled

use std::cmp::Ordering as CmpOrdering;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

use crate::messaging::matchmaking_discovery_config::{
    get_matchmaking_discovery_config, MatchmakingDiscoveryConfig, MatchmakingSortStrategy,
};
use crate::repository::chat_channel_entities::*;
use crate::repository::chat_channel_traits::*;
use crate::repository::traits::{PagedResult, Pagination};
use crate::repository::RepositoryError;

// ============================================================================
// 服务错误
// ============================================================================

/// 组局服务错误
#[derive(Debug, thiserror::Error)]
pub enum MatchmakingError {
    #[error("matchmaking not found: {0}")]
    NotFound(i64),

    #[error("matchmaking is full (seats: {filled}/{total})")]
    Full { filled: i32, total: i32 },

    #[error("invalid state transition: {from} → {to}")]
    InvalidTransition { from: String, to: String },

    #[error("permission denied: {0}")]
    PermissionDenied(String),

    #[error("validation error: {0}")]
    Validation(String),

    #[error("repository error: {0}")]
    Repository(#[from] RepositoryError),
}

// ============================================================================
// 创建请求
// ============================================================================

/// 创建组局请求
#[derive(Debug, Clone)]
pub struct CreateMatchmakingRequest {
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub start_time: Option<DateTime<Utc>>,
    pub total_seats: i32,
    pub chat_id: i64,
    pub creator_id: i64,
    pub template_id: Option<i64>,
    pub metadata: Option<serde_json::Value>,
}

/// 组局服务响应
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MatchmakingResponse {
    pub matchmaking: MatchmakingEntity,
    /// 如果触发了 201 人边界升级，返回 true
    pub upgraded_to_channel: bool,
}

fn generate_matchmaking_message_id() -> i64 {
    let nanos = Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let positive = nanos.saturating_abs();
    if positive == 0 {
        1
    } else {
        positive
    }
}

// ============================================================================
// 组局服务
// ============================================================================

/// 组局核心服务
///
/// 管理组局的完整生命周期:
/// 1. 创建组局 → 写入索引 + 发送置顶卡片
/// 2. 加入组局 → 席位递增 + 201人检查
/// 3. 退出组局 → 席位递减
/// 4. 状态流转 → Waiting → InProgress → Finished/Cancelled
pub struct MatchmakingService {
    matchmaking_repo: Arc<dyn MatchmakingRepository>,
    chat_repo: Arc<dyn ChatRepository>,
    chat_participant_repo: Arc<dyn ChatParticipantRepository>,
}

// ============================================================================
// In-memory Matchmaking Repository
// ============================================================================

#[derive(Default)]
struct InMemoryMatchmakingState {
    entities: HashMap<i64, MatchmakingEntity>,
}

/// 组局索引 InMemory 实现（用于本地运行与无数据库场景）。
#[derive(Default)]
pub struct InMemoryMatchmakingRepository {
    next_id: AtomicI64,
    state: RwLock<InMemoryMatchmakingState>,
}

impl InMemoryMatchmakingRepository {
    pub fn new() -> Self {
        Self {
            next_id: AtomicI64::new(1),
            state: RwLock::new(InMemoryMatchmakingState::default()),
        }
    }

    fn alloc_id(&self) -> i64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }
}

fn paginate_items<T>(items: Vec<T>, pagination: Pagination) -> PagedResult<T> {
    let total = items.len() as i64;
    let page = pagination.page.max(1);
    let page_size = pagination.page_size.max(1);
    let start = ((page - 1) * page_size) as usize;

    let page_items = if start >= items.len() {
        Vec::new()
    } else {
        items
            .into_iter()
            .skip(start)
            .take(page_size as usize)
            .collect()
    };

    PagedResult {
        items: page_items,
        total,
        page,
        page_size,
    }
}

#[async_trait::async_trait]
impl MatchmakingRepository for InMemoryMatchmakingRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<MatchmakingEntity>, RepositoryError> {
        let state = self.state.read().await;
        Ok(state.entities.get(&id).cloned())
    }

    async fn find_by_chat_message(
        &self,
        chat_id: i64,
        message_id: i64,
    ) -> Result<Option<MatchmakingEntity>, RepositoryError> {
        let state = self.state.read().await;
        Ok(state
            .entities
            .values()
            .find(|entity| entity.chat_id == chat_id && entity.message_id == message_id)
            .cloned())
    }

    async fn create(
        &self,
        entity: NewMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError> {
        let mut state = self.state.write().await;

        let duplicated = state.entities.values().any(|existing| {
            existing.chat_id == entity.chat_id && existing.message_id == entity.message_id
        });
        if duplicated {
            return Err(RepositoryError::AlreadyExists(format!(
                "matchmaking for ({}, {}) already exists",
                entity.chat_id, entity.message_id
            )));
        }

        let id = self.alloc_id();
        let now = Utc::now();
        let created = MatchmakingEntity {
            id,
            title: entity.title,
            game: entity.game,
            mode: entity.mode,
            rank: entity.rank,
            start_time: entity.start_time,
            total_seats: entity.total_seats,
            filled_seats: 1,
            chat_id: entity.chat_id,
            message_id: entity.message_id,
            status: MatchmakingStatus::Waiting,
            creator_id: entity.creator_id,
            template_id: entity.template_id,
            metadata: entity.metadata,
            created_at: now,
            updated_at: now,
        };

        state.entities.insert(id, created.clone());
        Ok(created)
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError> {
        let mut state = self.state.write().await;
        let entity = state
            .entities
            .get_mut(&id)
            .ok_or_else(|| RepositoryError::NotFound(format!("matchmaking {} not found", id)))?;

        if let Some(title) = update.title {
            entity.title = title;
        }
        if let Some(filled) = update.filled_seats {
            if filled < 0 || filled > entity.total_seats {
                return Err(RepositoryError::Validation(format!(
                    "invalid filled_seats: {} for total_seats {}",
                    filled, entity.total_seats
                )));
            }
            entity.filled_seats = filled;
        }
        if let Some(status) = update.status {
            entity.status = status;
        }
        if let Some(start_time) = update.start_time {
            entity.start_time = Some(start_time);
        }
        if let Some(metadata) = update.metadata {
            entity.metadata = Some(metadata);
        }

        entity.updated_at = Utc::now();
        Ok(entity.clone())
    }

    async fn search(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingEntity>, RepositoryError> {
        let state = self.state.read().await;
        let mut entities: Vec<_> = state.entities.values().cloned().collect();

        if let Some(game) = filter.game.as_ref() {
            let game = game.trim().to_ascii_lowercase();
            entities.retain(|entity| entity.game.to_ascii_lowercase().contains(&game));
        }

        if let Some(mode) = filter.mode.as_ref() {
            let mode = mode.trim().to_ascii_lowercase();
            entities.retain(|entity| {
                entity
                    .mode
                    .as_ref()
                    .map(|value| value.to_ascii_lowercase().contains(&mode))
                    .unwrap_or(false)
            });
        }

        if let Some(status) = filter.status {
            entities.retain(|entity| entity.status == status);
        }

        if let Some(creator_id) = filter.creator_id {
            entities.retain(|entity| entity.creator_id == creator_id);
        }

        if let Some(after) = filter.start_time_after {
            entities.retain(|entity| {
                entity
                    .start_time
                    .map(|value| value >= after)
                    .unwrap_or(false)
            });
        }

        if let Some(before) = filter.start_time_before {
            entities.retain(|entity| {
                entity
                    .start_time
                    .map(|value| value <= before)
                    .unwrap_or(false)
            });
        }

        if let Some(has_open_seats) = filter.has_open_seats {
            entities.retain(|entity| {
                let open = entity.filled_seats < entity.total_seats;
                open == has_open_seats
            });
        }

        entities.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.id.cmp(&left.id))
        });

        Ok(paginate_items(entities, pagination))
    }

    async fn increment_seats(&self, id: i64) -> Result<i32, RepositoryError> {
        let mut state = self.state.write().await;
        let entity = state
            .entities
            .get_mut(&id)
            .ok_or_else(|| RepositoryError::NotFound(format!("matchmaking {} not found", id)))?;

        if entity.filled_seats >= entity.total_seats {
            return Err(RepositoryError::Validation(format!(
                "matchmaking {} is full",
                id
            )));
        }

        entity.filled_seats += 1;
        entity.updated_at = Utc::now();
        Ok(entity.filled_seats)
    }

    async fn decrement_seats(&self, id: i64) -> Result<i32, RepositoryError> {
        let mut state = self.state.write().await;
        let entity = state
            .entities
            .get_mut(&id)
            .ok_or_else(|| RepositoryError::NotFound(format!("matchmaking {} not found", id)))?;

        if entity.filled_seats <= 0 {
            return Err(RepositoryError::Validation(format!(
                "matchmaking {} has no occupied seats",
                id
            )));
        }

        entity.filled_seats -= 1;
        entity.updated_at = Utc::now();
        Ok(entity.filled_seats)
    }
}

impl MatchmakingService {
    pub fn new(
        matchmaking_repo: Arc<dyn MatchmakingRepository>,
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    ) -> Self {
        Self {
            matchmaking_repo,
            chat_repo,
            chat_participant_repo,
        }
    }

    /// 创建组局
    ///
    /// 流程:
    /// 1. 校验参数（title 非空、total_seats ≥ 2、chat 存在）
    /// 2. 创建 MatchmakingEntity（状态 = Waiting, filled_seats = 1 含 creator）
    /// 3. 生成可追踪 message_id（后续可由真实消息发送流程覆盖）
    /// 4. 返回创建结果
    pub async fn create(
        &self,
        req: CreateMatchmakingRequest,
    ) -> Result<MatchmakingResponse, MatchmakingError> {
        // ---- 参数校验 ----
        if req.title.trim().is_empty() {
            return Err(MatchmakingError::Validation("title cannot be empty".into()));
        }
        if req.game.trim().is_empty() {
            return Err(MatchmakingError::Validation("game cannot be empty".into()));
        }
        if req.total_seats < 2 {
            return Err(MatchmakingError::Validation(
                "total_seats must be >= 2".into(),
            ));
        }
        if req.total_seats > 200 {
            return Err(MatchmakingError::Validation(
                "total_seats cannot exceed 200 (群聊上限)".into(),
            ));
        }

        // 检查群聊是否存在
        let chat = self
            .chat_repo
            .find_by_id(req.chat_id)
            .await?
            .ok_or_else(|| {
                MatchmakingError::Validation(format!("chat {} not found", req.chat_id))
            })?;

        if chat.deleted_at.is_some() {
            return Err(MatchmakingError::Validation("chat is deleted".into()));
        }

        // 检查 creator 是否群成员
        let is_member = self
            .chat_participant_repo
            .is_member(req.chat_id, req.creator_id)
            .await?;
        if !is_member {
            return Err(MatchmakingError::PermissionDenied(
                "creator is not a member of the chat".into(),
            ));
        }

        // ---- 创建索引 ----
        // 先生成本地 message_id，后续可由真实消息发送流程回填。
        let generated_message_id = generate_matchmaking_message_id();
        let new_entity = NewMatchmakingEntity {
            title: req.title,
            game: req.game,
            mode: req.mode,
            rank: req.rank,
            start_time: req.start_time,
            total_seats: req.total_seats,
            chat_id: req.chat_id,
            message_id: generated_message_id,
            creator_id: req.creator_id,
            template_id: req.template_id,
            metadata: req.metadata,
        };

        let entity = self.matchmaking_repo.create(new_entity).await?;

        info!(
            matchmaking_id = entity.id,
            chat_id = entity.chat_id,
            game = %entity.game,
            total_seats = entity.total_seats,
            "matchmaking created"
        );

        Ok(MatchmakingResponse {
            matchmaking: entity,
            upgraded_to_channel: false,
        })
    }

    /// 加入组局
    ///
    /// 流程:
    /// 1. 检查组局状态 == Waiting
    /// 2. 递增 filled_seats（原子操作，repo 内检查上限）
    /// 3. 如果群聊总人数将超过 200 → 触发升级提示
    /// 4. 如果 filled == total → 自动转 InProgress（可配置）
    pub async fn join(
        &self,
        matchmaking_id: i64,
        user_id: i64,
    ) -> Result<MatchmakingResponse, MatchmakingError> {
        let entity = self
            .matchmaking_repo
            .find_by_id(matchmaking_id)
            .await?
            .ok_or(MatchmakingError::NotFound(matchmaking_id))?;

        // 仅 Waiting 状态可加入
        if entity.status != MatchmakingStatus::Waiting {
            return Err(MatchmakingError::InvalidTransition {
                from: entity.status.to_string(),
                to: "join".into(),
            });
        }

        // 检查是否群成员
        let is_member = self
            .chat_participant_repo
            .is_member(entity.chat_id, user_id)
            .await?;
        if !is_member {
            return Err(MatchmakingError::PermissionDenied(
                "user is not a member of the chat".into(),
            ));
        }

        // 原子递增 filled_seats（repo 内部检查 filled < total）
        let new_filled = self
            .matchmaking_repo
            .increment_seats(matchmaking_id)
            .await
            .map_err(|_| MatchmakingError::Full {
                filled: entity.filled_seats,
                total: entity.total_seats,
            })?;

        // ---- 201 人边界检查 ----
        let mut upgraded = false;
        let participant_count = self.chat_participant_repo.count(entity.chat_id).await?;

        if participant_count > 200 {
            warn!(
                chat_id = entity.chat_id,
                participant_count = participant_count,
                "chat exceeds 200 members — migration to channel/megagroup is required"
            );

            let mut metadata = entity
                .metadata
                .clone()
                .unwrap_or_else(|| serde_json::json!({}));
            if let Some(obj) = metadata.as_object_mut() {
                obj.insert(
                    "requires_channel_migration".to_string(),
                    serde_json::Value::Bool(true),
                );
                obj.insert(
                    "migration_detected_at".to_string(),
                    serde_json::Value::String(Utc::now().to_rfc3339()),
                );
                obj.insert(
                    "observed_participant_count".to_string(),
                    serde_json::Value::Number((participant_count as i64).into()),
                );
            }

            let _ = self
                .matchmaking_repo
                .update(
                    matchmaking_id,
                    UpdateMatchmakingEntity {
                        metadata: Some(metadata),
                        ..Default::default()
                    },
                )
                .await;

            upgraded = true;
        }

        // 如果满员自动切换到 InProgress
        if new_filled >= entity.total_seats {
            debug!(
                matchmaking_id = matchmaking_id,
                "matchmaking full, transitioning to InProgress"
            );
            self.matchmaking_repo
                .update(
                    matchmaking_id,
                    UpdateMatchmakingEntity {
                        status: Some(MatchmakingStatus::InProgress),
                        ..Default::default()
                    },
                )
                .await?;
        }

        // 重新查询最新数据
        let updated = self
            .matchmaking_repo
            .find_by_id(matchmaking_id)
            .await?
            .ok_or(MatchmakingError::NotFound(matchmaking_id))?;

        info!(
            matchmaking_id = matchmaking_id,
            user_id = user_id,
            filled = new_filled,
            "user joined matchmaking"
        );

        Ok(MatchmakingResponse {
            matchmaking: updated,
            upgraded_to_channel: upgraded,
        })
    }

    /// 退出组局
    ///
    /// 仅 Waiting 状态可退出，creator 退出 → 取消组局
    pub async fn leave(
        &self,
        matchmaking_id: i64,
        user_id: i64,
    ) -> Result<MatchmakingEntity, MatchmakingError> {
        let entity = self
            .matchmaking_repo
            .find_by_id(matchmaking_id)
            .await?
            .ok_or(MatchmakingError::NotFound(matchmaking_id))?;

        if entity.status != MatchmakingStatus::Waiting {
            return Err(MatchmakingError::InvalidTransition {
                from: entity.status.to_string(),
                to: "leave".into(),
            });
        }

        // Creator 退出 → 取消整个组局
        if user_id == entity.creator_id {
            info!(matchmaking_id, "creator left, cancelling matchmaking");
            let cancelled = self
                .matchmaking_repo
                .update(
                    matchmaking_id,
                    UpdateMatchmakingEntity {
                        status: Some(MatchmakingStatus::Cancelled),
                        ..Default::default()
                    },
                )
                .await?;
            return Ok(cancelled);
        }

        // 普通成员退出 → 递减席位
        let _new_filled = self
            .matchmaking_repo
            .decrement_seats(matchmaking_id)
            .await?;

        let updated = self
            .matchmaking_repo
            .find_by_id(matchmaking_id)
            .await?
            .ok_or(MatchmakingError::NotFound(matchmaking_id))?;

        info!(matchmaking_id, user_id, "user left matchmaking");

        Ok(updated)
    }

    /// 完成组局
    ///
    /// 仅 InProgress → Finished，且仅 creator 可操作
    pub async fn finish(
        &self,
        matchmaking_id: i64,
        caller_id: i64,
    ) -> Result<MatchmakingEntity, MatchmakingError> {
        let entity = self
            .matchmaking_repo
            .find_by_id(matchmaking_id)
            .await?
            .ok_or(MatchmakingError::NotFound(matchmaking_id))?;

        if entity.creator_id != caller_id {
            return Err(MatchmakingError::PermissionDenied(
                "only creator can finish matchmaking".into(),
            ));
        }

        if entity.status != MatchmakingStatus::InProgress
            && entity.status != MatchmakingStatus::Waiting
        {
            return Err(MatchmakingError::InvalidTransition {
                from: entity.status.to_string(),
                to: "finished".into(),
            });
        }

        let result = self
            .matchmaking_repo
            .update(
                matchmaking_id,
                UpdateMatchmakingEntity {
                    status: Some(MatchmakingStatus::Finished),
                    ..Default::default()
                },
            )
            .await?;

        info!(matchmaking_id, "matchmaking finished");
        Ok(result)
    }

    /// 取消组局
    ///
    /// Waiting / InProgress → Cancelled，仅 creator 可操作
    pub async fn cancel(
        &self,
        matchmaking_id: i64,
        caller_id: i64,
    ) -> Result<MatchmakingEntity, MatchmakingError> {
        let entity = self
            .matchmaking_repo
            .find_by_id(matchmaking_id)
            .await?
            .ok_or(MatchmakingError::NotFound(matchmaking_id))?;

        if entity.creator_id != caller_id {
            return Err(MatchmakingError::PermissionDenied(
                "only creator can cancel matchmaking".into(),
            ));
        }

        if entity.status == MatchmakingStatus::Finished
            || entity.status == MatchmakingStatus::Cancelled
        {
            return Err(MatchmakingError::InvalidTransition {
                from: entity.status.to_string(),
                to: "cancelled".into(),
            });
        }

        let result = self
            .matchmaking_repo
            .update(
                matchmaking_id,
                UpdateMatchmakingEntity {
                    status: Some(MatchmakingStatus::Cancelled),
                    ..Default::default()
                },
            )
            .await?;

        info!(matchmaking_id, "matchmaking cancelled");
        Ok(result)
    }

    /// 搜索组局
    pub async fn search(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingEntity>, MatchmakingError> {
        let result = self.matchmaking_repo.search(filter, pagination).await?;
        Ok(result)
    }

    /// 按策略排序搜索组局
    ///
    /// - `recent`：沿用仓储默认排序（通常为创建时间倒序）
    /// - `start_time/open_seats`：服务层重排后分页
    pub async fn search_with_sort(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
        sort: MatchmakingSortStrategy,
        preferred_creator_ids: Option<HashSet<i64>>,
    ) -> Result<PagedResult<MatchmakingEntity>, MatchmakingError> {
        match sort {
            MatchmakingSortStrategy::Recent => self.search(filter, pagination).await,
            MatchmakingSortStrategy::StartTime
            | MatchmakingSortStrategy::OpenSeats
            | MatchmakingSortStrategy::Recommended => {
                self.search_sorted_in_service(filter, pagination, sort, preferred_creator_ids)
                    .await
            }
        }
    }

    async fn search_sorted_in_service(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
        sort: MatchmakingSortStrategy,
        preferred_creator_ids: Option<HashSet<i64>>,
    ) -> Result<PagedResult<MatchmakingEntity>, MatchmakingError> {
        let mut all_items = Vec::new();
        let page_size = 200u32;
        let mut page = 1u32;

        loop {
            let chunk = self
                .matchmaking_repo
                .search(filter.clone(), Pagination::new(page, page_size))
                .await?;

            if chunk.items.is_empty() {
                break;
            }
            all_items.extend(chunk.items);
            if (chunk.page * chunk.page_size) as i64 >= chunk.total {
                break;
            }
            page += 1;
        }

        match sort {
            MatchmakingSortStrategy::Recent => {
                all_items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
            }
            MatchmakingSortStrategy::StartTime => {
                all_items.sort_by(compare_by_start_time);
            }
            MatchmakingSortStrategy::OpenSeats => {
                all_items.sort_by(compare_by_open_seats);
            }
            MatchmakingSortStrategy::Recommended => {
                let config = get_matchmaking_discovery_config();
                all_items.sort_by(|a, b| {
                    compare_by_recommend_score(a, b, &config, preferred_creator_ids.as_ref())
                });
            }
        }

        Ok(paginate_items(all_items, pagination))
    }

    /// 根据 chat_id + message_id 查找组局
    pub async fn find_by_chat_message(
        &self,
        chat_id: i64,
        message_id: i64,
    ) -> Result<Option<MatchmakingEntity>, MatchmakingError> {
        let result = self
            .matchmaking_repo
            .find_by_chat_message(chat_id, message_id)
            .await?;
        Ok(result)
    }

    /// 根据 ID 查找组局
    pub async fn find_by_id(&self, id: i64) -> Result<Option<MatchmakingEntity>, MatchmakingError> {
        let result = self.matchmaking_repo.find_by_id(id).await?;
        Ok(result)
    }
}

fn compare_by_start_time(a: &MatchmakingEntity, b: &MatchmakingEntity) -> CmpOrdering {
    match (a.start_time, b.start_time) {
        (Some(a_start), Some(b_start)) => a_start
            .cmp(&b_start)
            .then_with(|| b.created_at.cmp(&a.created_at)),
        (Some(_), None) => CmpOrdering::Less,
        (None, Some(_)) => CmpOrdering::Greater,
        (None, None) => b.created_at.cmp(&a.created_at),
    }
}

fn compare_by_open_seats(a: &MatchmakingEntity, b: &MatchmakingEntity) -> CmpOrdering {
    let a_open = (a.total_seats - a.filled_seats).max(0);
    let b_open = (b.total_seats - b.filled_seats).max(0);
    b_open
        .cmp(&a_open)
        .then_with(|| compare_by_start_time(a, b))
}

fn compare_by_recommend_score(
    a: &MatchmakingEntity,
    b: &MatchmakingEntity,
    config: &MatchmakingDiscoveryConfig,
    preferred_creator_ids: Option<&HashSet<i64>>,
) -> CmpOrdering {
    let a_score = recommend_score(a, config, preferred_creator_ids);
    let b_score = recommend_score(b, config, preferred_creator_ids);
    b_score
        .partial_cmp(&a_score)
        .unwrap_or(CmpOrdering::Equal)
        .then_with(|| compare_by_open_seats(a, b))
}

fn recommend_score(
    entity: &MatchmakingEntity,
    config: &MatchmakingDiscoveryConfig,
    preferred_creator_ids: Option<&HashSet<i64>>,
) -> f64 {
    let open_ratio = if entity.total_seats <= 0 {
        0.0
    } else {
        ((entity.total_seats - entity.filled_seats).max(0) as f64) / (entity.total_seats as f64)
    };
    let start_time_score = entity.start_time.map_or(0.05, |start| {
        let hours = (start - Utc::now()).num_seconds() as f64 / 3600.0;
        if hours <= 0.0 {
            0.0
        } else {
            1.0 / (1.0 + hours)
        }
    });
    let waiting_bonus = match entity.status {
        MatchmakingStatus::Waiting => 1.0,
        MatchmakingStatus::InProgress => 0.2,
        MatchmakingStatus::Finished | MatchmakingStatus::Cancelled => 0.0,
    };
    let preferred_creator_bonus = if preferred_creator_ids
        .map(|ids| ids.contains(&entity.creator_id))
        .unwrap_or(false)
    {
        1.0
    } else {
        0.0
    };

    open_ratio * config.open_seats_weight as f64
        + start_time_score * config.start_time_weight as f64
        + waiting_bonus * config.waiting_status_weight as f64
        + preferred_creator_bonus * config.preferred_creator_weight as f64
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct TestChatRepo {
        chats: RwLock<HashMap<i64, ChatEntity>>,
    }

    impl TestChatRepo {
        fn with_chat(chat: ChatEntity) -> Self {
            let mut chats = HashMap::new();
            chats.insert(chat.id, chat);
            Self {
                chats: RwLock::new(chats),
            }
        }
    }

    #[async_trait::async_trait]
    impl ChatRepository for TestChatRepo {
        async fn find_by_id(&self, id: i64) -> Result<Option<ChatEntity>, RepositoryError> {
            let chats = self.chats.read().await;
            Ok(chats.get(&id).cloned())
        }

        async fn create(&self, chat: NewChatEntity) -> Result<ChatEntity, RepositoryError> {
            let mut chats = self.chats.write().await;
            let id = chats.len() as i64 + 1;
            let now = Utc::now();
            let entity = ChatEntity {
                id,
                title: chat.title,
                chat_type: chat.chat_type,
                photo_id: None,
                about: chat.about,
                creator_id: chat.creator_id,
                participant_count: 1,
                max_participants: chat.max_participants,
                admin_rights_default: 0,
                banned_rights_default: 0,
                pts: 0,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            };
            chats.insert(id, entity.clone());
            Ok(entity)
        }

        async fn update(
            &self,
            id: i64,
            update: UpdateChatEntity,
        ) -> Result<ChatEntity, RepositoryError> {
            let mut chats = self.chats.write().await;
            let chat = chats
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", id)))?;
            if let Some(title) = update.title {
                chat.title = title;
            }
            if let Some(photo_id) = update.photo_id {
                chat.photo_id = Some(photo_id);
            }
            if let Some(about) = update.about {
                chat.about = Some(about);
            }
            if let Some(admin_rights_default) = update.admin_rights_default {
                chat.admin_rights_default = admin_rights_default;
            }
            if let Some(banned_rights_default) = update.banned_rights_default {
                chat.banned_rights_default = banned_rights_default;
            }
            chat.updated_at = Utc::now();
            Ok(chat.clone())
        }

        async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
            let mut chats = self.chats.write().await;
            let chat = chats
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", id)))?;
            chat.deleted_at = Some(Utc::now());
            Ok(())
        }

        async fn list_by_user(&self, user_id: i64) -> Result<Vec<ChatEntity>, RepositoryError> {
            let chats = self.chats.read().await;
            Ok(chats
                .values()
                .filter(|chat| chat.creator_id == user_id && chat.deleted_at.is_none())
                .cloned()
                .collect())
        }

        async fn search(
            &self,
            _query: &str,
            _filter: ChatFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<ChatEntity>, RepositoryError> {
            let chats = self
                .chats
                .read()
                .await
                .values()
                .filter(|chat| chat.deleted_at.is_none())
                .cloned()
                .collect::<Vec<_>>();
            Ok(PagedResult {
                total: chats.len() as i64,
                items: chats,
                page: pagination.page.max(1),
                page_size: pagination.page_size.max(1),
            })
        }

        async fn increment_pts(&self, chat_id: i64) -> Result<i64, RepositoryError> {
            let mut chats = self.chats.write().await;
            let chat = chats
                .get_mut(&chat_id)
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", chat_id)))?;
            chat.pts += 1;
            chat.updated_at = Utc::now();
            Ok(chat.pts)
        }

        async fn update_participant_count(
            &self,
            chat_id: i64,
            delta: i32,
        ) -> Result<i32, RepositoryError> {
            let mut chats = self.chats.write().await;
            let chat = chats
                .get_mut(&chat_id)
                .ok_or_else(|| RepositoryError::NotFound(format!("chat {} not found", chat_id)))?;
            chat.participant_count = (chat.participant_count + delta).max(0);
            chat.updated_at = Utc::now();
            Ok(chat.participant_count)
        }
    }

    #[derive(Default)]
    struct TestChatParticipantRepo {
        members: RwLock<HashSet<(i64, i64)>>,
        forced_counts: RwLock<HashMap<i64, i64>>,
    }

    impl TestChatParticipantRepo {
        async fn add_member(&self, chat_id: i64, user_id: i64) {
            let mut members = self.members.write().await;
            members.insert((chat_id, user_id));
        }

        async fn set_count(&self, chat_id: i64, count: i64) {
            let mut forced_counts = self.forced_counts.write().await;
            forced_counts.insert(chat_id, count);
        }
    }

    #[async_trait::async_trait]
    impl ChatParticipantRepository for TestChatParticipantRepo {
        async fn add(
            &self,
            participant: NewChatParticipantEntity,
        ) -> Result<ChatParticipantEntity, RepositoryError> {
            let mut members = self.members.write().await;
            members.insert((participant.chat_id, participant.user_id));

            Ok(ChatParticipantEntity {
                chat_id: participant.chat_id,
                user_id: participant.user_id,
                role: participant.role,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: participant.inviter_id,
                joined_at: Utc::now(),
            })
        }

        async fn remove(&self, chat_id: i64, user_id: i64) -> Result<(), RepositoryError> {
            let mut members = self.members.write().await;
            members.remove(&(chat_id, user_id));
            Ok(())
        }

        async fn get(
            &self,
            chat_id: i64,
            user_id: i64,
        ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
            let members = self.members.read().await;
            if members.contains(&(chat_id, user_id)) {
                Ok(Some(ChatParticipantEntity {
                    chat_id,
                    user_id,
                    role: ParticipantRole::Member,
                    admin_rights: 0,
                    banned_rights: 0,
                    inviter_id: None,
                    joined_at: Utc::now(),
                }))
            } else {
                Ok(None)
            }
        }

        async fn list_by_chat(
            &self,
            chat_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
            let members = self.members.read().await;
            let participants: Vec<_> = members
                .iter()
                .filter(|(member_chat_id, _)| *member_chat_id == chat_id)
                .map(|(_, user_id)| ChatParticipantEntity {
                    chat_id,
                    user_id: *user_id,
                    role: ParticipantRole::Member,
                    admin_rights: 0,
                    banned_rights: 0,
                    inviter_id: None,
                    joined_at: Utc::now(),
                })
                .collect();
            Ok(paginate_items(participants, pagination))
        }

        async fn count(&self, chat_id: i64) -> Result<i64, RepositoryError> {
            if let Some(forced_count) = self.forced_counts.read().await.get(&chat_id).copied() {
                return Ok(forced_count);
            }
            let members = self.members.read().await;
            Ok(members
                .iter()
                .filter(|(member_chat_id, _)| *member_chat_id == chat_id)
                .count() as i64)
        }

        async fn update_role(
            &self,
            _chat_id: i64,
            _user_id: i64,
            _role: ParticipantRole,
            _admin_rights: i64,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn is_member(&self, chat_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
            let members = self.members.read().await;
            Ok(members.contains(&(chat_id, user_id)))
        }
    }

    fn test_chat(chat_id: i64, creator_id: i64) -> ChatEntity {
        let now = Utc::now();
        ChatEntity {
            id: chat_id,
            title: "test-chat".to_string(),
            chat_type: ChatType::Private,
            photo_id: None,
            about: Some("test".to_string()),
            creator_id,
            participant_count: 2,
            max_participants: 200,
            admin_rights_default: 0,
            banned_rights_default: 0,
            pts: 0,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }
    }

    async fn build_service() -> (MatchmakingService, Arc<TestChatParticipantRepo>) {
        let chat_repo = Arc::new(TestChatRepo::with_chat(test_chat(1, 100)));
        let participant_repo = Arc::new(TestChatParticipantRepo::default());
        participant_repo.add_member(1, 100).await;
        participant_repo.add_member(1, 200).await;

        let service = MatchmakingService::new(
            Arc::new(InMemoryMatchmakingRepository::new()),
            chat_repo,
            participant_repo.clone(),
        );
        (service, participant_repo)
    }

    #[tokio::test]
    async fn create_rejects_total_seats_over_200() {
        let (service, _) = build_service().await;
        let request = CreateMatchmakingRequest {
            title: "five-stack".to_string(),
            game: "valorant".to_string(),
            mode: Some("ranked".to_string()),
            rank: None,
            start_time: None,
            total_seats: 201,
            chat_id: 1,
            creator_id: 100,
            template_id: None,
            metadata: None,
        };

        let result = service.create(request).await;
        match result {
            Err(MatchmakingError::Validation(message)) => {
                assert!(message.contains("cannot exceed 200"));
            }
            other => panic!("expected Validation error, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn join_sets_migration_hint_when_participants_exceed_200() {
        let (service, participant_repo) = build_service().await;
        participant_repo.set_count(1, 201).await;

        let created = service
            .create(CreateMatchmakingRequest {
                title: "排位车队".to_string(),
                game: "lol".to_string(),
                mode: Some("duo".to_string()),
                rank: Some("diamond".to_string()),
                start_time: Some(Utc::now()),
                total_seats: 5,
                chat_id: 1,
                creator_id: 100,
                template_id: None,
                metadata: Some(serde_json::json!({"source": "integration-test"})),
            })
            .await
            .expect("create matchmaking should succeed");

        let response = service
            .join(created.matchmaking.id, 200)
            .await
            .expect("join should succeed with migration hint");

        assert!(response.upgraded_to_channel);
        assert_eq!(response.matchmaking.filled_seats, 2);

        let metadata = response
            .matchmaking
            .metadata
            .as_ref()
            .expect("metadata should exist after migration hint");
        assert_eq!(
            metadata.get("requires_channel_migration"),
            Some(&serde_json::Value::Bool(true))
        );
        assert_eq!(
            metadata
                .get("observed_participant_count")
                .and_then(|value| value.as_i64()),
            Some(201)
        );
    }

    #[tokio::test]
    async fn in_memory_repository_supports_crud_and_search_filters() {
        let repository = InMemoryMatchmakingRepository::new();

        let first = repository
            .create(NewMatchmakingEntity {
                title: "五排冲分".to_string(),
                game: "lol".to_string(),
                mode: Some("ranked".to_string()),
                rank: Some("master".to_string()),
                start_time: Some(Utc::now()),
                total_seats: 5,
                chat_id: 10,
                message_id: 100,
                creator_id: 1,
                template_id: None,
                metadata: None,
            })
            .await
            .expect("first create should succeed");

        let second = repository
            .create(NewMatchmakingEntity {
                title: "周末开黑".to_string(),
                game: "valorant".to_string(),
                mode: Some("normal".to_string()),
                rank: None,
                start_time: Some(Utc::now()),
                total_seats: 3,
                chat_id: 11,
                message_id: 101,
                creator_id: 2,
                template_id: None,
                metadata: None,
            })
            .await
            .expect("second create should succeed");

        repository
            .update(
                second.id,
                UpdateMatchmakingEntity {
                    status: Some(MatchmakingStatus::Finished),
                    ..Default::default()
                },
            )
            .await
            .expect("status update should succeed");

        let by_chat_message = repository
            .find_by_chat_message(10, 100)
            .await
            .expect("lookup should succeed")
            .expect("entity should exist");
        assert_eq!(by_chat_message.id, first.id);

        let filtered = repository
            .search(
                MatchmakingFilter {
                    game: Some("lol".to_string()),
                    status: Some(MatchmakingStatus::Waiting),
                    has_open_seats: Some(true),
                    ..Default::default()
                },
                Pagination {
                    page: 1,
                    page_size: 20,
                },
            )
            .await
            .expect("search should succeed");

        assert_eq!(filtered.total, 1);
        assert_eq!(filtered.items[0].id, first.id);

        let duplicate = repository
            .create(NewMatchmakingEntity {
                title: "dup".to_string(),
                game: "lol".to_string(),
                mode: None,
                rank: None,
                start_time: None,
                total_seats: 4,
                chat_id: 10,
                message_id: 100,
                creator_id: 3,
                template_id: None,
                metadata: None,
            })
            .await;
        assert!(matches!(duplicate, Err(RepositoryError::AlreadyExists(_))));
    }

    #[test]
    fn recommend_score_prefers_open_seats_with_default_weights() {
        let now = Utc::now();
        let config = MatchmakingDiscoveryConfig::default();

        let low_open = MatchmakingEntity {
            id: 1,
            title: "low-open".into(),
            game: "lol".into(),
            mode: None,
            rank: None,
            start_time: Some(now + chrono::Duration::hours(1)),
            total_seats: 5,
            filled_seats: 4,
            chat_id: 1,
            message_id: 1,
            status: MatchmakingStatus::Waiting,
            creator_id: 1,
            template_id: None,
            metadata: None,
            created_at: now,
            updated_at: now,
        };
        let high_open = MatchmakingEntity {
            id: 2,
            title: "high-open".into(),
            game: "lol".into(),
            mode: None,
            rank: None,
            start_time: Some(now + chrono::Duration::hours(2)),
            total_seats: 5,
            filled_seats: 1,
            chat_id: 1,
            message_id: 2,
            status: MatchmakingStatus::Waiting,
            creator_id: 2,
            template_id: None,
            metadata: None,
            created_at: now,
            updated_at: now,
        };

        assert!(
            recommend_score(&high_open, &config, None) > recommend_score(&low_open, &config, None)
        );
        assert_eq!(
            compare_by_recommend_score(&high_open, &low_open, &config, None),
            CmpOrdering::Less
        );
    }

    #[test]
    fn recommend_score_prefers_preferred_creator_when_weight_high() {
        let now = Utc::now();
        let config = MatchmakingDiscoveryConfig {
            preferred_creator_weight: 5.0,
            open_seats_weight: 0.0,
            start_time_weight: 0.0,
            waiting_status_weight: 0.0,
            ..MatchmakingDiscoveryConfig::default()
        };

        let normal = MatchmakingEntity {
            id: 1,
            title: "normal".into(),
            game: "lol".into(),
            mode: None,
            rank: None,
            start_time: Some(now + chrono::Duration::hours(1)),
            total_seats: 5,
            filled_seats: 0,
            chat_id: 1,
            message_id: 1,
            status: MatchmakingStatus::Waiting,
            creator_id: 100,
            template_id: None,
            metadata: None,
            created_at: now,
            updated_at: now,
        };
        let preferred = MatchmakingEntity {
            id: 2,
            title: "preferred".into(),
            game: "lol".into(),
            mode: None,
            rank: None,
            start_time: Some(now + chrono::Duration::hours(1)),
            total_seats: 5,
            filled_seats: 0,
            chat_id: 1,
            message_id: 2,
            status: MatchmakingStatus::Waiting,
            creator_id: 200,
            template_id: None,
            metadata: None,
            created_at: now,
            updated_at: now,
        };

        let preferred_set = HashSet::from([200i64]);
        assert!(
            recommend_score(&preferred, &config, Some(&preferred_set))
                > recommend_score(&normal, &config, Some(&preferred_set))
        );
    }
}
