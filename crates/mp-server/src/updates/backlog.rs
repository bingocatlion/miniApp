//! Updates MQ backlog 诊断模型。
//!
//! 这些纯数据结构常驻编译，避免 Admin / Monitoring 在未启用 MQ 后端
//! feature 时依赖可选 `mq` 模块。

/// 单个分区的 backlog / lag 采样。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MqPartitionBacklog {
    /// 分区 ID。
    pub partition_id: u32,
    /// retention 内最早 offset。
    pub beginning_offset: Option<u64>,
    /// 当前 high watermark / end offset。
    pub end_offset: Option<u64>,
    /// 消费组已提交 offset。
    pub committed_offset: Option<u64>,
    /// 该分区可证明的 consumer lag。
    pub lag: Option<u64>,
}

/// MQ backlog 诊断快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MqBacklogSnapshot {
    /// 后端名称。
    pub backend: &'static str,
    /// Topic 名称。
    pub topic: String,
    /// 消费组。没有消费组时不能把 topic 消息数等同为 consumer backlog。
    pub consumer_group: Option<String>,
    /// 当前后端是否支持可证明 backlog / lag 探测。
    pub supported: bool,
    /// 可证明的未处理数量。
    pub backlog: Option<u64>,
    /// 可证明的总 lag。
    pub lag: Option<u64>,
    /// Topic 总消息数或 retention 内消息数，仅作诊断，不等同 backlog。
    pub message_count: Option<u64>,
    /// 分区级采样。
    pub partitions: Vec<MqPartitionBacklog>,
    /// 采样时间，Unix epoch 毫秒。
    pub sampled_at_ms: i64,
    /// 不支持或采样失败时的诊断原因。
    pub error: Option<String>,
}

impl MqBacklogSnapshot {
    /// 构造不支持 backlog 探测的诊断快照，避免默认 0 误报。
    pub fn unsupported(
        backend: &'static str,
        topic: impl Into<String>,
        consumer_group: Option<&str>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            backend,
            topic: topic.into(),
            consumer_group: consumer_group.map(ToOwned::to_owned),
            supported: false,
            backlog: None,
            lag: None,
            message_count: None,
            partitions: Vec::new(),
            sampled_at_ms: chrono::Utc::now().timestamp_millis(),
            error: Some(reason.into()),
        }
    }
}
