//! 消息相关数据结构
//!
//! 定义消息、消息头、投递保证等核心数据结构。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// 消息投递保证级别
#[allow(
    clippy::enum_variant_names,
    reason = "Preserve the public delivery guarantee names"
)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryGuarantee {
    /// 最多一次（可能丢失）
    AtMostOnce,
    /// 至少一次（可能重复）
    #[default]
    AtLeastOnce,
    /// 恰好一次（精确一次）
    ExactlyOnce,
}

/// 消息优先级
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MessagePriority {
    /// 低优先级
    Low = 0,
    /// 普通优先级
    #[default]
    Normal = 5,
    /// 高优先级
    High = 9,
}

/// 消息状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    /// 待发送
    Pending,
    /// 已发送
    Sent,
    /// 已投递
    Delivered,
    /// 已确认
    Acknowledged,
    /// 失败
    Failed,
    /// 已过期
    Expired,
}

/// 消息偏移量
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Offset(pub u64);

impl Offset {
    /// 创建新的偏移量
    pub fn new(value: u64) -> Self {
        Self(value)
    }

    /// 获取偏移量值
    pub fn value(&self) -> u64 {
        self.0
    }

    /// 下一个偏移量
    pub fn next(&self) -> Self {
        Self(self.0 + 1)
    }
}

impl From<u64> for Offset {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

impl From<Offset> for u64 {
    fn from(offset: Offset) -> Self {
        offset.0
    }
}

/// 分区信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartitionInfo {
    /// 分区 ID
    pub id: u32,
    /// 领导者节点
    pub leader: Option<String>,
    /// 副本节点列表
    pub replicas: Vec<String>,
    /// 同步副本列表
    pub in_sync_replicas: Vec<String>,
    /// 起始偏移量
    pub beginning_offset: Offset,
    /// 结束偏移量
    pub end_offset: Offset,
}

/// 消息头
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MessageHeaders {
    headers: HashMap<String, String>,
}

impl MessageHeaders {
    /// 创建空的消息头
    pub fn new() -> Self {
        Self {
            headers: HashMap::new(),
        }
    }

    /// 添加头信息
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) -> &mut Self {
        self.headers.insert(key.into(), value.into());
        self
    }

    /// 获取头信息
    pub fn get(&self, key: &str) -> Option<&String> {
        self.headers.get(key)
    }

    /// 移除头信息
    pub fn remove(&mut self, key: &str) -> Option<String> {
        self.headers.remove(key)
    }

    /// 检查是否包含某个键
    pub fn contains_key(&self, key: &str) -> bool {
        self.headers.contains_key(key)
    }

    /// 获取所有头信息
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.headers.iter()
    }

    /// 头信息数量
    pub fn len(&self) -> usize {
        self.headers.len()
    }

    /// 是否为空
    pub fn is_empty(&self) -> bool {
        self.headers.is_empty()
    }
}

impl From<HashMap<String, String>> for MessageHeaders {
    fn from(headers: HashMap<String, String>) -> Self {
        Self { headers }
    }
}

impl From<MessageHeaders> for HashMap<String, String> {
    fn from(headers: MessageHeaders) -> Self {
        headers.headers
    }
}

/// 消息构建器
#[derive(Debug, Clone)]
pub struct MessageBuilder {
    payload: Vec<u8>,
    key: Option<Vec<u8>>,
    headers: MessageHeaders,
    priority: MessagePriority,
    delivery_guarantee: DeliveryGuarantee,
    delay_ms: Option<u64>,
    ttl_ms: Option<u64>,
    message_id: Option<String>,
}

impl MessageBuilder {
    /// 创建新的消息构建器
    pub fn new() -> Self {
        Self {
            payload: Vec::new(),
            key: None,
            headers: MessageHeaders::new(),
            priority: MessagePriority::default(),
            delivery_guarantee: DeliveryGuarantee::default(),
            delay_ms: None,
            ttl_ms: None,
            message_id: None,
        }
    }

    /// 设置消息负载
    pub fn payload(mut self, payload: impl Into<Vec<u8>>) -> Self {
        self.payload = payload.into();
        self
    }

    /// 设置消息键
    pub fn key(mut self, key: impl Into<Vec<u8>>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置消息头
    pub fn header(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(key, value);
        self
    }

    /// 设置消息头集合
    pub fn headers(mut self, headers: MessageHeaders) -> Self {
        self.headers = headers;
        self
    }

    /// 设置优先级
    pub fn priority(mut self, priority: MessagePriority) -> Self {
        self.priority = priority;
        self
    }

    /// 设置投递保证
    pub fn delivery_guarantee(mut self, guarantee: DeliveryGuarantee) -> Self {
        self.delivery_guarantee = guarantee;
        self
    }

    /// 设置延迟投递（毫秒）
    pub fn delay_ms(mut self, delay: u64) -> Self {
        self.delay_ms = Some(delay);
        self
    }

    /// 设置消息 TTL（毫秒）
    pub fn ttl_ms(mut self, ttl: u64) -> Self {
        self.ttl_ms = Some(ttl);
        self
    }

    /// 设置消息 ID
    pub fn message_id(mut self, id: impl Into<String>) -> Self {
        self.message_id = Some(id.into());
        self
    }

    /// 构建消息
    pub fn build(self) -> Message {
        Message {
            id: self
                .message_id
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            payload: self.payload,
            key: self.key,
            headers: self.headers,
            priority: self.priority,
            delivery_guarantee: self.delivery_guarantee,
            delay_ms: self.delay_ms,
            ttl_ms: self.ttl_ms,
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64,
        }
    }
}

impl Default for MessageBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// 消息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    /// 消息 ID
    pub id: String,
    /// 消息负载
    pub payload: Vec<u8>,
    /// 消息键（用于分区）
    pub key: Option<Vec<u8>>,
    /// 消息头
    pub headers: MessageHeaders,
    /// 优先级
    pub priority: MessagePriority,
    /// 投递保证
    pub delivery_guarantee: DeliveryGuarantee,
    /// 延迟投递（毫秒）
    pub delay_ms: Option<u64>,
    /// 消息 TTL（毫秒）
    pub ttl_ms: Option<u64>,
    /// 时间戳（Unix 毫秒）
    pub timestamp: u64,
}

impl Message {
    /// 创建消息构建器
    pub fn builder() -> MessageBuilder {
        MessageBuilder::new()
    }

    /// 创建简单消息
    pub fn new(payload: impl Into<Vec<u8>>) -> Self {
        MessageBuilder::new().payload(payload).build()
    }

    /// 获取消息负载的字符串形式
    pub fn payload_str(&self) -> Result<&str, std::str::Utf8Error> {
        std::str::from_utf8(&self.payload)
    }

    /// 获取消息键的字符串形式
    pub fn key_str(&self) -> Option<Result<&str, std::str::Utf8Error>> {
        self.key.as_ref().map(|k| std::str::from_utf8(k))
    }

    /// 消息大小（字节）
    pub fn size(&self) -> usize {
        let mut size = self.payload.len();
        if let Some(ref key) = self.key {
            size += key.len();
        }
        for (k, v) in self.headers.iter() {
            size += k.len() + v.len();
        }
        size
    }

    /// 是否已过期
    pub fn is_expired(&self) -> bool {
        if let Some(ttl) = self.ttl_ms {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64;
            now > self.timestamp + ttl
        } else {
            false
        }
    }

    /// 序列化为 JSON
    pub fn to_json(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// 从 JSON 反序列化
    pub fn from_json(data: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(data)
    }

    /// 序列化为 Bincode
    pub fn to_bincode(&self) -> Result<Vec<u8>, bincode::Error> {
        bincode::serialize(self)
    }

    /// 从 Bincode 反序列化
    pub fn from_bincode(data: &[u8]) -> Result<Self, bincode::Error> {
        bincode::deserialize(data)
    }
}

/// 接收后应用可调用一次的异步确认回调。
type AckCallback = Box<
    dyn FnOnce() -> futures_util::future::BoxFuture<'static, crate::mq::MqResult<()>> + Send + Sync,
>;

/// 接收到的消息
pub struct ReceivedMessage {
    /// 原始消息
    pub message: Message,
    /// 主题
    pub topic: String,
    /// 分区 ID
    pub partition: Option<u32>,
    /// 偏移量
    pub offset: Offset,
    /// 接收时间戳
    pub received_at: u64,
    /// 确认函数
    ack_fn: Option<AckCallback>,
    /// 拒绝确认函数
    nack_fn: Option<AckCallback>,
}

impl std::fmt::Debug for ReceivedMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReceivedMessage")
            .field("message", &self.message)
            .field("topic", &self.topic)
            .field("partition", &self.partition)
            .field("offset", &self.offset)
            .field("received_at", &self.received_at)
            .field("ack_fn", &self.ack_fn.is_some())
            .field("nack_fn", &self.nack_fn.is_some())
            .finish()
    }
}

impl ReceivedMessage {
    /// 创建接收到的消息
    pub fn new(message: Message, topic: String, partition: Option<u32>, offset: Offset) -> Self {
        Self {
            message,
            topic,
            partition,
            offset,
            received_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64,
            ack_fn: None,
            nack_fn: None,
        }
    }

    /// 设置确认函数
    pub fn with_ack<F, Fut>(mut self, ack_fn: F) -> Self
    where
        F: FnOnce() -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<(), crate::mq::error::MqError>> + Send + 'static,
    {
        self.ack_fn = Some(Box::new(move || Box::pin(ack_fn())));
        self
    }

    /// 确认消息
    pub async fn ack(self) -> Result<(), crate::mq::error::MqError> {
        if let Some(ack_fn) = self.ack_fn {
            ack_fn().await
        } else {
            Ok(())
        }
    }

    /// Set the adapter callback that rejects this delivery.
    pub fn with_nack<F, Fut>(mut self, nack_fn: F) -> Self
    where
        F: FnOnce() -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = crate::mq::MqResult<()>> + Send + 'static,
    {
        self.nack_fn = Some(Box::new(move || Box::pin(nack_fn())));
        self
    }

    /// Reject this delivery. Durable adapters may schedule redelivery.
    pub async fn nack(self) -> crate::mq::MqResult<()> {
        if let Some(nack_fn) = self.nack_fn {
            nack_fn().await
        } else {
            Ok(())
        }
    }

    /// 获取消息负载引用
    pub fn payload(&self) -> &[u8] {
        &self.message.payload
    }

    /// 获取消息键引用
    pub fn key(&self) -> Option<&[u8]> {
        self.message.key.as_deref()
    }

    /// 获取消息头引用
    pub fn headers(&self) -> &MessageHeaders {
        &self.message.headers
    }

    /// 获取消息 ID
    pub fn id(&self) -> &str {
        &self.message.id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_message_builder() {
        let msg = Message::builder()
            .payload(b"Hello, World!")
            .key(b"user-123")
            .header("type", "greeting")
            .priority(MessagePriority::High)
            .ttl_ms(60000)
            .build();

        assert_eq!(msg.payload, b"Hello, World!");
        assert_eq!(msg.key.as_deref(), Some(b"user-123".as_slice()));
        assert_eq!(msg.headers.get("type"), Some(&"greeting".to_string()));
        assert_eq!(msg.priority, MessagePriority::High);
        assert_eq!(msg.ttl_ms, Some(60000));
    }

    #[test]
    fn test_message_size() {
        let msg = Message::builder()
            .payload(b"test")
            .key(b"key")
            .header("h1", "v1")
            .build();

        let size = msg.size();
        assert!(size > 4); // payload + key + headers
    }

    #[test]
    fn test_message_serialization() {
        let msg = Message::new(b"test payload");

        // JSON
        let json = msg.to_json().unwrap();
        let decoded = Message::from_json(&json).unwrap();
        assert_eq!(decoded.payload, msg.payload);

        // Bincode
        let bincode = msg.to_bincode().unwrap();
        let decoded = Message::from_bincode(&bincode).unwrap();
        assert_eq!(decoded.payload, msg.payload);
    }

    #[test]
    fn test_message_headers() {
        let mut headers = MessageHeaders::new();
        headers.insert("key1", "value1");
        headers.insert("key2", "value2");

        assert_eq!(headers.len(), 2);
        assert_eq!(headers.get("key1"), Some(&"value1".to_string()));
        assert!(headers.contains_key("key2"));

        headers.remove("key1");
        assert_eq!(headers.len(), 1);
    }

    #[test]
    fn test_offset() {
        let offset = Offset::new(100);
        assert_eq!(offset.value(), 100);

        let next = offset.next();
        assert_eq!(next.value(), 101);
    }
}
