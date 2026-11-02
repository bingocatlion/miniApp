//! Updates 系统配置参数（§6）

use serde::{Deserialize, Serialize};

/// Updates 系统完整配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdatesConfig {
    // ----- 空洞检测 (§2.2.5) -----
    pub gap_wait_timeout_ms: u64,
    pub gap_check_interval_ms: u64,
    pub max_pending_updates: usize,
    pub pending_update_ttl_secs: u64,

    // ----- QTS 确认 (§2.5) -----
    pub qts_confirm_batch_size: usize,
    pub qts_confirm_interval_secs: u64,

    // ----- 频道轮询 (§2.6) -----
    pub channel_poll_max_concurrent: usize,
    pub channel_poll_default_timeout_secs: u64,

    // ----- getDifference (§2.2.6) -----
    pub get_difference_pts_limit_wifi: i32,
    pub get_difference_pts_limit_mobile: i32,
    pub get_channel_difference_limit: i32,
    pub max_difference_recursion: i32,

    // ----- TooLong 重建 (§2.4) -----
    pub too_long_rebuild_dialog_limit: i32,
    pub too_long_rebuild_history_limit: i32,

    // ----- 持久化请求 (§2.8) -----
    pub persistent_request_max_retries: i32,
    pub persistent_request_retry_delays_secs: Vec<u64>,
    pub persistent_request_dependency_timeout_secs: u64,

    // ----- getDifference 网络重试 (§7.1) -----
    pub get_difference_retry_delays_secs: Vec<u64>,

    // ----- RPC 超时检测 (§2.9.3) -----
    pub rpc_timeout_check_interval_ms: u64,

    // ----- 数据库路径 -----
    pub db_path: String,

    // ----- 行为标记 -----
    pub reconnect_get_difference: bool,

    // ----- 账号上下文 -----
    /// 当前登录的协议用户 ID，用于将私聊差量消息归一化到本地对端会话。
    pub current_user_id: Option<i64>,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            gap_wait_timeout_ms: 1500,
            gap_check_interval_ms: 1500,
            max_pending_updates: 1000,
            pending_update_ttl_secs: 60,
            qts_confirm_batch_size: 10,
            qts_confirm_interval_secs: 5,
            channel_poll_max_concurrent: 10,
            channel_poll_default_timeout_secs: 1,
            get_difference_pts_limit_wifi: 5000,
            get_difference_pts_limit_mobile: 1000,
            get_channel_difference_limit: 100,
            max_difference_recursion: 50,
            too_long_rebuild_dialog_limit: 100,
            too_long_rebuild_history_limit: 50,
            persistent_request_max_retries: 3,
            persistent_request_retry_delays_secs: vec![1, 2, 4, 8, 16, 30],
            persistent_request_dependency_timeout_secs: 300,
            get_difference_retry_delays_secs: vec![1, 2, 4, 8, 30],
            rpc_timeout_check_interval_ms: 1000,
            db_path: String::new(),
            reconnect_get_difference: true,
            current_user_id: None,
        }
    }
}
