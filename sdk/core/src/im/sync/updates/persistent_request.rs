//! 持久化请求管理（§2.8）
//!
//! 管理发消息等重要操作的离线重试支持。

use super::storage::UpdatesStorage;
use super::types::{PendingRequest, PendingRequestStatus};
use crate::errors::SdkError;
use crate::group_channel_session::SessionRpcTransport;
use std::collections::HashSet;
use std::sync::Arc;
use tracing::{debug, warn};

/// 持久化请求管理器
#[allow(dead_code)]
pub struct PersistentRequestManager {
    storage: Arc<dyn UpdatesStorage>,
    rpc: Arc<dyn SessionRpcTransport>,
    max_retries: i32,
    retry_delays_secs: Vec<u64>,
}

impl PersistentRequestManager {
    pub fn new(
        storage: Arc<dyn UpdatesStorage>,
        rpc: Arc<dyn SessionRpcTransport>,
        max_retries: i32,
        retry_delays_secs: Vec<u64>,
    ) -> Self {
        Self {
            storage,
            rpc,
            max_retries,
            retry_delays_secs,
        }
    }

    /// 创建持久化请求（写入数据库 + 尝试立即发送）
    pub async fn submit(
        &self,
        method_id: i32,
        method_name: &str,
        params: Vec<u8>,
        priority: i32,
        depends_on: Option<i64>,
    ) -> std::result::Result<i64, SdkError> {
        Self::validate_request_input(method_id, method_name, depends_on)?;

        let local_request_id = self
            .storage
            .insert_pending_request(method_id, method_name, &params, priority, depends_on)
            .await?;
        debug!(
            local_request_id,
            method_id,
            method_name,
            priority,
            depends_on,
            max_retries = self.max_retries,
            retry_delays = ?self.retry_delays_secs,
            "persistent request stored"
        );

        if let Err(err) = self
            .try_send_request(local_request_id, method_id, params.as_slice())
            .await
        {
            // 提交成功（已落库）但即时发送失败，不向上抛错，交由恢复/手动重试处理。
            warn!(
                local_request_id,
                method_id,
                error = %err,
                "persistent request immediate send failed; request kept for retry"
            );
        }

        Ok(local_request_id)
    }

    /// SDK 初始化时恢复未完成请求（§2.8.3）
    pub async fn recover_pending(&self) -> std::result::Result<(), SdkError> {
        self.storage.reset_sending_requests_to_pending().await?;
        let mut requests = self.storage.get_pending_requests().await?;
        requests.retain(|request| {
            matches!(
                request.status,
                PendingRequestStatus::Pending | PendingRequestStatus::Sending
            )
        });
        if requests.is_empty() {
            debug!("no pending requests to recover");
            return Ok(());
        }

        // 高优先级先发送；优先级相同时按创建时间、再按本地 ID 升序。
        requests.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.local_request_id.cmp(&b.local_request_id))
        });

        let all_ids: HashSet<i64> = requests.iter().map(|req| req.local_request_id).collect();
        let mut succeeded = HashSet::new();
        let mut unresolved = requests;
        let mut round = 0usize;

        while !unresolved.is_empty() {
            round += 1;
            let mut progressed = false;
            let mut next_round = Vec::new();

            for request in unresolved {
                if !self.dependency_satisfied(&request, &all_ids, &succeeded) {
                    next_round.push(request);
                    continue;
                }

                progressed = true;
                let local_request_id = request.local_request_id;
                let method_id = request.method_id;
                match self
                    .try_send_request(local_request_id, method_id, request.params_data.as_slice())
                    .await
                {
                    Ok(()) => {
                        succeeded.insert(local_request_id);
                    }
                    Err(err) => {
                        warn!(
                            local_request_id,
                            method_id,
                            error = %err,
                            "recover pending request failed"
                        );
                    }
                }
            }

            if !progressed {
                for request in next_round {
                    warn!(
                        local_request_id = request.local_request_id,
                        depends_on = request.depends_on,
                        "pending request blocked by unsatisfied dependency, mark failed"
                    );
                    self.storage
                        .update_pending_status(
                            request.local_request_id,
                            PendingRequestStatus::Failed as i32,
                        )
                        .await?;
                }
                break;
            }

            unresolved = next_round;
            debug!(
                round,
                succeeded_count = succeeded.len(),
                remaining = unresolved.len(),
                "pending request recovery round completed"
            );
        }

        Ok(())
    }

    /// 用户重试失败的请求
    pub async fn retry_failed(&self, local_request_id: i64) -> std::result::Result<(), SdkError> {
        if local_request_id <= 0 {
            return Err(SdkError::invalid_input(
                "local_request_id must be positive for retry",
            ));
        }

        let pending = self.storage.get_pending_requests().await?;
        let Some(target) = pending
            .into_iter()
            .find(|request| request.local_request_id == local_request_id)
        else {
            return Err(SdkError::invalid_input(format!(
                "pending request not found: {}",
                local_request_id
            )));
        };

        self.storage
            .update_pending_status(local_request_id, PendingRequestStatus::Pending as i32)
            .await?;

        self.try_send_request(
            local_request_id,
            target.method_id,
            target.params_data.as_slice(),
        )
        .await
    }

    /// 用户取消失败的请求
    pub async fn cancel_failed(&self, local_request_id: i64) -> std::result::Result<(), SdkError> {
        if local_request_id <= 0 {
            return Err(SdkError::invalid_input(
                "local_request_id must be positive for cancel",
            ));
        }

        self.storage
            .delete_pending_request(local_request_id)
            .await?;
        debug!(local_request_id, "cancelled failed persistent request");
        Ok(())
    }

    fn validate_request_input(
        method_id: i32,
        method_name: &str,
        depends_on: Option<i64>,
    ) -> std::result::Result<(), SdkError> {
        if method_id == 0 {
            return Err(SdkError::invalid_input("method_id cannot be zero"));
        }
        if method_name.trim().is_empty() {
            return Err(SdkError::invalid_input("method_name cannot be empty"));
        }
        if let Some(depends_on_id) = depends_on {
            if depends_on_id <= 0 {
                return Err(SdkError::invalid_input(
                    "depends_on must be positive when provided",
                ));
            }
        }
        Ok(())
    }

    fn dependency_satisfied(
        &self,
        request: &PendingRequest,
        all_ids: &HashSet<i64>,
        succeeded: &HashSet<i64>,
    ) -> bool {
        match request.depends_on {
            None => true,
            Some(depends_on_id) => {
                // 依赖不在当前恢复集合中，视为已在历史轮次完成。
                !all_ids.contains(&depends_on_id) || succeeded.contains(&depends_on_id)
            }
        }
    }

    async fn try_send_request(
        &self,
        local_request_id: i64,
        method_id: i32,
        params: &[u8],
    ) -> std::result::Result<(), SdkError> {
        self.storage
            .update_pending_status(local_request_id, PendingRequestStatus::Sending as i32)
            .await?;

        match self.rpc.call(method_id, params.to_vec()).await {
            Ok(remote_request_id) => {
                self.storage
                    .update_pending_status(local_request_id, PendingRequestStatus::Success as i32)
                    .await?;
                self.storage
                    .delete_pending_request(local_request_id)
                    .await?;
                debug!(
                    local_request_id,
                    method_id, remote_request_id, "persistent request sent successfully"
                );
                Ok(())
            }
            Err(err) => {
                let next_status = PendingRequestStatus::Failed;
                self.storage
                    .update_pending_status(local_request_id, next_status as i32)
                    .await?;
                warn!(
                    local_request_id,
                    method_id,
                    status = ?next_status,
                    error = %err,
                    "persistent request send failed"
                );
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PersistentRequestManager;
    use crate::errors::SdkError;
    use crate::group_channel_session::SessionRpcTransport;
    #[cfg(not(target_arch = "wasm32"))]
    use crate::updates::native_storage::RusqliteUpdatesStorage;
    use crate::updates::storage::UpdatesStorage;
    use crate::updates::types::{
        LocalChannel, LocalChat, LocalContact, LocalDialog, LocalMessage, LocalUpdatesState,
        LocalUser, MessageHole, PendingRequest, PendingRequestStatus, PendingUpdate,
    };
    use async_trait::async_trait;
    use std::collections::HashSet;
    use std::sync::Arc;
    #[cfg(not(target_arch = "wasm32"))]
    use tempfile::tempdir;
    use tokio::sync::Mutex;

    #[derive(Default)]
    struct MockStorageState {
        next_id: i64,
        pending_requests: Vec<PendingRequest>,
        insert_calls: Vec<(i32, String, Vec<u8>, i32, Option<i64>)>,
        status_updates: Vec<(i64, i32)>,
        deleted_ids: Vec<i64>,
        reset_called: usize,
    }

    #[derive(Default)]
    struct MockStorage {
        state: Mutex<MockStorageState>,
    }

    impl MockStorage {
        async fn with_pending_requests(requests: Vec<PendingRequest>) -> Self {
            Self {
                state: Mutex::new(MockStorageState {
                    next_id: requests
                        .iter()
                        .map(|request| request.local_request_id)
                        .max()
                        .unwrap_or(0),
                    pending_requests: requests,
                    ..MockStorageState::default()
                }),
            }
        }

        async fn status_updates(&self) -> Vec<(i64, i32)> {
            self.state.lock().await.status_updates.clone()
        }

        async fn deleted_ids(&self) -> Vec<i64> {
            self.state.lock().await.deleted_ids.clone()
        }

        async fn reset_called(&self) -> usize {
            self.state.lock().await.reset_called
        }

        async fn insert_calls_len(&self) -> usize {
            self.state.lock().await.insert_calls.len()
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    impl UpdatesStorage for MockStorage {
        async fn get_updates_state(&self) -> crate::updates::storage::Result<LocalUpdatesState> {
            Ok(LocalUpdatesState::default())
        }

        async fn save_updates_state(
            &self,
            _state: &LocalUpdatesState,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn get_channel_pts(&self, _channel_id: i64) -> crate::updates::storage::Result<i32> {
            Ok(0)
        }

        async fn save_channel_pts(
            &self,
            _channel_id: i64,
            _pts: i32,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn delete_all_channel_pts(&self) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn upsert_message(
            &self,
            _message: &LocalMessage,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn upsert_messages(
            &self,
            _messages: &[LocalMessage],
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn delete_messages(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _message_ids: &[i64],
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn lookup_message_coords_by_ids(
            &self,
            _message_ids: &[i64],
        ) -> crate::updates::storage::Result<Vec<(i32, i64, i64)>> {
            Ok(Vec::new())
        }

        async fn delete_messages_by_peer(
            &self,
            _peer_type: i32,
            _peer_id: i64,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn delete_all_non_e2e_messages(&self) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn message_exists(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _message_id: i64,
        ) -> crate::updates::storage::Result<bool> {
            Ok(false)
        }

        async fn get_message_by_local_request_id(
            &self,
            _local_request_id: i64,
        ) -> crate::updates::storage::Result<Option<LocalMessage>> {
            Ok(None)
        }

        async fn get_messages_backward(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _before_id: i64,
            _limit: usize,
        ) -> crate::updates::storage::Result<Vec<LocalMessage>> {
            Ok(Vec::new())
        }

        async fn get_messages_forward(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _after_id: i64,
            _limit: usize,
        ) -> crate::updates::storage::Result<Vec<LocalMessage>> {
            Ok(Vec::new())
        }

        async fn get_messages_around(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _around_id: i64,
            _limit: usize,
        ) -> crate::updates::storage::Result<Vec<LocalMessage>> {
            Ok(Vec::new())
        }

        async fn get_max_message_id(
            &self,
            _peer_type: i32,
            _peer_id: i64,
        ) -> crate::updates::storage::Result<Option<i64>> {
            Ok(None)
        }

        async fn search_messages(
            &self,
            _query: &str,
            _limit: usize,
        ) -> crate::updates::storage::Result<Vec<LocalMessage>> {
            Ok(Vec::new())
        }

        async fn upsert_dialog(
            &self,
            _dialog: &LocalDialog,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn update_dialog_top_message(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _top_message: i64,
            _date: i64,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn update_dialog_read_state(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _read_inbox_max: Option<i64>,
            _read_outbox_max: Option<i64>,
            _unread_count: Option<i32>,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn get_dialog(
            &self,
            _peer_type: i32,
            _peer_id: i64,
        ) -> crate::updates::storage::Result<Option<LocalDialog>> {
            Ok(None)
        }

        async fn get_dialogs(
            &self,
            _folder_id: i32,
            _limit: usize,
            _offset: usize,
        ) -> crate::updates::storage::Result<Vec<LocalDialog>> {
            Ok(Vec::new())
        }

        async fn delete_all_dialogs(&self) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn upsert_users(&self, _users: &[LocalUser]) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn get_user(
            &self,
            _user_id: i64,
        ) -> crate::updates::storage::Result<Option<LocalUser>> {
            Ok(None)
        }

        async fn user_exists(&self, _user_id: i64) -> crate::updates::storage::Result<bool> {
            Ok(false)
        }

        async fn upsert_contacts(
            &self,
            _contacts: &[LocalContact],
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn get_contacts(&self) -> crate::updates::storage::Result<Vec<LocalContact>> {
            Ok(Vec::new())
        }

        async fn upsert_chats(&self, _chats: &[LocalChat]) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn upsert_channels(
            &self,
            _channels: &[LocalChannel],
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn chat_exists(
            &self,
            _chat_type: i32,
            _chat_id: i64,
        ) -> crate::updates::storage::Result<bool> {
            Ok(false)
        }

        async fn create_first_holes(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _top_message_id: i64,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn close_holes_in_table(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _min_id: i64,
            _max_id: i64,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn close_holes_in_media(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _media_type: i32,
            _min_id: i64,
            _max_id: i64,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn done_holes_in_table(
            &self,
            _peer_type: i32,
            _peer_id: i64,
            _max_id: i64,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn get_holes(
            &self,
            _peer_type: i32,
            _peer_id: i64,
        ) -> crate::updates::storage::Result<Vec<MessageHole>> {
            Ok(Vec::new())
        }

        async fn delete_all_holes(
            &self,
            _peer_type: i32,
            _peer_id: i64,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn delete_all_holes_global(&self) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn has_holes(
            &self,
            _peer_type: i32,
            _peer_id: i64,
        ) -> crate::updates::storage::Result<bool> {
            Ok(false)
        }

        async fn cleanup_for_too_long(&self) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn cleanup_channel_for_too_long(
            &self,
            _channel_id: i64,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn store_pending_update(
            &self,
            _pending: &PendingUpdate,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn drain_applicable_pending_updates(
            &self,
            _update_type: &str,
            _up_to_seq: i64,
        ) -> crate::updates::storage::Result<Vec<PendingUpdate>> {
            Ok(Vec::new())
        }

        async fn cleanup_expired_pending_updates(&self) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn insert_pending_request(
            &self,
            method_id: i32,
            method_name: &str,
            params: &[u8],
            priority: i32,
            depends_on: Option<i64>,
        ) -> crate::updates::storage::Result<i64> {
            let mut state = self.state.lock().await;
            state.next_id += 1;
            let local_request_id = state.next_id;
            state.insert_calls.push((
                method_id,
                method_name.to_string(),
                params.to_vec(),
                priority,
                depends_on,
            ));
            state.pending_requests.push(PendingRequest {
                local_request_id,
                method_id,
                method_name: method_name.to_string(),
                params_data: params.to_vec(),
                created_at: local_request_id,
                retry_count: 0,
                max_retries: 3,
                status: PendingRequestStatus::Pending,
                last_error: None,
                depends_on,
                priority,
                extra_data: None,
            });
            Ok(local_request_id)
        }

        async fn get_pending_requests(
            &self,
        ) -> crate::updates::storage::Result<Vec<PendingRequest>> {
            Ok(self.state.lock().await.pending_requests.clone())
        }

        async fn update_pending_status(
            &self,
            local_request_id: i64,
            status: i32,
        ) -> crate::updates::storage::Result<()> {
            let mut state = self.state.lock().await;
            state.status_updates.push((local_request_id, status));
            if let Some(request) = state
                .pending_requests
                .iter_mut()
                .find(|request| request.local_request_id == local_request_id)
            {
                request.status = match status {
                    0 => PendingRequestStatus::Pending,
                    1 => PendingRequestStatus::Sending,
                    2 => PendingRequestStatus::Success,
                    3 => PendingRequestStatus::Failed,
                    5 => PendingRequestStatus::Expired,
                    _ => PendingRequestStatus::Failed,
                };
            }
            Ok(())
        }

        async fn reset_sending_requests_to_pending(&self) -> crate::updates::storage::Result<()> {
            let mut state = self.state.lock().await;
            state.reset_called += 1;
            for request in &mut state.pending_requests {
                if request.status == PendingRequestStatus::Sending {
                    request.status = PendingRequestStatus::Pending;
                }
            }
            Ok(())
        }

        async fn delete_pending_request(
            &self,
            local_request_id: i64,
        ) -> crate::updates::storage::Result<()> {
            let mut state = self.state.lock().await;
            state.deleted_ids.push(local_request_id);
            state
                .pending_requests
                .retain(|request| request.local_request_id != local_request_id);
            Ok(())
        }

        async fn get_schema_version(&self) -> crate::updates::storage::Result<i32> {
            Ok(1)
        }

        async fn migrate_to_latest(&self) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn run_data_retention_cleanup(
            &self,
            _max_message_age_days: Option<u64>,
            _max_messages_per_dialog: Option<u64>,
            _max_total_messages: Option<u64>,
            _now_ts: i64,
            _vacuum_interval_secs: i64,
        ) -> crate::updates::storage::Result<crate::updates::types::UpdatesDataCleanupStats>
        {
            Ok(crate::updates::types::UpdatesDataCleanupStats::default())
        }

        async fn get_database_size_bytes(&self) -> crate::updates::storage::Result<u64> {
            Ok(0)
        }

        async fn get_storage_stats(
            &self,
        ) -> crate::updates::storage::Result<crate::updates::types::UpdatesStorageStats> {
            Ok(crate::updates::types::UpdatesStorageStats::default())
        }
    }

    #[derive(Default)]
    struct MockRpc {
        calls: Mutex<Vec<(i32, Vec<u8>)>>,
        fail_methods: Mutex<HashSet<i32>>,
    }

    impl MockRpc {
        async fn set_fail_method(&self, method_id: i32, should_fail: bool) {
            let mut fail_methods = self.fail_methods.lock().await;
            if should_fail {
                fail_methods.insert(method_id);
            } else {
                fail_methods.remove(&method_id);
            }
        }

        async fn method_calls(&self) -> Vec<i32> {
            self.calls
                .lock()
                .await
                .iter()
                .map(|(method_id, _)| *method_id)
                .collect()
        }
    }

    #[async_trait(?Send)]
    impl SessionRpcTransport for MockRpc {
        async fn call(&self, method_id: i32, payload: Vec<u8>) -> crate::errors::Result<i64> {
            self.calls.lock().await.push((method_id, payload));
            if self.fail_methods.lock().await.contains(&method_id) {
                return Err(SdkError::network(format!(
                    "mock send failure for method {}",
                    method_id
                )));
            }
            Ok(method_id as i64)
        }
    }

    fn request(
        local_request_id: i64,
        method_id: i32,
        priority: i32,
        depends_on: Option<i64>,
        status: PendingRequestStatus,
    ) -> PendingRequest {
        PendingRequest {
            local_request_id,
            method_id,
            method_name: format!("method_{}", method_id),
            params_data: vec![method_id as u8],
            created_at: local_request_id,
            retry_count: 0,
            max_retries: 3,
            status,
            last_error: None,
            depends_on,
            priority,
            extra_data: None,
        }
    }

    #[tokio::test]
    async fn submit_persists_and_sends_successfully() {
        let storage = Arc::new(MockStorage::default());
        let rpc = Arc::new(MockRpc::default());
        let manager = PersistentRequestManager::new(storage.clone(), rpc.clone(), 3, vec![1, 2, 4]);

        let request_id = manager
            .submit(1001, "messages.sendMessage", vec![1, 2, 3], 5, None)
            .await
            .expect("submit should succeed");

        assert_eq!(request_id, 1);
        assert_eq!(storage.insert_calls_len().await, 1);
        assert_eq!(rpc.method_calls().await, vec![1001]);
        assert_eq!(
            storage.status_updates().await,
            vec![
                (request_id, PendingRequestStatus::Sending as i32),
                (request_id, PendingRequestStatus::Success as i32)
            ]
        );
        assert_eq!(storage.deleted_ids().await, vec![request_id]);
    }

    #[tokio::test]
    async fn submit_keeps_request_when_immediate_send_fails() {
        let storage = Arc::new(MockStorage::default());
        let rpc = Arc::new(MockRpc::default());
        rpc.set_fail_method(2002, true).await;
        let manager = PersistentRequestManager::new(storage.clone(), rpc, 3, vec![1, 2, 4]);

        let request_id = manager
            .submit(2002, "messages.forwardMessages", vec![9], 1, None)
            .await
            .expect("submit should still succeed after persistence");

        assert_eq!(
            storage.status_updates().await,
            vec![
                (request_id, PendingRequestStatus::Sending as i32),
                (request_id, PendingRequestStatus::Failed as i32)
            ]
        );
        assert!(storage.deleted_ids().await.is_empty());
    }

    #[tokio::test]
    async fn recover_pending_replays_with_dependency_order() {
        let storage = Arc::new(
            MockStorage::with_pending_requests(vec![
                request(2, 3002, 10, Some(1), PendingRequestStatus::Pending),
                request(1, 3001, 1, None, PendingRequestStatus::Pending),
            ])
            .await,
        );
        let rpc = Arc::new(MockRpc::default());
        let manager = PersistentRequestManager::new(storage.clone(), rpc.clone(), 3, vec![1, 2, 4]);

        manager
            .recover_pending()
            .await
            .expect("recover should succeed");

        assert_eq!(storage.reset_called().await, 1);
        // 请求 2 依赖请求 1，最终调用顺序应为 1 -> 2
        assert_eq!(rpc.method_calls().await, vec![3001, 3002]);
        assert_eq!(storage.deleted_ids().await, vec![1, 2]);
    }

    #[tokio::test]
    async fn retry_failed_retries_target_request() {
        let storage = Arc::new(
            MockStorage::with_pending_requests(vec![request(
                9,
                9009,
                1,
                None,
                PendingRequestStatus::Failed,
            )])
            .await,
        );
        let rpc = Arc::new(MockRpc::default());
        let manager = PersistentRequestManager::new(storage.clone(), rpc.clone(), 3, vec![1, 2, 4]);

        manager.retry_failed(9).await.expect("retry should succeed");

        assert_eq!(rpc.method_calls().await, vec![9009]);
        assert_eq!(
            storage.status_updates().await,
            vec![
                (9, PendingRequestStatus::Pending as i32),
                (9, PendingRequestStatus::Sending as i32),
                (9, PendingRequestStatus::Success as i32)
            ]
        );
    }

    #[tokio::test]
    async fn cancel_failed_deletes_request() {
        let storage = Arc::new(
            MockStorage::with_pending_requests(vec![request(
                10,
                1010,
                1,
                None,
                PendingRequestStatus::Failed,
            )])
            .await,
        );
        let rpc = Arc::new(MockRpc::default());
        let manager = PersistentRequestManager::new(storage.clone(), rpc, 3, vec![1, 2, 4]);

        manager
            .cancel_failed(10)
            .await
            .expect("cancel should succeed");

        assert_eq!(storage.deleted_ids().await, vec![10]);
    }

    #[tokio::test]
    async fn input_validation_rejects_invalid_submit_and_retry() {
        let storage = Arc::new(MockStorage::default());
        let rpc = Arc::new(MockRpc::default());
        let manager = PersistentRequestManager::new(storage, rpc, 3, vec![1, 2, 4]);

        let err = manager
            .submit(0, "x", Vec::new(), 0, None)
            .await
            .expect_err("zero method id should fail");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));

        let err = manager
            .submit(1, "   ", Vec::new(), 0, None)
            .await
            .expect_err("blank method name should fail");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));

        let err = manager
            .submit(1, "ok", Vec::new(), 0, Some(0))
            .await
            .expect_err("invalid dependency id should fail");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));

        let err = manager
            .retry_failed(0)
            .await
            .expect_err("invalid request id should fail");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn retry_failed_returns_error_when_request_not_found() {
        let storage = Arc::new(MockStorage::default());
        let rpc = Arc::new(MockRpc::default());
        let manager = PersistentRequestManager::new(storage, rpc, 3, vec![1, 2, 4]);

        let err = manager
            .retry_failed(123)
            .await
            .expect_err("missing request should fail");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn recover_pending_marks_request_failed_when_dependency_never_succeeds() {
        let storage = Arc::new(
            MockStorage::with_pending_requests(vec![
                request(20, 2000, 10, None, PendingRequestStatus::Pending),
                request(21, 2100, 5, Some(20), PendingRequestStatus::Pending),
            ])
            .await,
        );
        let rpc = Arc::new(MockRpc::default());
        rpc.set_fail_method(2000, true).await;
        let manager = PersistentRequestManager::new(storage.clone(), rpc, 3, vec![1, 2, 4]);

        manager
            .recover_pending()
            .await
            .expect("recover should not hard fail on blocked dependency");

        assert_eq!(
            storage.status_updates().await,
            vec![
                (20, PendingRequestStatus::Sending as i32),
                (20, PendingRequestStatus::Failed as i32),
                (21, PendingRequestStatus::Failed as i32)
            ]
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn recover_pending_replays_requests_loaded_from_native_storage() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;

        let first_id = storage
            .insert_pending_request(4001, "messages.sendMessage", &[1], 10, None)
            .await
            .expect("insert first pending request");
        let second_id = storage
            .insert_pending_request(4002, "messages.sendMedia", &[2], 5, Some(first_id))
            .await
            .expect("insert second pending request");
        storage
            .update_pending_status(first_id, PendingRequestStatus::Sending as i32)
            .await
            .expect("mark first as sending to simulate crash");

        let rpc = Arc::new(MockRpc::default());
        let manager = PersistentRequestManager::new(storage.clone(), rpc.clone(), 3, vec![1, 2, 4]);
        manager
            .recover_pending()
            .await
            .expect("recover pending from native storage");

        assert_eq!(
            rpc.method_calls().await,
            vec![4001, 4002],
            "recover should replay persisted requests in dependency order"
        );
        assert!(
            storage
                .get_pending_requests()
                .await
                .expect("load pending requests")
                .is_empty(),
            "recovered requests should be deleted after successful replay"
        );

        // 防止测试中 second_id 未被使用时触发告警。
        assert!(second_id > first_id);
    }
}
