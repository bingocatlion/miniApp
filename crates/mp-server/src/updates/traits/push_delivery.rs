//! 推送投递抽象层。
//!
//! 由 messaging 层注入实现，updates 模块通过此 trait 将推送事件
//! 投递到对应用户的 WebSocket 连接。

use crate::updates::types::PushNotification;

/// 推送投递桥接 trait。
///
/// 当事件总线消费者收到 `PushNotification` 事件后，调用此 trait
/// 完成 "最后一公里" 投递。
///
/// # 详细说明
///
/// - 如果 `device_ids` 为空，向该用户所有在线设备广播。
/// - 如果 `device_ids` 非空，仅向指定设备投递。
/// - 用户不在线时返回 `Err`，调用方据此决定是否执行离线推送。
pub trait PushDeliveryBridge: Send + Sync {
    /// 将推送通知投递到目标用户的 WebSocket 连接。
    fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
        let _ = notification;
        Ok(())
    }
}

/// 空实现（不投递推送，用于测试或无 WebSocket 的场景）。
#[derive(Debug, Default)]
pub struct NoopPushDeliveryBridge;

impl PushDeliveryBridge for NoopPushDeliveryBridge {}

pub type SharedPushDeliveryBridge = std::sync::Arc<dyn PushDeliveryBridge>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_bridge_returns_ok() {
        let bridge = NoopPushDeliveryBridge;
        let notification = PushNotification {
            app_id: 1,
            user_id: 42,
            device_ids: vec![],
            push_type: crate::updates::types::PushType::Realtime,
            update_message: None,
            seq: None,
        };
        assert!(bridge.deliver_push(&notification).is_ok());
    }
}
