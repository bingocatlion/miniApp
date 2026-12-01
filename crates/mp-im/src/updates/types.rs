//! Updates 领域核心类型定义。

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use im_protocol::protocol::{uk_update, UkUpdate, UpdatesChannelDifference, UpdatesDifference};
use serde::{Deserialize, Serialize};

/// Protocol counters and server timestamp read from one device's Updates state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStateSnapshot {
    pub pts: i64,
    pub seq: i64,
    pub qts: i64,
    pub date: i64,
}

/// Updates 分区键。
///
/// 支持四种分区类型：
/// - `User`: 用户 PTS 分区 (app_id + user_id)
/// - `Channel`: 频道 PTS 分区 (app_id + channel_id)
/// - `Supergroup`: 超级群 PTS 分区 (app_id + supergroup_id)
/// - `Device`: 设备 seq/QTS 分区 (app_id + user_id + device_id)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UpdatePartitionKey {
    User {
        app_id: i64,
        user_id: i64,
    },
    Channel {
        app_id: i64,
        channel_id: i64,
    },
    Supergroup {
        app_id: i64,
        supergroup_id: i64,
    },
    Device {
        app_id: i64,
        user_id: i64,
        device_id: i64,
    },
}

/// getState 计算上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GetStateContext {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
}

/// getDifference 计算上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DifferenceContext {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub pts: i64,
    pub qts: i64,
    pub date: i32,
}

/// getChannelDifference 计算上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelDifferenceContext {
    pub app_id: i64,
    pub channel_id: i64,
    pub pts: i64,
}

/// getState 计算结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdatesStateResult {
    pub pts: i64,
    pub qts: i64,
    pub seq: i64,
    pub date: i32,
}

/// getDifference 计算结果。
#[derive(Debug, Clone)]
pub enum DifferenceResult {
    Empty(UpdatesDifference),
    Full(UpdatesDifference),
    Slice(UpdatesDifference),
    TooLong(UpdatesDifference),
}

/// getChannelDifference 计算结果。
#[derive(Debug, Clone)]
pub enum ChannelDifferenceResult {
    Empty(UpdatesChannelDifference),
    Full(UpdatesChannelDifference),
    TooLong(UpdatesChannelDifference),
}

/// Result of acknowledging a cumulative L1 delivery sequence for one device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfirmDeliveryResult {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub acked_seq: i64,
    pub last_pushed_seq: i64,
    pub deleted_count: u64,
}

/// 写入 PTS 结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WritePtsResult {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub pts: i64,
    pub seq: i64,
}

/// 写入 QTS 结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteQtsResult {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub qts: i64,
    pub seq: i64,
}

/// 写入频道 PTS 结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteChannelResult {
    pub app_id: i64,
    pub channel_id: i64,
    pub device_id: i64,
    pub pts: i64,
    pub seq: i64,
}

impl UpdatePartitionKey {
    /// 类型标识常量。
    const TYPE_USER: u8 = 1;
    const TYPE_CHANNEL: u8 = 2;
    const TYPE_SUPERGROUP: u8 = 3;
    const TYPE_DEVICE: u8 = 4;

    /// 序列化为紧凑二进制格式。
    ///
    /// 编码格式：
    /// - User: `[1][app_id:8][user_id:8]` = 17 字节
    /// - Channel: `[2][app_id:8][channel_id:8]` = 17 字节
    /// - Supergroup: `[3][app_id:8][supergroup_id:8]` = 17 字节
    /// - Device: `[4][app_id:8][user_id:8][device_id:8]` = 25 字节
    pub fn to_compact_bytes(self) -> Vec<u8> {
        let mut buf = Vec::new();
        match self {
            Self::User { app_id, user_id } => {
                buf.push(Self::TYPE_USER);
                buf.extend_from_slice(&app_id.to_be_bytes());
                buf.extend_from_slice(&user_id.to_be_bytes());
            }
            Self::Channel { app_id, channel_id } => {
                buf.push(Self::TYPE_CHANNEL);
                buf.extend_from_slice(&app_id.to_be_bytes());
                buf.extend_from_slice(&channel_id.to_be_bytes());
            }
            Self::Supergroup {
                app_id,
                supergroup_id,
            } => {
                buf.push(Self::TYPE_SUPERGROUP);
                buf.extend_from_slice(&app_id.to_be_bytes());
                buf.extend_from_slice(&supergroup_id.to_be_bytes());
            }
            Self::Device {
                app_id,
                user_id,
                device_id,
            } => {
                buf.push(Self::TYPE_DEVICE);
                buf.extend_from_slice(&app_id.to_be_bytes());
                buf.extend_from_slice(&user_id.to_be_bytes());
                buf.extend_from_slice(&device_id.to_be_bytes());
            }
        }
        buf
    }

    /// 从紧凑二进制格式反序列化。
    pub fn from_compact_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() {
            return None;
        }
        let type_id = bytes[0];
        match type_id {
            Self::TYPE_USER => {
                if bytes.len() < 17 {
                    return None;
                }
                let app_id = i64::from_be_bytes(bytes[1..9].try_into().ok()?);
                let user_id = i64::from_be_bytes(bytes[9..17].try_into().ok()?);
                Some(Self::User { app_id, user_id })
            }
            Self::TYPE_CHANNEL => {
                if bytes.len() < 17 {
                    return None;
                }
                let app_id = i64::from_be_bytes(bytes[1..9].try_into().ok()?);
                let channel_id = i64::from_be_bytes(bytes[9..17].try_into().ok()?);
                Some(Self::Channel { app_id, channel_id })
            }
            Self::TYPE_SUPERGROUP => {
                if bytes.len() < 17 {
                    return None;
                }
                let app_id = i64::from_be_bytes(bytes[1..9].try_into().ok()?);
                let supergroup_id = i64::from_be_bytes(bytes[9..17].try_into().ok()?);
                Some(Self::Supergroup {
                    app_id,
                    supergroup_id,
                })
            }
            Self::TYPE_DEVICE => {
                if bytes.len() < 25 {
                    return None;
                }
                let app_id = i64::from_be_bytes(bytes[1..9].try_into().ok()?);
                let user_id = i64::from_be_bytes(bytes[9..17].try_into().ok()?);
                let device_id = i64::from_be_bytes(bytes[17..25].try_into().ok()?);
                Some(Self::Device {
                    app_id,
                    user_id,
                    device_id,
                })
            }
            _ => None,
        }
    }

    /// 将分区键编码为 base64url 字符串，供数据库主键 / KV / MQ 分区使用。
    pub fn to_db_key(self) -> String {
        URL_SAFE_NO_PAD.encode(self.to_compact_bytes())
    }

    /// 从 base64url 字符串解析分区键。
    pub fn from_db_key(raw: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD.decode(raw).ok()?;
        Self::from_compact_bytes(&bytes)
    }

    /// 根据分片数计算分片 id。
    pub fn shard_id(self, total_shards: usize) -> usize {
        if total_shards == 0 {
            return 0;
        }
        let hash = match self {
            Self::User { app_id, user_id } => app_id.wrapping_mul(31).wrapping_add(user_id),
            Self::Channel { app_id, channel_id } => {
                app_id.wrapping_mul(31).wrapping_add(channel_id)
            }
            Self::Supergroup {
                app_id,
                supergroup_id,
            } => app_id.wrapping_mul(31).wrapping_add(supergroup_id),
            Self::Device {
                app_id,
                user_id,
                device_id,
            } => app_id
                .wrapping_mul(31)
                .wrapping_add(user_id)
                .wrapping_mul(31)
                .wrapping_add(device_id),
        };
        (hash.unsigned_abs() as usize) % total_shards
    }

    /// 提取 app_id（所有变体都包含 app_id）。
    pub fn app_id(self) -> i64 {
        match self {
            Self::User { app_id, .. }
            | Self::Channel { app_id, .. }
            | Self::Supergroup { app_id, .. }
            | Self::Device { app_id, .. } => app_id,
        }
    }
}

/// Updates 存储消息模型。
#[derive(Debug, Clone)]
pub struct UpdateMessage {
    pub app_id: i64,
    pub channel_id: Option<i64>,
    pub user_id: i64,
    pub device_id: i64,
    pub pts: i64,
    pub qts: i64,
    /// 迁移期兼容字段：旧代码仍读取 `seq`。
    ///
    /// 新逻辑必须优先使用 `account_seq` 或 `delivery_seq` 区分协议容器序号与 L1 投递序号。
    pub seq: i64,
    /// 本条更新推进的 PTS 步长。普通单条更新默认为 1，不推进 PTS 的层级为 0。
    pub pts_count: i32,
    /// 本条更新推进的 QTS 步长。普通单条更新默认为 1，不推进 QTS 的层级为 0。
    pub qts_count: i32,
    /// L1 设备级定向投递目标设备。非 L1 或广播更新为 `None`。
    pub target_device_id: Option<i64>,
    /// 协议 `updates` / `updatesCombined` 容器使用的账户级 seq。
    pub account_seq: Option<i64>,
    /// L1 `SeqQueueStore(Device)` 使用的内部投递 seq。
    pub delivery_seq: Option<i64>,
    /// 异步事件幂等 ID。相同 `event_id` 的写入事件只能被消费一次。
    pub event_id: Option<String>,
    pub update: UkUpdate,
}

impl UpdateMessage {
    /// Labels state delivery without logging the entity's serialized user data.
    pub fn kind_for_delivery_log(&self) -> String {
        match self.update.kind.as_ref() {
            Some(uk_update::Kind::UpdateState(_)) => "UpdateState".into(),
            Some(kind) => format!("{kind:?}"),
            None => "None".into(),
        }
    }

    /// 补齐迁移期扩展字段的默认值。
    ///
    /// 旧持久化后端和测试辅助在尚未落库 `pts_count/qts_count/account_seq/delivery_seq`
    /// 前使用该构造函数，避免把同一个 `seq` 继续隐式解释成两类序号。
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn with_legacy_defaults(
        app_id: i64,
        channel_id: Option<i64>,
        user_id: i64,
        device_id: i64,
        pts: i64,
        qts: i64,
        seq: i64,
        update: UkUpdate,
    ) -> Self {
        Self {
            app_id,
            channel_id,
            user_id,
            device_id,
            pts,
            qts,
            seq,
            pts_count: if pts > 0 { 1 } else { 0 },
            qts_count: if qts > 0 { 1 } else { 0 },
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
            event_id: None,
            update,
        }
    }
}

/// 写入侧事件。
#[derive(Debug, Clone)]
pub enum UpdatesEvent {
    WritePts(UpdateMessage),
    WriteQts(UpdateMessage),
    WriteChannel(UpdateMessage),
    WriteDeviceSeqUpdate {
        app_id: i64,
        user_id: i64,
        device_id: i64,
        date: i64,
        event_id: Option<String>,
        updates: Vec<UkUpdate>,
    },
    PushNotification(PushNotification),
    TracedPushNotification {
        notification: PushNotification,
        traceparent: String,
    },
    DeviceOnline {
        app_id: i64,
        user_id: i64,
        device_id: i64,
    },
    DeviceOffline {
        app_id: i64,
        user_id: i64,
        device_id: i64,
    },
    DeviceLogout {
        app_id: i64,
        user_id: i64,
        device_id: i64,
    },
    AdminDisconnectUserConnections {
        app_id: i64,
        user_id: i64,
        request_id: String,
        origin_node_id: Option<String>,
    },
    /// Cluster fan-out for one server-issued authorization session. This must
    /// never be widened to a user- or device-wide disconnect.
    AuthorizationSessionRevoked {
        app_id: i64,
        user_id: i64,
        auth_session_id: String,
        request_id: String,
        origin_node_id: Option<String>,
    },
    /// Cluster fan-out for a durable authorization policy version.
    /// Consumers must apply only strictly newer versions for the same scope.
    AuthorizationPolicyChanged {
        tenant_id: String,
        app_id: i64,
        user_id: i64,
        policy_version: i64,
        request_id: String,
        origin_node_id: Option<String>,
    },
    /// A durable, admin-observability notification for a newly created report.
    /// It deliberately excludes report evidence and client delivery state.
    ModerationReportCreated {
        tenant_id: String,
        app_id: i64,
        report_id: i64,
        target_type: String,
        target_id: Option<String>,
        report_status: String,
        event_id: String,
    },
    QtsConfirmed {
        app_id: i64,
        user_id: i64,
        device_id: i64,
        confirmed_qts: i64,
    },
}

impl UpdatesEvent {
    /// Protocol app the event belongs to; it carries the tenant binding of persisted copies such as dead
    /// letters (ab_im.updates_dead_letters.app_id, S4-C12).
    pub fn app_id(&self) -> i64 {
        match self {
            UpdatesEvent::WritePts(message)
            | UpdatesEvent::WriteQts(message)
            | UpdatesEvent::WriteChannel(message) => message.app_id,
            UpdatesEvent::PushNotification(notification)
            | UpdatesEvent::TracedPushNotification { notification, .. } => notification.app_id,
            UpdatesEvent::WriteDeviceSeqUpdate { app_id, .. }
            | UpdatesEvent::DeviceOnline { app_id, .. }
            | UpdatesEvent::DeviceOffline { app_id, .. }
            | UpdatesEvent::DeviceLogout { app_id, .. }
            | UpdatesEvent::AdminDisconnectUserConnections { app_id, .. }
            | UpdatesEvent::AuthorizationSessionRevoked { app_id, .. }
            | UpdatesEvent::AuthorizationPolicyChanged { app_id, .. }
            | UpdatesEvent::ModerationReportCreated { app_id, .. }
            | UpdatesEvent::QtsConfirmed { app_id, .. } => *app_id,
        }
    }
}

/// 推送类型（五种推送通道）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushType {
    /// PTS 更新 — 需写入用户 seq 队列，持久化。
    PtsUpdate,
    /// QTS 更新 — 直推指定设备，短期存储。
    QtsUpdate,
    /// 频道更新 — 通知频道订阅者。
    ChannelUpdate,
    /// 超级群更新 — <2000 实时推，≥2000 频道轮询。
    SupergroupUpdate,
    /// 实时临时状态 — 允许丢失，不存储。
    Realtime,
    /// Resolves live account devices on each delivery node and omits the source device.
    RealtimeAccount { exclude_device_id: Option<i64> },
    /// L1 设备定向投递 — 已写入目标设备队列，等待 ACK/补投。
    DeviceSeqUpdate,
}

/// 推送事件。
#[derive(Debug, Clone)]
pub struct PushNotification {
    pub app_id: i64,
    pub user_id: i64,
    /// 目标设备 ID 列表（空列表 = 所有设备）。
    pub device_ids: Vec<i64>,
    pub push_type: PushType,
    /// Single update, or the first queued row of an L1 device batch.
    pub update_message: Option<UpdateMessage>,
    /// For an L1 device batch, the inclusive end of the queued delivery range.
    pub seq: Option<i64>,
}

/// 清理任务类型（10 种）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupTaskType {
    /// PTS 按时间清理（超过 retention_days）。
    PtsTimeCleanup,
    /// PTS 按数量清理（超过 max_messages）。
    PtsCountCleanup,
    /// QTS 已确认清理（客户端 receivedQueue 确认后）。
    QtsConfirmedCleanup,
    /// QTS 设备登出清理。
    QtsDeviceLogout,
    /// 活跃频道清理（按时间 + 数量）。
    ChannelActiveCleanup,
    /// 不活跃频道清理（更宽松阈值）。
    ChannelInactiveCleanup,
    /// Seq 溢出清理（超过 max_seq_messages 滚动删除）。
    SeqOverflowCleanup,
    /// 用户注销清理（删除所有 PTS/QTS/seq 数据）。
    UserDeletedCleanup,
    /// 频道/超级群删除清理（删除所有频道消息 + 计数器）。
    ChannelDeletedCleanup,
    /// 事件幂等记录过期清理。
    EventDedupExpiredCleanup,
}

/// 清理任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Pending,
    Running,
    Completed,
    Failed,
}

/// 清理任务模型。
#[derive(Debug, Clone)]
pub struct CleanupTask {
    pub id: String,
    pub partition: UpdatePartitionKey,
    pub task_type: CleanupTaskType,
    pub status: TaskStatus,
    /// 分片 ID（用于分布式清理执行器归属判定）。
    pub shard_id: i32,
    /// 任务参数（JSON 序列化，如 max_qts / retention_days 等）。
    pub parameters: String,
    /// 重试次数。
    pub retry_count: i32,
    /// 创建时间（Unix 时间戳秒）。
    pub created_at: i64,
    /// 调度执行时间。
    pub scheduled_at: i64,
    /// 实际开始时间。
    pub started_at: Option<i64>,
    /// 完成时间。
    pub completed_at: Option<i64>,
    /// 错误信息（失败时填写）。
    pub error_message: Option<String>,
}

impl CleanupTask {
    /// Compares the persisted identity and state that authorize a transition.
    pub(crate) fn matches_attempt(&self, snapshot: &Self, status: TaskStatus) -> bool {
        self.id == snapshot.id
            && self.created_at == snapshot.created_at
            && self.shard_id == snapshot.shard_id
            && self.retry_count == snapshot.retry_count
            && self.status == status
    }

    /// Prepares the next attempt after matching the persisted failed state.
    pub(crate) fn prepare_retry(&mut self, max_retries: i32) -> bool {
        if self.retry_count >= max_retries {
            return false;
        }
        self.status = TaskStatus::Pending;
        self.retry_count += 1;
        self.started_at = None;
        self.completed_at = None;
        self.error_message = None;
        true
    }
}

/// Updates 存储层统一错误类型。
#[derive(Debug, Clone)]
pub enum UpdatesStorageError {
    /// 数据库连接获取失败。
    ConnectionPool(String),
    /// SQL / 查询执行失败。
    QueryFailed(String),
    /// 数据编解码失败。
    Codec(String),
    /// 存储后端不可用。
    Unavailable(String),
}

impl std::fmt::Display for UpdatesStorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ConnectionPool(msg) => write!(f, "pool error: {}", msg),
            Self::QueryFailed(msg) => write!(f, "query error: {}", msg),
            Self::Codec(msg) => write!(f, "codec error: {}", msg),
            Self::Unavailable(msg) => write!(f, "unavailable: {}", msg),
        }
    }
}

impl std::error::Error for UpdatesStorageError {}

impl From<String> for UpdatesStorageError {
    fn from(s: String) -> Self {
        Self::QueryFailed(s)
    }
}

// ── MQ 传输用 Wire Format ──────────────────────────────────────────────

/// MQ 消息的 wire 格式（serde 兼容）。
///
/// `UkUpdate` 是 prost 类型不支持 serde，因此将其编码为 protobuf bytes
/// 后放入 `WireUpdateMessage.update_bytes` 字段。
/// 整体使用 `rmp-serde` (MessagePack) 高效序列化。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WireUpdateMessage {
    pub app_id: i64,
    pub channel_id: Option<i64>,
    pub user_id: i64,
    pub device_id: i64,
    pub pts: i64,
    pub qts: i64,
    pub seq: i64,
    pub pts_count: i32,
    pub qts_count: i32,
    pub target_device_id: Option<i64>,
    pub account_seq: Option<i64>,
    pub delivery_seq: Option<i64>,
    pub event_id: Option<String>,
    /// UkUpdate 的 protobuf 编码字节。
    pub update_bytes: Vec<u8>,
}

/// MQ 传输用推送事件 wire 格式。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WirePushNotification {
    pub app_id: i64,
    pub user_id: i64,
    pub device_ids: Vec<i64>,
    pub push_type: u8,
    pub update_message: Option<WireUpdateMessage>,
    pub seq: Option<i64>,
}

/// MQ 传输用 L1 设备定向写入事件 wire 格式。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WireDeviceSeqUpdate {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub date: i64,
    pub event_id: Option<String>,
    /// 每个 UkUpdate 的 protobuf 编码字节。
    pub updates_bytes: Vec<Vec<u8>>,
}

/// MQ 传输用事件 wire 格式。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum WireEvent {
    WritePts(WireUpdateMessage),
    WriteQts(WireUpdateMessage),
    WriteChannel(WireUpdateMessage),
    WriteDeviceSeqUpdate(WireDeviceSeqUpdate),
    PushNotification(WirePushNotification),
    TracedPushNotification {
        notification: WirePushNotification,
        traceparent: String,
    },
    DeviceOnline {
        app_id: i64,
        user_id: i64,
        device_id: i64,
    },
    DeviceOffline {
        app_id: i64,
        user_id: i64,
        device_id: i64,
    },
    DeviceLogout {
        app_id: i64,
        user_id: i64,
        device_id: i64,
    },
    AdminDisconnectUserConnections {
        app_id: i64,
        user_id: i64,
        request_id: String,
        origin_node_id: Option<String>,
    },
    AuthorizationSessionRevoked {
        app_id: i64,
        user_id: i64,
        auth_session_id: String,
        request_id: String,
        origin_node_id: Option<String>,
    },
    AuthorizationPolicyChanged {
        tenant_id: String,
        app_id: i64,
        user_id: i64,
        policy_version: i64,
        request_id: String,
        origin_node_id: Option<String>,
    },
    ModerationReportCreated {
        tenant_id: String,
        app_id: i64,
        report_id: i64,
        target_type: String,
        target_id: Option<String>,
        report_status: String,
        event_id: String,
    },
    QtsConfirmed {
        app_id: i64,
        user_id: i64,
        device_id: i64,
        confirmed_qts: i64,
    },
}

impl WireUpdateMessage {
    /// 从 `UpdateMessage` 编码（UkUpdate → protobuf bytes）。
    pub fn from_domain(msg: &UpdateMessage) -> Self {
        use prost::Message;
        Self {
            app_id: msg.app_id,
            channel_id: msg.channel_id,
            user_id: msg.user_id,
            device_id: msg.device_id,
            pts: msg.pts,
            qts: msg.qts,
            seq: msg.seq,
            pts_count: msg.pts_count,
            qts_count: msg.qts_count,
            target_device_id: msg.target_device_id,
            account_seq: msg.account_seq,
            delivery_seq: msg.delivery_seq,
            event_id: msg.event_id.clone(),
            update_bytes: msg.update.encode_to_vec(),
        }
    }

    /// 解码为 `UpdateMessage`（protobuf bytes → UkUpdate）。
    // Public library API consumes the wire struct; renaming to into_* would break callers (bin-only lint).
    #[allow(clippy::wrong_self_convention)]
    pub fn to_domain(self) -> Result<UpdateMessage, UpdatesStorageError> {
        use prost::Message;
        let update = im_protocol::protocol::UkUpdate::decode(self.update_bytes.as_slice())
            .map_err(|e| UpdatesStorageError::Codec(format!("decode UkUpdate: {e}")))?;
        Ok(UpdateMessage {
            app_id: self.app_id,
            channel_id: self.channel_id,
            user_id: self.user_id,
            device_id: self.device_id,
            pts: self.pts,
            qts: self.qts,
            seq: self.seq,
            pts_count: self.pts_count,
            qts_count: self.qts_count,
            target_device_id: self.target_device_id,
            account_seq: self.account_seq,
            delivery_seq: self.delivery_seq,
            event_id: self.event_id,
            update,
        })
    }
}

impl PushType {
    /// Reports whether the notification is online-only and may be dropped.
    pub fn is_realtime(self) -> bool {
        matches!(self, Self::Realtime | Self::RealtimeAccount { .. })
    }

    /// Returns the device omitted by a live account broadcast.
    pub fn realtime_excluded_device(self) -> Option<i64> {
        match self {
            Self::RealtimeAccount { exclude_device_id } => exclude_device_id,
            _ => None,
        }
    }

    fn to_wire(self) -> u8 {
        match self {
            Self::PtsUpdate => 0,
            Self::QtsUpdate => 1,
            Self::ChannelUpdate => 2,
            Self::SupergroupUpdate => 3,
            Self::Realtime => 4,
            Self::DeviceSeqUpdate => 5,
            Self::RealtimeAccount { .. } => 6,
        }
    }

    fn from_wire(v: u8, device_ids: &mut Vec<i64>) -> Result<Self, UpdatesStorageError> {
        match v {
            0 => Ok(Self::PtsUpdate),
            1 => Ok(Self::QtsUpdate),
            2 => Ok(Self::ChannelUpdate),
            3 => Ok(Self::SupergroupUpdate),
            4 => Ok(Self::Realtime),
            5 => Ok(Self::DeviceSeqUpdate),
            6 => {
                let exclude_device_id = match device_ids.as_slice() {
                    [] => None,
                    [device_id] if *device_id > 0 => Some(*device_id),
                    _ => {
                        return Err(UpdatesStorageError::Codec(
                            "invalid realtime exclusion".into(),
                        ))
                    }
                };
                device_ids.clear();
                Ok(Self::RealtimeAccount { exclude_device_id })
            }
            _ => Err(UpdatesStorageError::Codec(format!("unknown PushType: {v}"))),
        }
    }
}

impl WirePushNotification {
    pub fn from_domain(n: &PushNotification) -> Self {
        Self {
            app_id: n.app_id,
            user_id: n.user_id,
            device_ids: match n.push_type {
                PushType::RealtimeAccount { exclude_device_id } => {
                    exclude_device_id.into_iter().collect()
                }
                _ => n.device_ids.clone(),
            },
            push_type: n.push_type.to_wire(),
            update_message: n
                .update_message
                .as_ref()
                .map(WireUpdateMessage::from_domain),
            seq: n.seq,
        }
    }

    // Public library API consumes the wire struct; renaming to into_* would break callers (bin-only lint).
    #[allow(clippy::wrong_self_convention)]
    pub fn to_domain(mut self) -> Result<PushNotification, UpdatesStorageError> {
        let push_type = PushType::from_wire(self.push_type, &mut self.device_ids)?;
        Ok(PushNotification {
            app_id: self.app_id,
            user_id: self.user_id,
            device_ids: self.device_ids,
            push_type,
            update_message: self.update_message.map(|m| m.to_domain()).transpose()?,
            seq: self.seq,
        })
    }
}

impl WireDeviceSeqUpdate {
    pub fn from_domain(
        app_id: i64,
        user_id: i64,
        device_id: i64,
        date: i64,
        event_id: &Option<String>,
        updates: &[UkUpdate],
    ) -> Self {
        use prost::Message;
        Self {
            app_id,
            user_id,
            device_id,
            date,
            event_id: event_id.clone(),
            updates_bytes: updates.iter().map(UkUpdate::encode_to_vec).collect(),
        }
    }

    // Public library API consumes the wire struct; renaming to into_* would break callers (bin-only lint).
    #[allow(clippy::wrong_self_convention)]
    pub fn to_domain(self) -> Result<UpdatesEvent, UpdatesStorageError> {
        use prost::Message;
        let updates = self
            .updates_bytes
            .into_iter()
            .map(|bytes| {
                UkUpdate::decode(bytes.as_slice())
                    .map_err(|e| UpdatesStorageError::Codec(format!("decode UkUpdate: {e}")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: self.app_id,
            user_id: self.user_id,
            device_id: self.device_id,
            date: self.date,
            event_id: self.event_id,
            updates,
        })
    }
}

impl WireEvent {
    /// 将领域事件编码为 wire 格式。
    pub fn from_domain(event: &UpdatesEvent) -> Self {
        match event {
            UpdatesEvent::WritePts(m) => Self::WritePts(WireUpdateMessage::from_domain(m)),
            UpdatesEvent::WriteQts(m) => Self::WriteQts(WireUpdateMessage::from_domain(m)),
            UpdatesEvent::WriteChannel(m) => Self::WriteChannel(WireUpdateMessage::from_domain(m)),
            UpdatesEvent::WriteDeviceSeqUpdate {
                app_id,
                user_id,
                device_id,
                date,
                event_id,
                updates,
            } => Self::WriteDeviceSeqUpdate(WireDeviceSeqUpdate::from_domain(
                *app_id, *user_id, *device_id, *date, event_id, updates,
            )),
            UpdatesEvent::PushNotification(n) => {
                Self::PushNotification(WirePushNotification::from_domain(n))
            }
            UpdatesEvent::TracedPushNotification {
                notification,
                traceparent,
            } => Self::TracedPushNotification {
                notification: WirePushNotification::from_domain(notification),
                traceparent: traceparent.clone(),
            },
            UpdatesEvent::DeviceOnline {
                app_id,
                user_id,
                device_id,
            } => Self::DeviceOnline {
                app_id: *app_id,
                user_id: *user_id,
                device_id: *device_id,
            },
            UpdatesEvent::DeviceOffline {
                app_id,
                user_id,
                device_id,
            } => Self::DeviceOffline {
                app_id: *app_id,
                user_id: *user_id,
                device_id: *device_id,
            },
            UpdatesEvent::DeviceLogout {
                app_id,
                user_id,
                device_id,
            } => Self::DeviceLogout {
                app_id: *app_id,
                user_id: *user_id,
                device_id: *device_id,
            },
            UpdatesEvent::AdminDisconnectUserConnections {
                app_id,
                user_id,
                request_id,
                origin_node_id,
            } => Self::AdminDisconnectUserConnections {
                app_id: *app_id,
                user_id: *user_id,
                request_id: request_id.clone(),
                origin_node_id: origin_node_id.clone(),
            },
            UpdatesEvent::AuthorizationSessionRevoked {
                app_id,
                user_id,
                auth_session_id,
                request_id,
                origin_node_id,
            } => Self::AuthorizationSessionRevoked {
                app_id: *app_id,
                user_id: *user_id,
                auth_session_id: auth_session_id.clone(),
                request_id: request_id.clone(),
                origin_node_id: origin_node_id.clone(),
            },
            UpdatesEvent::AuthorizationPolicyChanged {
                tenant_id,
                app_id,
                user_id,
                policy_version,
                request_id,
                origin_node_id,
            } => Self::AuthorizationPolicyChanged {
                tenant_id: tenant_id.clone(),
                app_id: *app_id,
                user_id: *user_id,
                policy_version: *policy_version,
                request_id: request_id.clone(),
                origin_node_id: origin_node_id.clone(),
            },
            UpdatesEvent::ModerationReportCreated {
                tenant_id,
                app_id,
                report_id,
                target_type,
                target_id,
                report_status,
                event_id,
            } => Self::ModerationReportCreated {
                tenant_id: tenant_id.clone(),
                app_id: *app_id,
                report_id: *report_id,
                target_type: target_type.clone(),
                target_id: target_id.clone(),
                report_status: report_status.clone(),
                event_id: event_id.clone(),
            },
            UpdatesEvent::QtsConfirmed {
                app_id,
                user_id,
                device_id,
                confirmed_qts,
            } => Self::QtsConfirmed {
                app_id: *app_id,
                user_id: *user_id,
                device_id: *device_id,
                confirmed_qts: *confirmed_qts,
            },
        }
    }

    /// 将 wire 格式解码为领域事件。
    // Public library API consumes the wire struct; renaming to into_* would break callers (bin-only lint).
    #[allow(clippy::wrong_self_convention)]
    pub fn to_domain(self) -> Result<UpdatesEvent, UpdatesStorageError> {
        match self {
            Self::WritePts(m) => Ok(UpdatesEvent::WritePts(m.to_domain()?)),
            Self::WriteQts(m) => Ok(UpdatesEvent::WriteQts(m.to_domain()?)),
            Self::WriteChannel(m) => Ok(UpdatesEvent::WriteChannel(m.to_domain()?)),
            Self::WriteDeviceSeqUpdate(m) => m.to_domain(),
            Self::PushNotification(n) => Ok(UpdatesEvent::PushNotification(n.to_domain()?)),
            Self::TracedPushNotification {
                notification,
                traceparent,
            } => Ok(UpdatesEvent::TracedPushNotification {
                notification: notification.to_domain()?,
                traceparent,
            }),
            Self::DeviceOnline {
                app_id,
                user_id,
                device_id,
            } => Ok(UpdatesEvent::DeviceOnline {
                app_id,
                user_id,
                device_id,
            }),
            Self::DeviceOffline {
                app_id,
                user_id,
                device_id,
            } => Ok(UpdatesEvent::DeviceOffline {
                app_id,
                user_id,
                device_id,
            }),
            Self::DeviceLogout {
                app_id,
                user_id,
                device_id,
            } => Ok(UpdatesEvent::DeviceLogout {
                app_id,
                user_id,
                device_id,
            }),
            Self::AdminDisconnectUserConnections {
                app_id,
                user_id,
                request_id,
                origin_node_id,
            } => Ok(UpdatesEvent::AdminDisconnectUserConnections {
                app_id,
                user_id,
                request_id,
                origin_node_id,
            }),
            Self::AuthorizationSessionRevoked {
                app_id,
                user_id,
                auth_session_id,
                request_id,
                origin_node_id,
            } => Ok(UpdatesEvent::AuthorizationSessionRevoked {
                app_id,
                user_id,
                auth_session_id,
                request_id,
                origin_node_id,
            }),
            Self::AuthorizationPolicyChanged {
                tenant_id,
                app_id,
                user_id,
                policy_version,
                request_id,
                origin_node_id,
            } => Ok(UpdatesEvent::AuthorizationPolicyChanged {
                tenant_id,
                app_id,
                user_id,
                policy_version,
                request_id,
                origin_node_id,
            }),
            Self::ModerationReportCreated {
                tenant_id,
                app_id,
                report_id,
                target_type,
                target_id,
                report_status,
                event_id,
            } => Ok(UpdatesEvent::ModerationReportCreated {
                tenant_id,
                app_id,
                report_id,
                target_type,
                target_id,
                report_status,
                event_id,
            }),
            Self::QtsConfirmed {
                app_id,
                user_id,
                device_id,
                confirmed_qts,
            } => Ok(UpdatesEvent::QtsConfirmed {
                app_id,
                user_id,
                device_id,
                confirmed_qts,
            }),
        }
    }
}

/// 将 `UpdatesEvent` 编码为 MessagePack 字节（MQ 传输用）。
pub fn encode_event_msgpack(event: &UpdatesEvent) -> Result<Vec<u8>, UpdatesStorageError> {
    let wire = WireEvent::from_domain(event);
    rmp_serde::to_vec(&wire).map_err(|e| UpdatesStorageError::Codec(format!("msgpack encode: {e}")))
}

/// 从 MessagePack 字节解码 `UpdatesEvent`（MQ 消费用）。
pub fn decode_event_msgpack(bytes: &[u8]) -> Result<UpdatesEvent, UpdatesStorageError> {
    let wire: WireEvent = rmp_serde::from_slice(bytes)
        .map_err(|e| UpdatesStorageError::Codec(format!("msgpack decode: {e}")))?;
    wire.to_domain()
}

/// Validate a policy-version fan-out event before it reaches a node-local cache.
pub fn validate_policy_changed_event(event: &UpdatesEvent) -> Result<(), String> {
    validated_policy_change(event).map(|_| ())
}

/// A policy-version event whose tenant UUID and scope have been validated.
pub(crate) struct ValidatedPolicyChange<'a> {
    pub(crate) tenant_id: uuid::Uuid,
    pub(crate) app_id: i64,
    pub(crate) user_id: i64,
    pub(crate) policy_version: i64,
    pub(crate) request_id: &'a str,
    pub(crate) origin_node_id: Option<&'a str>,
}

/// Validates and parses the scope for consumers without changing the wire event.
pub(crate) fn validated_policy_change(
    event: &UpdatesEvent,
) -> Result<ValidatedPolicyChange<'_>, String> {
    let UpdatesEvent::AuthorizationPolicyChanged {
        tenant_id,
        app_id,
        user_id,
        policy_version,
        request_id,
        origin_node_id,
    } = event
    else {
        return Err("unexpected_updates_event_kind".to_string());
    };
    let tenant_id = uuid::Uuid::parse_str(tenant_id)
        .map_err(|_| "AUTHORIZATION_POLICY_TENANT_INVALID".to_string())?;
    if *app_id <= 0 || *user_id <= 0 {
        return Err("AUTHORIZATION_POLICY_SCOPE_INVALID".to_string());
    }
    if *policy_version <= 0 {
        return Err("AUTHORIZATION_POLICY_VERSION_INVALID".to_string());
    }
    if request_id.trim().is_empty() {
        return Err("AUTHORIZATION_POLICY_REQUEST_ID_REQUIRED".to_string());
    }
    Ok(ValidatedPolicyChange {
        tenant_id,
        app_id: *app_id,
        user_id: *user_id,
        policy_version: *policy_version,
        request_id,
        origin_node_id: origin_node_id.as_deref(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_key_user_compact_bytes_round_trip() {
        let key = UpdatePartitionKey::User {
            app_id: 100,
            user_id: 42,
        };
        let bytes = key.to_compact_bytes();
        assert_eq!(bytes[0], 1);
        assert_eq!(bytes.len(), 17);
        let restored = UpdatePartitionKey::from_compact_bytes(&bytes).unwrap();
        assert_eq!(key, restored);
    }

    #[test]
    fn partition_key_channel_compact_bytes_round_trip() {
        let key = UpdatePartitionKey::Channel {
            app_id: 200,
            channel_id: 777,
        };
        let bytes = key.to_compact_bytes();
        assert_eq!(bytes[0], 2);
        assert_eq!(bytes.len(), 17);
        let restored = UpdatePartitionKey::from_compact_bytes(&bytes).unwrap();
        assert_eq!(key, restored);
    }

    #[test]
    fn partition_key_supergroup_compact_bytes_round_trip() {
        let key = UpdatePartitionKey::Supergroup {
            app_id: 300,
            supergroup_id: 999,
        };
        let bytes = key.to_compact_bytes();
        assert_eq!(bytes[0], 3);
        assert_eq!(bytes.len(), 17);
        let restored = UpdatePartitionKey::from_compact_bytes(&bytes).unwrap();
        assert_eq!(key, restored);
    }

    #[test]
    fn partition_key_device_compact_bytes_round_trip() {
        let key = UpdatePartitionKey::Device {
            app_id: 400,
            user_id: 42,
            device_id: 12345,
        };
        let bytes = key.to_compact_bytes();
        assert_eq!(bytes[0], 4);
        assert_eq!(bytes.len(), 25);
        let restored = UpdatePartitionKey::from_compact_bytes(&bytes).unwrap();
        assert_eq!(key, restored);
    }

    #[test]
    fn partition_key_db_key_round_trip_all_variants() {
        let keys = vec![
            UpdatePartitionKey::User {
                app_id: 1,
                user_id: 2,
            },
            UpdatePartitionKey::Channel {
                app_id: 3,
                channel_id: 4,
            },
            UpdatePartitionKey::Supergroup {
                app_id: 5,
                supergroup_id: 6,
            },
            UpdatePartitionKey::Device {
                app_id: 7,
                user_id: 8,
                device_id: 9,
            },
        ];
        for key in keys {
            let db_key = key.to_db_key();
            let restored = UpdatePartitionKey::from_db_key(&db_key).unwrap();
            assert_eq!(
                key, restored,
                "round-trip failed for {key:?}, db_key={db_key}"
            );
        }
    }

    #[test]
    fn partition_key_from_compact_bytes_rejects_invalid() {
        assert!(UpdatePartitionKey::from_compact_bytes(&[]).is_none());
        assert!(UpdatePartitionKey::from_compact_bytes(&[1]).is_none()); // too short for User
        assert!(UpdatePartitionKey::from_compact_bytes(&[255, 0, 0]).is_none());
        // unknown type
    }

    #[test]
    fn partition_key_from_db_key_rejects_invalid() {
        assert!(UpdatePartitionKey::from_db_key("").is_none());
        assert!(UpdatePartitionKey::from_db_key("not-base64!!!").is_none());
    }

    #[test]
    fn partition_key_shard_id_handles_all_variants() {
        let user = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let channel = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 42,
        };
        let supergroup = UpdatePartitionKey::Supergroup {
            app_id: 9,
            supergroup_id: 42,
        };
        let device = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };

        // shard_id should not panic for any variant
        let _ = user.shard_id(4);
        let _ = channel.shard_id(4);
        let _ = supergroup.shard_id(4);
        let _ = device.shard_id(4);

        // shard_id(0) returns 0
        assert_eq!(user.shard_id(0), 0);
        assert_eq!(device.shard_id(0), 0);
    }

    #[test]
    fn partition_key_app_id_extracts_correctly() {
        assert_eq!(
            UpdatePartitionKey::User {
                app_id: 10,
                user_id: 1
            }
            .app_id(),
            10
        );
        assert_eq!(
            UpdatePartitionKey::Channel {
                app_id: 20,
                channel_id: 1
            }
            .app_id(),
            20
        );
        assert_eq!(
            UpdatePartitionKey::Supergroup {
                app_id: 30,
                supergroup_id: 1
            }
            .app_id(),
            30
        );
        assert_eq!(
            UpdatePartitionKey::Device {
                app_id: 40,
                user_id: 1,
                device_id: 2
            }
            .app_id(),
            40
        );
    }

    // ── Wire Format round-trip tests ─────────────────────────────────

    fn make_test_update_message() -> UpdateMessage {
        UpdateMessage {
            app_id: 9,
            channel_id: None,
            user_id: 42,
            device_id: 3,
            pts: 100,
            qts: 50,
            seq: 7,
            pts_count: 2,
            qts_count: 3,
            target_device_id: Some(3),
            account_seq: Some(7),
            delivery_seq: Some(11),
            event_id: Some("event-wire-1".to_string()),
            update: im_protocol::protocol::UkUpdate { kind: None },
        }
    }

    #[test]
    fn wire_event_round_trip_write_pts() {
        let event = UpdatesEvent::WritePts(make_test_update_message());
        let bytes = encode_event_msgpack(&event).unwrap();
        let decoded = decode_event_msgpack(&bytes).unwrap();
        match decoded {
            UpdatesEvent::WritePts(m) => {
                assert_eq!(m.app_id, 9);
                assert_eq!(m.user_id, 42);
                assert_eq!(m.pts, 100);
                assert_eq!(m.pts_count, 2);
                assert_eq!(m.qts_count, 3);
                assert_eq!(m.target_device_id, Some(3));
                assert_eq!(m.account_seq, Some(7));
                assert_eq!(m.delivery_seq, Some(11));
                assert_eq!(m.event_id.as_deref(), Some("event-wire-1"));
            }
            other => panic!("expected WritePts, got {other:?}"),
        }
    }

    #[test]
    fn wire_event_round_trip_write_device_seq_update() {
        let event = UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            date: 100,
            event_id: Some("event-device-seq-1".to_string()),
            updates: vec![im_protocol::protocol::UkUpdate { kind: None }],
        };
        let bytes = encode_event_msgpack(&event).unwrap();
        let decoded = decode_event_msgpack(&bytes).unwrap();
        match decoded {
            UpdatesEvent::WriteDeviceSeqUpdate {
                app_id,
                user_id,
                device_id,
                date,
                event_id,
                updates,
            } => {
                assert_eq!(app_id, 9);
                assert_eq!(user_id, 42);
                assert_eq!(device_id, 3);
                assert_eq!(date, 100);
                assert_eq!(event_id.as_deref(), Some("event-device-seq-1"));
                assert_eq!(updates.len(), 1);
            }
            other => panic!("expected WriteDeviceSeqUpdate, got {other:?}"),
        }
    }

    #[test]
    fn wire_event_round_trip_device_online() {
        let event = UpdatesEvent::DeviceOnline {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let bytes = encode_event_msgpack(&event).unwrap();
        let decoded = decode_event_msgpack(&bytes).unwrap();
        match decoded {
            UpdatesEvent::DeviceOnline {
                app_id,
                user_id,
                device_id,
            } => {
                assert_eq!(app_id, 9);
                assert_eq!(user_id, 42);
                assert_eq!(device_id, 3);
            }
            other => panic!("expected DeviceOnline, got {other:?}"),
        }
    }

    #[test]
    fn wire_event_round_trip_admin_disconnect_user_connections() {
        let event = UpdatesEvent::AdminDisconnectUserConnections {
            app_id: 9,
            user_id: 42,
            request_id: "request-1".to_string(),
            origin_node_id: Some("node-a".to_string()),
        };
        let bytes = encode_event_msgpack(&event).unwrap();
        let decoded = decode_event_msgpack(&bytes).unwrap();
        match decoded {
            UpdatesEvent::AdminDisconnectUserConnections {
                app_id,
                user_id,
                request_id,
                origin_node_id,
            } => {
                assert_eq!(app_id, 9);
                assert_eq!(user_id, 42);
                assert_eq!(request_id, "request-1");
                assert_eq!(origin_node_id.as_deref(), Some("node-a"));
            }
            other => panic!("expected AdminDisconnectUserConnections, got {other:?}"),
        }
    }

    #[test]
    fn wire_event_round_trip_authorization_session_revoked() {
        let event = UpdatesEvent::AuthorizationSessionRevoked {
            app_id: 9,
            user_id: 42,
            auth_session_id: "018fd2ea-1b4c-7c11-8b77-00000000af01".to_string(),
            request_id: "logout-1".to_string(),
            origin_node_id: Some("node-a".to_string()),
        };
        let bytes = encode_event_msgpack(&event).expect("encode session invalidation");
        let decoded = decode_event_msgpack(&bytes).expect("decode session invalidation");
        match decoded {
            UpdatesEvent::AuthorizationSessionRevoked {
                app_id,
                user_id,
                auth_session_id,
                request_id,
                origin_node_id,
            } => {
                assert_eq!(app_id, 9);
                assert_eq!(user_id, 42);
                assert_eq!(auth_session_id, "018fd2ea-1b4c-7c11-8b77-00000000af01");
                assert_eq!(request_id, "logout-1");
                assert_eq!(origin_node_id.as_deref(), Some("node-a"));
            }
            other => panic!("expected AuthorizationSessionRevoked, got {other:?}"),
        }
    }

    #[test]
    fn wire_event_round_trip_moderation_report_created() {
        let tenant_id = uuid::Uuid::new_v4().to_string();
        let event_id = uuid::Uuid::new_v4().to_string();
        let event = UpdatesEvent::ModerationReportCreated {
            tenant_id: tenant_id.clone(),
            app_id: 7,
            report_id: 9,
            target_type: "user".to_string(),
            target_id: Some("99".to_string()),
            report_status: "open".to_string(),
            event_id: event_id.clone(),
        };
        let bytes = encode_event_msgpack(&event).expect("encode moderation event");
        let decoded = decode_event_msgpack(&bytes).expect("decode moderation event");
        match decoded {
            UpdatesEvent::ModerationReportCreated {
                tenant_id: decoded_tenant_id,
                app_id,
                report_id,
                target_type,
                target_id,
                report_status,
                event_id: decoded_event_id,
            } => {
                assert_eq!(decoded_tenant_id, tenant_id);
                assert_eq!(app_id, 7);
                assert_eq!(report_id, 9);
                assert_eq!(target_type, "user");
                assert_eq!(target_id.as_deref(), Some("99"));
                assert_eq!(report_status, "open");
                assert_eq!(decoded_event_id, event_id);
            }
            other => panic!("expected ModerationReportCreated, got {other:?}"),
        }
    }

    #[test]
    fn wire_event_round_trip_push_notification() {
        let event = UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![1, 2, 3],
            push_type: PushType::QtsUpdate,
            update_message: Some(make_test_update_message()),
            seq: Some(77),
        });
        let bytes = encode_event_msgpack(&event).unwrap();
        let decoded = decode_event_msgpack(&bytes).unwrap();
        match decoded {
            UpdatesEvent::PushNotification(n) => {
                assert_eq!(n.app_id, 9);
                assert_eq!(n.device_ids, vec![1, 2, 3]);
                assert_eq!(n.push_type, PushType::QtsUpdate);
                assert!(n.update_message.is_some());
                assert_eq!(n.seq, Some(77));
            }
            other => panic!("expected PushNotification, got {other:?}"),
        }
    }

    #[test]
    fn wire_event_round_trip_traced_push_notification() {
        let event = UpdatesEvent::TracedPushNotification {
            notification: PushNotification {
                app_id: 9,
                user_id: 42,
                device_ids: vec![3],
                push_type: PushType::PtsUpdate,
                update_message: Some(make_test_update_message()),
                seq: Some(77),
            },
            traceparent: "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_string(),
        };
        let bytes = encode_event_msgpack(&event).unwrap();
        let decoded = decode_event_msgpack(&bytes).unwrap();
        match decoded {
            UpdatesEvent::TracedPushNotification {
                notification,
                traceparent,
            } => {
                assert_eq!(notification.app_id, 9);
                assert_eq!(notification.user_id, 42);
                assert_eq!(notification.push_type, PushType::PtsUpdate);
                assert_eq!(
                    traceparent,
                    "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
                );
            }
            other => panic!("expected TracedPushNotification, got {other:?}"),
        }
    }

    #[test]
    fn wire_event_round_trip_qts_confirmed() {
        let event = UpdatesEvent::QtsConfirmed {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            confirmed_qts: 999,
        };
        let bytes = encode_event_msgpack(&event).unwrap();
        let decoded = decode_event_msgpack(&bytes).unwrap();
        match decoded {
            UpdatesEvent::QtsConfirmed { confirmed_qts, .. } => {
                assert_eq!(confirmed_qts, 999);
            }
            other => panic!("expected QtsConfirmed, got {other:?}"),
        }
    }

    #[test]
    fn push_type_wire_round_trip_all_variants() {
        for pt in [
            PushType::PtsUpdate,
            PushType::QtsUpdate,
            PushType::ChannelUpdate,
            PushType::SupergroupUpdate,
            PushType::Realtime,
            PushType::DeviceSeqUpdate,
            PushType::RealtimeAccount {
                exclude_device_id: None,
            },
        ] {
            let wire = pt.to_wire();
            let restored = PushType::from_wire(wire, &mut Vec::new()).unwrap();
            assert_eq!(pt, restored);
        }
    }
}
