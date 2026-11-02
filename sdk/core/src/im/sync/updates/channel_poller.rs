//! 频道/超级群轮询管理（§2.6）

use crate::lock::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use tracing::{debug, warn};

/// 频道轮询管理器
pub struct ChannelPollManager {
    /// 正在轮询的频道及其间隔
    active_polls: Arc<Mutex<HashMap<i64, ChannelPollState>>>,
    /// 最大并发轮询数
    max_concurrent: usize,
    /// 默认轮询间隔（秒）
    default_timeout_secs: u64,
}

struct ChannelPollState {
    timeout_secs: u64,
    last_poll_at: i64,
}

impl ChannelPollManager {
    fn normalize_timeout(&self, timeout_secs: Option<u64>) -> u64 {
        match timeout_secs {
            Some(timeout) if timeout > 0 => timeout,
            _ => self.default_timeout_secs.max(1),
        }
    }

    fn now_ts() -> i64 {
        crate::time::utc_now().timestamp()
    }

    pub fn new(max_concurrent: usize, default_timeout_secs: u64) -> Self {
        Self {
            active_polls: Arc::new(Mutex::new(HashMap::new())),
            max_concurrent: max_concurrent.max(1),
            default_timeout_secs: default_timeout_secs.max(1),
        }
    }

    /// 开始轮询某个频道
    pub fn start_polling(&self, channel_id: i64, timeout_secs: Option<u64>) {
        let timeout_secs = self.normalize_timeout(timeout_secs);
        let mut polls = self.active_polls.lock();

        if let Some(state) = polls.get_mut(&channel_id) {
            state.timeout_secs = timeout_secs;
            state.last_poll_at = Self::now_ts();
            debug!(
                channel_id,
                timeout_secs, "updated existing channel poll configuration"
            );
            return;
        }

        if polls.len() >= self.max_concurrent {
            warn!(
                channel_id,
                max_concurrent = self.max_concurrent,
                "channel poll capacity reached, skip registering new channel"
            );
            return;
        }

        polls.insert(
            channel_id,
            ChannelPollState {
                timeout_secs,
                last_poll_at: Self::now_ts(),
            },
        );
        debug!(channel_id, timeout_secs, "registered channel polling");
    }

    /// 停止轮询某个频道
    pub fn stop_polling(&self, channel_id: i64) {
        let mut polls = self.active_polls.lock();
        let existed = polls.remove(&channel_id).is_some();
        debug!(channel_id, existed, "stopped channel polling");
    }

    /// 停止所有轮询
    pub fn stop_all(&self) {
        let mut polls = self.active_polls.lock();
        let removed = polls.len();
        polls.clear();
        debug!(removed, "stopped all channel polling");
    }

    /// 更新频道的轮询间隔（来自服务器 timeout 字段）
    pub fn update_timeout(&self, channel_id: i64, timeout_secs: u64) {
        let mut polls = self.active_polls.lock();
        if let Some(state) = polls.get_mut(&channel_id) {
            let normalized = self.normalize_timeout(Some(timeout_secs));
            state.timeout_secs = normalized;
            state.last_poll_at = Self::now_ts();
            debug!(
                channel_id,
                timeout_secs = normalized,
                "updated poll timeout"
            );
        } else {
            debug!(
                channel_id,
                timeout_secs, "ignored timeout update for non-active channel"
            );
        }
    }

    /// 当前轮询中的频道数
    pub fn active_count(&self) -> usize {
        self.active_polls.lock().len()
    }
}

#[cfg(test)]
mod tests {
    use super::ChannelPollManager;

    #[test]
    fn start_polling_registers_channel_with_default_timeout() {
        let manager = ChannelPollManager::new(4, 15);
        manager.start_polling(1001, None);

        assert_eq!(manager.active_count(), 1);
        let polls = manager.active_polls.lock();
        let state = polls.get(&1001).expect("channel should exist");
        assert_eq!(state.timeout_secs, 15);
    }

    #[test]
    fn start_polling_updates_existing_channel_timeout() {
        let manager = ChannelPollManager::new(4, 15);
        manager.start_polling(1001, Some(10));
        manager.start_polling(1001, Some(21));

        assert_eq!(manager.active_count(), 1);
        let polls = manager.active_polls.lock();
        let state = polls.get(&1001).expect("channel should exist");
        assert_eq!(state.timeout_secs, 21);
    }

    #[test]
    fn start_polling_respects_max_concurrent_limit() {
        let manager = ChannelPollManager::new(2, 10);
        manager.start_polling(1, Some(5));
        manager.start_polling(2, Some(6));
        manager.start_polling(3, Some(7));

        assert_eq!(manager.active_count(), 2);
        let polls = manager.active_polls.lock();
        assert!(polls.contains_key(&1));
        assert!(polls.contains_key(&2));
        assert!(!polls.contains_key(&3));
    }

    #[test]
    fn update_timeout_only_updates_existing_channel() {
        let manager = ChannelPollManager::new(3, 10);
        manager.start_polling(100, Some(4));
        manager.update_timeout(100, 8);
        manager.update_timeout(999, 20);

        let polls = manager.active_polls.lock();
        assert_eq!(polls.len(), 1);
        assert_eq!(
            polls.get(&100).expect("channel should exist").timeout_secs,
            8
        );
    }

    #[test]
    fn stop_polling_and_stop_all_work() {
        let manager = ChannelPollManager::new(5, 12);
        manager.start_polling(11, None);
        manager.start_polling(22, None);
        manager.start_polling(33, None);
        assert_eq!(manager.active_count(), 3);

        manager.stop_polling(22);
        assert_eq!(manager.active_count(), 2);

        manager.stop_all();
        assert_eq!(manager.active_count(), 0);
    }
}
