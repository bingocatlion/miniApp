//! 消息空洞管理（§2.3）

use super::storage::UpdatesStorage;
use crate::errors::SdkError;
use std::sync::Arc;
use tracing::debug;

/// 消息空洞管理器
///
/// 包装 UpdatesStorage 的空洞方法，提供更高层的加载策略逻辑。
pub struct HoleManager {
    storage: Arc<dyn UpdatesStorage>,
}

impl HoleManager {
    pub fn new(storage: Arc<dyn UpdatesStorage>) -> Self {
        Self { storage }
    }

    fn validate_peer(peer_type: i32, peer_id: i64) -> std::result::Result<(), SdkError> {
        if peer_type <= 0 {
            return Err(SdkError::invalid_input("peer_type must be > 0"));
        }
        if peer_id <= 0 {
            return Err(SdkError::invalid_input("peer_id must be > 0"));
        }
        Ok(())
    }

    /// 确保会话有空洞记录（首次打开时调用, §2.3.3）
    pub async fn ensure_holes_initialized(
        &self,
        peer_type: i32,
        peer_id: i64,
        top_message_id: i64,
    ) -> std::result::Result<(), SdkError> {
        Self::validate_peer(peer_type, peer_id)?;
        if top_message_id <= 0 {
            return Err(SdkError::invalid_input("top_message_id must be > 0"));
        }

        let has_holes = self.storage.has_holes(peer_type, peer_id).await?;
        if has_holes {
            debug!(
                peer_type,
                peer_id, top_message_id, "holes already initialized for peer"
            );
            return Ok(());
        }

        self.storage
            .create_first_holes(peer_type, peer_id, top_message_id)
            .await?;
        debug!(
            peer_type,
            peer_id, top_message_id, "initialized first message holes for peer"
        );
        Ok(())
    }

    /// 消息加载策略判断（§2.3.5）
    ///
    /// 返回：是否需要从服务器加载（有空洞覆盖目标范围）
    pub async fn needs_server_load(
        &self,
        peer_type: i32,
        peer_id: i64,
        around_id: i64,
    ) -> std::result::Result<bool, SdkError> {
        Self::validate_peer(peer_type, peer_id)?;
        if around_id <= 0 {
            return Err(SdkError::invalid_input("around_id must be > 0"));
        }

        let holes = self.storage.get_holes(peer_type, peer_id).await?;
        let need_load = holes.iter().any(|hole| {
            let start = hole.hole_start.min(hole.hole_end);
            let end = hole.hole_start.max(hole.hole_end);
            around_id >= start && around_id <= end
        });

        debug!(
            peer_type,
            peer_id,
            around_id,
            hole_count = holes.len(),
            need_server_load = need_load,
            "evaluated message hole server-load decision"
        );
        Ok(need_load)
    }

    /// 加载完成后更新空洞（§2.3.5 步骤 3）
    pub async fn on_messages_loaded(
        &self,
        peer_type: i32,
        peer_id: i64,
        min_id: i64,
        max_id: i64,
        is_empty: bool,
    ) -> std::result::Result<(), SdkError> {
        Self::validate_peer(peer_type, peer_id)?;
        if min_id <= 0 || max_id <= 0 {
            return Err(SdkError::invalid_input("message range ids must be > 0"));
        }
        if min_id > max_id {
            return Err(SdkError::invalid_input("min_id must be <= max_id"));
        }

        if is_empty {
            self.storage
                .done_holes_in_table(peer_type, peer_id, max_id)
                .await?;
            debug!(
                peer_type,
                peer_id, min_id, max_id, "messages loaded empty, marked holes as done"
            );
        } else {
            self.storage
                .close_holes_in_table(peer_type, peer_id, min_id, max_id)
                .await?;
            debug!(
                peer_type,
                peer_id, min_id, max_id, "messages loaded with data, closed hole range"
            );
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::HoleManager;
    use super::UpdatesStorage;
    use crate::updates::types::{
        LocalChannel, LocalChat, LocalContact, LocalDialog, LocalMessage, LocalUpdatesState,
        LocalUser, MessageHole, PendingRequest, PendingUpdate,
    };
    use async_trait::async_trait;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    #[derive(Default)]
    struct TestStorageState {
        has_holes: bool,
        holes: Vec<MessageHole>,
        create_calls: Vec<(i32, i64, i64)>,
        close_calls: Vec<(i32, i64, i64, i64)>,
        done_calls: Vec<(i32, i64, i64)>,
    }

    #[derive(Default)]
    struct TestStorage {
        state: Mutex<TestStorageState>,
    }

    impl TestStorage {
        async fn set_has_holes(&self, value: bool) {
            self.state.lock().await.has_holes = value;
        }

        async fn set_holes(&self, holes: Vec<MessageHole>) {
            self.state.lock().await.holes = holes;
        }

        async fn create_calls(&self) -> Vec<(i32, i64, i64)> {
            self.state.lock().await.create_calls.clone()
        }

        async fn close_calls(&self) -> Vec<(i32, i64, i64, i64)> {
            self.state.lock().await.close_calls.clone()
        }

        async fn done_calls(&self) -> Vec<(i32, i64, i64)> {
            self.state.lock().await.done_calls.clone()
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    impl UpdatesStorage for TestStorage {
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
            peer_type: i32,
            peer_id: i64,
            top_message_id: i64,
        ) -> crate::updates::storage::Result<()> {
            let mut state = self.state.lock().await;
            state
                .create_calls
                .push((peer_type, peer_id, top_message_id));
            state.has_holes = true;
            Ok(())
        }

        async fn close_holes_in_table(
            &self,
            peer_type: i32,
            peer_id: i64,
            min_id: i64,
            max_id: i64,
        ) -> crate::updates::storage::Result<()> {
            self.state
                .lock()
                .await
                .close_calls
                .push((peer_type, peer_id, min_id, max_id));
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
            peer_type: i32,
            peer_id: i64,
            max_id: i64,
        ) -> crate::updates::storage::Result<()> {
            self.state
                .lock()
                .await
                .done_calls
                .push((peer_type, peer_id, max_id));
            Ok(())
        }

        async fn get_holes(
            &self,
            _peer_type: i32,
            _peer_id: i64,
        ) -> crate::updates::storage::Result<Vec<MessageHole>> {
            Ok(self.state.lock().await.holes.clone())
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
            Ok(self.state.lock().await.has_holes)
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
            _method_id: i32,
            _method_name: &str,
            _params: &[u8],
            _priority: i32,
            _depends_on: Option<i64>,
        ) -> crate::updates::storage::Result<i64> {
            Ok(1)
        }

        async fn get_pending_requests(
            &self,
        ) -> crate::updates::storage::Result<Vec<PendingRequest>> {
            Ok(Vec::new())
        }

        async fn update_pending_status(
            &self,
            _local_request_id: i64,
            _status: i32,
        ) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn reset_sending_requests_to_pending(&self) -> crate::updates::storage::Result<()> {
            Ok(())
        }

        async fn delete_pending_request(
            &self,
            _local_request_id: i64,
        ) -> crate::updates::storage::Result<()> {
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

    #[tokio::test]
    async fn ensure_holes_initialized_creates_when_missing() {
        let storage = Arc::new(TestStorage::default());
        storage.set_has_holes(false).await;
        let manager = HoleManager::new(storage.clone());

        manager
            .ensure_holes_initialized(1, 100, 888)
            .await
            .expect("init holes should succeed");

        assert_eq!(storage.create_calls().await, vec![(1, 100, 888)]);
    }

    #[tokio::test]
    async fn ensure_holes_initialized_skips_when_already_present() {
        let storage = Arc::new(TestStorage::default());
        storage.set_has_holes(true).await;
        let manager = HoleManager::new(storage.clone());

        manager
            .ensure_holes_initialized(2, 200, 999)
            .await
            .expect("existing holes should skip creation");

        assert!(storage.create_calls().await.is_empty());
    }

    #[tokio::test]
    async fn needs_server_load_matches_hole_range() {
        let storage = Arc::new(TestStorage::default());
        storage
            .set_holes(vec![
                MessageHole {
                    peer_type: 1,
                    peer_id: 100,
                    hole_start: 10,
                    hole_end: 20,
                },
                MessageHole {
                    peer_type: 1,
                    peer_id: 100,
                    hole_start: 40,
                    hole_end: 35, // reverse order still treated as [35,40]
                },
            ])
            .await;
        let manager = HoleManager::new(storage);

        assert!(manager
            .needs_server_load(1, 100, 18)
            .await
            .expect("hole in range should require server"));
        assert!(manager
            .needs_server_load(1, 100, 37)
            .await
            .expect("reverse hole range should be handled"));
        assert!(!manager
            .needs_server_load(1, 100, 99)
            .await
            .expect("outside hole ranges should not require server"));
    }

    #[tokio::test]
    async fn on_messages_loaded_routes_to_close_or_done() {
        let storage = Arc::new(TestStorage::default());
        let manager = HoleManager::new(storage.clone());

        manager
            .on_messages_loaded(1, 10, 100, 120, false)
            .await
            .expect("close holes path should succeed");
        manager
            .on_messages_loaded(1, 10, 121, 130, true)
            .await
            .expect("done holes path should succeed");

        assert_eq!(storage.close_calls().await, vec![(1, 10, 100, 120)]);
        assert_eq!(storage.done_calls().await, vec![(1, 10, 130)]);
    }

    #[tokio::test]
    async fn input_validation_rejects_invalid_ranges_and_peer() {
        let storage = Arc::new(TestStorage::default());
        let manager = HoleManager::new(storage);

        let err = manager
            .ensure_holes_initialized(0, 1, 1)
            .await
            .expect_err("invalid peer_type should fail");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));

        let err = manager
            .needs_server_load(1, -1, 1)
            .await
            .expect_err("invalid peer_id should fail");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));

        let err = manager
            .on_messages_loaded(1, 1, 20, 10, false)
            .await
            .expect_err("invalid message range should fail");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));
    }
}
