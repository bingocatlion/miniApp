//! UpdatesStorage trait — Updates 专用本地存储抽象
//!
//! 独立于现有 StorageManager trait，专门服务 Updates 同步系统。
//! Native 使用 rusqlite，WASM 使用 sqlite-wasm-rs，共享相同 SQL Schema。

use super::types::*;
use crate::errors::SdkError;
use crate::wire2_config::EnvelopeSyncScope;
use async_trait::async_trait;
use im_protocol::protocol::StateEntry;
use prost::Message;
use std::ops::RangeInclusive;

pub type Result<T> = std::result::Result<T, SdkError>;

/// Decodes the persisted canonical state entry without logging its payload.
pub(super) fn decode_envelope_state_entry(bytes: &[u8]) -> Result<StateEntry> {
    StateEntry::decode(bytes).map_err(|error| SdkError::Serialization(error.to_string()))
}

/// Decodes the scoped dialog record in any backend's transaction view.
pub(super) fn decode_envelope_dialog_record(bytes: &[u8]) -> Result<EnvelopeDialogRecord> {
    EnvelopeDialogRecord::decode(bytes).map_err(|error| SdkError::Serialization(error.to_string()))
}

/// Creates a typed local dialog on its first message or verified membership event.
pub(super) async fn ensure_dialog_exists_for_peer(
    storage: &dyn UpdatesStorage,
    peer_type: i32,
    peer_id: i64,
    date: i64,
) -> Result<()> {
    if storage.get_dialog(peer_type, peer_id).await?.is_some() {
        return Ok(());
    }

    storage
        .upsert_dialog(&LocalDialog {
            app_id: storage.app_id(),
            peer_type,
            peer_id,
            top_message: 0,
            read_inbox_max: 0,
            read_outbox_max: 0,
            unread_count: 0,
            unread_mentions: 0,
            unread_reactions: 0,
            pts: 0,
            folder_id: 0,
            ttl_period: None,
            has_draft: false,
            pinned_order: 0,
            is_pinned: false,
            is_unread_mark: false,
            notify_mute_until: None,
            notify_settings: None,
            updated_at: date,
        })
        .await
}

/// Storage-only operations performed against one transaction's view of the updates store.
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait UpdatesWriteBatch: Send {
    /// Applies reads and writes inside the transaction without RPCs or external effects.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<()>;

    /// Publishes in-memory effects after a successful owned commit, even if its waiter dropped.
    fn on_owned_commit(&mut self) {}
}

/// Returns an owned batch and its computed output only after the backend commits it.
pub(super) async fn commit_owned_batch<B: UpdatesWriteBatch + 'static>(
    storage: &dyn UpdatesStorage,
    batch: B,
) -> Result<Option<B>> {
    commit_owned_batch_then(storage, batch, || {}).await
}

/// Keeps the post-commit action with the storage job until it has committed or rolled back.
pub(super) async fn commit_owned_batch_then<B, F>(
    storage: &dyn UpdatesStorage,
    batch: B,
    on_commit: F,
) -> Result<Option<B>>
where
    B: UpdatesWriteBatch + 'static,
    F: FnOnce() + Send + 'static,
{
    let (result, mut receive) = tokio::sync::oneshot::channel();
    let batch = BatchWithResult {
        pending: Some(batch),
        applied: None,
        finish: Some((result, on_commit)),
    };
    if !storage.try_commit_owned_batch(Box::new(batch)).await? {
        return Ok(None);
    }
    receive.try_recv().map(Some).map_err(|error| {
        SdkError::InternalError(format!("updates batch committed without a result: {error}"))
    })
}

/// Carries the changes a batch made to its own result across the storage trait boundary.
struct BatchWithResult<B, F> {
    pending: Option<B>,
    applied: Option<B>,
    finish: Option<(tokio::sync::oneshot::Sender<B>, F)>,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl<B, F> UpdatesWriteBatch for BatchWithResult<B, F>
where
    B: UpdatesWriteBatch + 'static,
    F: FnOnce() + Send + 'static,
{
    /// Computes the output while applying the writes to the transaction view.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<()> {
        let mut batch = self
            .pending
            .take()
            .ok_or_else(|| SdkError::InternalError("updates batch was applied twice".into()))?;
        batch.apply(storage).await?;
        self.applied = Some(batch);
        Ok(())
    }

    /// Runs the completion action before making the batch result observable to the caller.
    fn on_owned_commit(&mut self) {
        if let (Some(mut batch), Some((result, on_commit))) =
            (self.applied.take(), self.finish.take())
        {
            batch.on_owned_commit();
            on_commit();
            drop(result.send(batch));
        }
    }
}

/// Updates 专用本地存储 trait
///
/// 约 50 个方法，分为 7 个逻辑分组。
/// Native 和 WASM 各自提供实现，共享相同的 SQL Schema。
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait UpdatesStorage: Send + Sync {
    /// Runs and commits a batch atomically. Unsupported backends return `false` without applying it.
    async fn try_commit_batch(&self, _batch: &mut dyn UpdatesWriteBatch) -> Result<bool> {
        Ok(false)
    }

    /// Runs an owned batch atomically, allowing the backend to move it to another thread.
    async fn try_commit_owned_batch(&self, mut batch: Box<dyn UpdatesWriteBatch>) -> Result<bool> {
        let committed = self.try_commit_batch(batch.as_mut()).await?;
        if committed {
            batch.on_owned_commit();
        }
        Ok(committed)
    }

    /// 当前存储实例绑定的 app_id 隔离域。
    ///
    /// 默认值保留历史测试 stub 的行为；生产存储实现必须覆盖为配置中的
    /// `SdkConfig.app_id`，避免自动派生的会话或系统消息落入 `app_id=0`。
    fn app_id(&self) -> i64 {
        0
    }

    // =====================================================================
    // 组1: Updates 状态管理 (§2.1)
    // =====================================================================

    /// 获取当前 updates 状态（pts/qts/date/seq）
    async fn get_updates_state(&self) -> Result<LocalUpdatesState>;

    /// 保存 updates 状态（立即持久化）
    async fn save_updates_state(&self, state: &LocalUpdatesState) -> Result<()>;

    /// Loads a baseline established for this authenticated v2 identity.
    async fn get_envelope_sync_state(
        &self,
        _scope: &EnvelopeSyncScope,
    ) -> Result<Option<LocalUpdatesState>> {
        Err(SdkError::Config(
            "storage does not support scoped envelope synchronization".into(),
        ))
    }

    /// Persists a v2 cursor through the current transaction or storage backend.
    async fn save_envelope_sync_state(
        &self,
        _scope: &EnvelopeSyncScope,
        _state: &LocalUpdatesState,
    ) -> Result<()> {
        Err(SdkError::Config(
            "storage does not support scoped envelope synchronization".into(),
        ))
    }

    /// Loads the inbox QTS confirmed by the server, when tracked separately from application.
    async fn get_envelope_acked_qts(&self, _scope: &EnvelopeSyncScope) -> Result<Option<i64>> {
        Ok(None)
    }

    /// Advances the confirmed inbox position within the current scoped write batch.
    async fn save_envelope_acked_qts(&self, _scope: &EnvelopeSyncScope, _qts: i64) -> Result<()> {
        Err(SdkError::Config(
            "storage does not support scoped inbox acknowledgments".into(),
        ))
    }

    /// Removes the previous receipt inside an authoritative device position reset batch.
    async fn clear_envelope_acked_qts(&self, _scope: &EnvelopeSyncScope) -> Result<()> {
        Err(SdkError::Config(
            "storage does not support scoped inbox position resets".into(),
        ))
    }

    /// Loads the latest inline value, pointer, or tombstone for an authenticated device.
    async fn get_envelope_state_entry(
        &self,
        _scope: &EnvelopeSyncScope,
        _entity_key: &str,
    ) -> Result<Option<StateEntry>> {
        Err(SdkError::Config(
            "storage does not support envelope state entries".into(),
        ))
    }

    /// Lists direct-dialog state owned by the authenticated device for the local conversation view.
    async fn get_envelope_dm_pin_entries(
        &self,
        _scope: &EnvelopeSyncScope,
    ) -> Result<Vec<StateEntry>> {
        Ok(Vec::new())
    }

    /// Lists the device's private and basic-group pins before computing the mixed page order.
    async fn get_envelope_dialog_pin_entries(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Vec<StateEntry>> {
        self.get_envelope_dm_pin_entries(scope).await
    }

    /// Saves an incoming entry when it is newer, in the current batch if one is open.
    async fn save_envelope_state_entry(
        &self,
        _scope: &EnvelopeSyncScope,
        _entry: &StateEntry,
    ) -> Result<()> {
        Err(SdkError::Config(
            "storage does not support envelope state entries".into(),
        ))
    }

    /// Indicates that the backend supports committing scoped dialog records in a batch.
    fn supports_envelope_dialogs(&self) -> bool {
        false
    }

    /// Looks up a private dialog or the bootstrap progress record at key zero.
    async fn get_envelope_dialog_record(
        &self,
        _scope: &EnvelopeSyncScope,
        _peer_id: i64,
    ) -> Result<Option<EnvelopeDialogRecord>> {
        Ok(None)
    }

    /// Lists private dialogs in the authenticated scope without the progress record.
    async fn list_envelope_dialog_records(
        &self,
        _scope: &EnvelopeSyncScope,
    ) -> Result<Vec<EnvelopeDialogRecord>> {
        Ok(Vec::new())
    }

    /// Persists a scoped record through the current write batch.
    async fn save_envelope_dialog_record(
        &self,
        _scope: &EnvelopeSyncScope,
        _peer_id: i64,
        _record: &EnvelopeDialogRecord,
    ) -> Result<()> {
        Err(SdkError::Config(
            "storage does not support envelope dialog records".into(),
        ))
    }

    /// Clears canonical plain history, dialogs and SEQ entries in the active reset batch.
    async fn invalidate_envelope_plain_cache(&self, _scope: &EnvelopeSyncScope) -> Result<()> {
        Err(SdkError::Config(
            "storage does not support Wire2 cache rebuild".into(),
        ))
    }

    /// Indicates that Wire2 history records can participate in an account batch.
    fn supports_envelope_history(&self) -> bool {
        false
    }

    /// Reads bounded history rows in sequence order. Sequence zero holds coverage metadata.
    async fn read_envelope_history_records(
        &self,
        _scope: &EnvelopeSyncScope,
        _peer_id: i64,
        _positions: RangeInclusive<i64>,
        _limit: usize,
        _ascending: bool,
    ) -> Result<Vec<Vec<u8>>> {
        Err(SdkError::Config(
            "storage does not support envelope history".into(),
        ))
    }

    /// Writes one canonical history record within an atomic updates batch.
    async fn save_envelope_history_record(
        &self,
        _scope: &EnvelopeSyncScope,
        _peer_id: i64,
        _position: i64,
        _payload: &[u8],
    ) -> Result<()> {
        Err(SdkError::Config(
            "storage does not support envelope history".into(),
        ))
    }

    /// Lists basic groups with canonical points belonging to the active account and device.
    async fn envelope_group_history_ids(&self, _scope: &EnvelopeSyncScope) -> Result<Vec<i64>> {
        Ok(Vec::new())
    }

    /// Drops one basic group's exact canonical points from the active partition.
    async fn delete_envelope_group_history(
        &self,
        _scope: &EnvelopeSyncScope,
        _group_id: i64,
    ) -> Result<()> {
        Ok(())
    }

    /// 获取指定频道的本地 PTS
    async fn get_channel_pts(&self, channel_id: i64) -> Result<i32>;

    /// 保存频道 PTS
    async fn save_channel_pts(&self, channel_id: i64, pts: i32) -> Result<()>;

    /// 删除所有频道 PTS（TooLong 清理用）
    async fn delete_all_channel_pts(&self) -> Result<()>;

    // =====================================================================
    // 组2: 消息存储 (§3.2.4)
    // =====================================================================

    /// 写入或更新消息
    async fn upsert_message(&self, message: &LocalMessage) -> Result<()>;

    /// 批量写入消息
    async fn upsert_messages(&self, messages: &[LocalMessage]) -> Result<()>;

    /// 删除指定会话中的消息
    async fn delete_messages(
        &self,
        peer_type: i32,
        peer_id: i64,
        message_ids: &[i64],
    ) -> Result<()>;

    /// 通过 message_id 反查消息所在会话坐标
    ///
    /// 用于处理仅携带 message_id 列表的删除更新（如 `UpdateDeleteMessages`）。
    /// 返回项格式为 `(peer_type, peer_id, message_id)`。
    async fn lookup_message_coords_by_ids(
        &self,
        message_ids: &[i64],
    ) -> Result<Vec<(i32, i64, i64)>>;

    /// 删除指定会话的所有非 E2E 消息
    async fn delete_messages_by_peer(&self, peer_type: i32, peer_id: i64) -> Result<()>;

    /// 删除所有非 E2E 消息（TooLong 全局清理）
    async fn delete_all_non_e2e_messages(&self) -> Result<()>;

    /// 检查消息是否存在（去重用）
    async fn message_exists(&self, peer_type: i32, peer_id: i64, message_id: i64) -> Result<bool>;

    /// 通过 local_request_id 查询消息
    async fn get_message_by_local_request_id(
        &self,
        local_request_id: i64,
    ) -> Result<Option<LocalMessage>>;

    /// 向上加载消息历史
    async fn get_messages_backward(
        &self,
        peer_type: i32,
        peer_id: i64,
        before_id: i64,
        limit: usize,
    ) -> Result<Vec<LocalMessage>>;

    /// 向下加载消息历史
    async fn get_messages_forward(
        &self,
        peer_type: i32,
        peer_id: i64,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<LocalMessage>>;

    /// 定位加载（围绕指定消息）
    async fn get_messages_around(
        &self,
        peer_type: i32,
        peer_id: i64,
        around_id: i64,
        limit: usize,
    ) -> Result<Vec<LocalMessage>>;

    /// 获取会话中最大 message_id
    async fn get_max_message_id(&self, peer_type: i32, peer_id: i64) -> Result<Option<i64>>;

    /// 按关键词搜索消息（大小写不敏感）
    async fn search_messages(&self, query: &str, limit: usize) -> Result<Vec<LocalMessage>>;

    // =====================================================================
    // 组3: 会话管理 (§3.2.5)
    // =====================================================================

    /// 写入或更新会话
    async fn upsert_dialog(&self, dialog: &LocalDialog) -> Result<()>;

    /// 更新会话 top_message
    async fn update_dialog_top_message(
        &self,
        peer_type: i32,
        peer_id: i64,
        top_message: i64,
        date: i64,
    ) -> Result<()>;

    /// 更新已读状态
    async fn update_dialog_read_state(
        &self,
        peer_type: i32,
        peer_id: i64,
        read_inbox_max: Option<i64>,
        read_outbox_max: Option<i64>,
        unread_count: Option<i32>,
    ) -> Result<()>;

    /// 获取会话
    async fn get_dialog(&self, peer_type: i32, peer_id: i64) -> Result<Option<LocalDialog>>;

    /// 获取会话列表
    async fn get_dialogs(
        &self,
        folder_id: i32,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<LocalDialog>>;

    /// 删除所有会话
    async fn delete_all_dialogs(&self) -> Result<()>;

    // =====================================================================
    // 组4: 用户/联系人/群组 (§3.2.2-§3.2.12)
    // =====================================================================

    /// 批量写入用户缓存
    async fn upsert_users(&self, users: &[LocalUser]) -> Result<()>;

    /// 获取用户
    async fn get_user(&self, user_id: i64) -> Result<Option<LocalUser>>;

    /// 检查用户是否在本地缓存
    async fn user_exists(&self, user_id: i64) -> Result<bool>;

    /// 批量写入联系人
    async fn upsert_contacts(&self, contacts: &[LocalContact]) -> Result<()>;

    /// 获取所有联系人
    async fn get_contacts(&self) -> Result<Vec<LocalContact>>;

    /// 删除指定联系人（按 user_id）
    ///
    /// 默认实现为 no-op，用于兼容仅实现最小集合的存储后端。
    async fn delete_contact(&self, _user_id: i64) -> Result<()> {
        Ok(())
    }

    /// 清空联系人列表
    ///
    /// 默认实现为 no-op，用于兼容仅实现最小集合的存储后端。
    async fn clear_contacts(&self) -> Result<()> {
        Ok(())
    }

    /// 批量写入群组
    async fn upsert_chats(&self, chats: &[LocalChat]) -> Result<()>;

    /// 获取群组缓存。
    ///
    /// 默认实现返回 `None`，用于兼容仅实现最小集合的存储后端。
    async fn get_chat(&self, _chat_id: i64) -> Result<Option<LocalChat>> {
        Ok(None)
    }

    /// 批量写入频道/超级群
    async fn upsert_channels(&self, channels: &[LocalChannel]) -> Result<()>;

    /// 获取频道/超级群缓存。
    ///
    /// 默认实现返回 `None`，用于兼容仅实现最小集合的存储后端。
    async fn get_channel(&self, _channel_id: i64) -> Result<Option<LocalChannel>> {
        Ok(None)
    }

    /// 检查群组/频道是否在本地缓存
    async fn chat_exists(&self, chat_type: i32, chat_id: i64) -> Result<bool>;

    // =====================================================================
    // 组5: 消息空洞管理 (§2.3)
    // =====================================================================

    /// 创建初始空洞（首次打开会话, §2.3.3）
    async fn create_first_holes(
        &self,
        peer_type: i32,
        peer_id: i64,
        top_message_id: i64,
    ) -> Result<()>;

    /// 关闭空洞（加载消息后, §2.3.4）
    async fn close_holes_in_table(
        &self,
        peer_type: i32,
        peer_id: i64,
        min_id: i64,
        max_id: i64,
    ) -> Result<()>;

    /// 关闭媒体空洞
    async fn close_holes_in_media(
        &self,
        peer_type: i32,
        peer_id: i64,
        media_type: i32,
        min_id: i64,
        max_id: i64,
    ) -> Result<()>;

    /// 标记历史完成（§2.3.5 情况 C）
    async fn done_holes_in_table(&self, peer_type: i32, peer_id: i64, max_id: i64) -> Result<()>;

    /// 查询空洞
    async fn get_holes(&self, peer_type: i32, peer_id: i64) -> Result<Vec<MessageHole>>;

    /// 删除会话的所有空洞
    async fn delete_all_holes(&self, peer_type: i32, peer_id: i64) -> Result<()>;

    /// 删除全局所有空洞
    async fn delete_all_holes_global(&self) -> Result<()>;

    /// 检查是否已有空洞记录
    async fn has_holes(&self, peer_type: i32, peer_id: i64) -> Result<bool>;

    // =====================================================================
    // 组6: TooLong 清理 + 待处理更新队列 (§2.4 + §2.2.5)
    // =====================================================================

    /// updatesTooLong 完整清理（§2.4.1 步骤 2）
    async fn cleanup_for_too_long(&self) -> Result<()>;

    /// channelDifferenceTooLong 清理（§2.4.3）
    async fn cleanup_channel_for_too_long(&self, channel_id: i64) -> Result<()>;

    /// 暂存待处理更新
    async fn store_pending_update(&self, pending: &PendingUpdate) -> Result<()>;

    /// 获取并删除可应用的待处理更新
    async fn drain_applicable_pending_updates(
        &self,
        update_type: &str,
        up_to_seq: i64,
    ) -> Result<Vec<PendingUpdate>>;

    /// 清理过期的待处理更新
    async fn cleanup_expired_pending_updates(&self) -> Result<()>;

    // =====================================================================
    // 组7: 持久化请求 + 迁移 (§2.8)
    // =====================================================================

    /// 写入持久化请求
    async fn insert_pending_request(
        &self,
        method_id: i32,
        method_name: &str,
        params: &[u8],
        priority: i32,
        depends_on: Option<i64>,
    ) -> Result<i64>;

    /// 获取待执行的持久化请求（按优先级）
    async fn get_pending_requests(&self) -> Result<Vec<PendingRequest>>;

    /// 更新请求状态
    async fn update_pending_status(&self, local_request_id: i64, status: i32) -> Result<()>;

    /// 将 sending 重置为 pending（SDK 初始化时）
    async fn reset_sending_requests_to_pending(&self) -> Result<()>;

    /// 删除持久化请求
    async fn delete_pending_request(&self, local_request_id: i64) -> Result<()>;

    /// 获取数据库 schema 版本
    async fn get_schema_version(&self) -> Result<i32>;

    /// 执行迁移到最新版本
    async fn migrate_to_latest(&self) -> Result<()>;

    /// 执行数据保留清理（§20.1 + §20.4）并触发数据库维护（§20.3）
    async fn run_data_retention_cleanup(
        &self,
        max_message_age_days: Option<u64>,
        max_messages_per_dialog: Option<u64>,
        max_total_messages: Option<u64>,
        now_ts: i64,
        vacuum_interval_secs: i64,
    ) -> Result<UpdatesDataCleanupStats>;

    /// 获取数据库大小（字节，§20.3）
    async fn get_database_size_bytes(&self) -> Result<u64>;

    /// 读取存储统计信息
    async fn get_storage_stats(&self) -> Result<UpdatesStorageStats>;
}
