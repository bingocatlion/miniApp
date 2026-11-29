//! L1 transport msg_id 到 delivery_seq 的共享映射存储。

use crate::updates::types::UpdatesStorageError;

/// L1 transport `msg_id` 映射默认保留时间。
///
/// L1 设备队列本身是短期缓存，映射只需要覆盖 socket 写入到客户端 ACK 的窗口。
pub const DEFAULT_DELIVERY_MSG_ID_TTL_SECONDS: i64 = 300;

/// L1 transport 消息 ID 与投递序号映射。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryMsgIdMapping {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub msg_id: i64,
    pub delivery_seq: i64,
    pub created_at: i64,
    pub expires_at: i64,
}

impl DeliveryMsgIdMapping {
    /// 判断映射在指定 unix 秒时间点是否已过期。
    pub fn is_expired_at(&self, unix_seconds: i64) -> bool {
        self.expires_at <= unix_seconds
    }
}

/// 共享 L1 ACK 映射存储。
///
/// 在线发送节点注册 `msg_id -> delivery_seq`，ACK 接收节点再通过同一个
/// shared backend 查映射并推进 `DevicePushProgress`。实现必须按
/// `app_id/user_id/device_id/msg_id` 单点查询。
pub trait DeliveryMsgIdMapStore: Send + Sync {
    fn put_mapping(&self, mapping: DeliveryMsgIdMapping) -> Result<(), UpdatesStorageError>;

    fn get_mapping(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<Option<DeliveryMsgIdMapping>, UpdatesStorageError>;

    fn delete_mapping(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<(), UpdatesStorageError>;

    /// 删除已过期的 `msg_id -> delivery_seq` 映射，返回删除数量。
    fn delete_expired_mappings(&self, now_unix_seconds: i64) -> Result<u64, UpdatesStorageError>;
}
