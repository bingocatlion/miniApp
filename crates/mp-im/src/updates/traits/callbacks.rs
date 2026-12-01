//! 回调抽象（由 backend 调用方实现）。
//!
//! 这些回调方法由 messaging 层注入，Updates 模块通过它们获取
//! 业务数据（未读数、设备列表、超级群成员等）。

use std::sync::Arc;

/// Updates 调用方回调接口。
pub trait UpdatesCallbackProvider: Send + Sync {
    /// 获取用户未读消息数。
    fn unread_count(&self, _app_id: i64, _user_id: i64) -> i32 {
        0
    }

    /// 获取应用内可接收实时更新的在线设备 ID 列表。
    fn user_device_ids(&self, _app_id: i64, _user_id: i64) -> Vec<i64> {
        Vec::new()
    }

    /// 获取超级群在线成员数量（用于判断走实时推送还是频道轮询）。
    fn get_supergroup_member_count(&self, _app_id: i64, _channel_id: i64) -> i64 {
        0
    }

    /// 获取超级群在线用户 ID 列表（用于 <2000 成员时的实时推送）。
    fn get_supergroup_online_user_ids(&self, _app_id: i64, _channel_id: i64) -> Vec<i64> {
        Vec::new()
    }
}

/// 默认空实现（未注入业务回调时兜底）。
#[derive(Debug, Default)]
pub struct NoopUpdatesCallbackProvider;

impl UpdatesCallbackProvider for NoopUpdatesCallbackProvider {}

pub type SharedUpdatesCallbackProvider = Arc<dyn UpdatesCallbackProvider>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_provider_returns_defaults() {
        let provider = NoopUpdatesCallbackProvider;
        assert_eq!(provider.unread_count(9, 42), 0);
        assert!(provider.user_device_ids(9, 42).is_empty());
        assert_eq!(provider.get_supergroup_member_count(9, 100), 0);
        assert!(provider.get_supergroup_online_user_ids(9, 100).is_empty());
    }
}
