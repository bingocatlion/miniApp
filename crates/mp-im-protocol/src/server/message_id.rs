//! 服务器消息ID生成器
//!
//! 消息ID生成规则：
//! - 消息ID是64位整数
//! - 高32位：Unix时间戳（秒）
//! - 低32位：纳秒左移2位
//! - 服务器生成的消息ID必须满足 message_id & 3 == 0 (最后2位全为0)
//! - 确保消息ID严格递增且唯一
//! - 使用 moka 缓存来管理会话状态

use crate::lock::Mutex;
use crate::time::{Duration, SystemTime, UNIX_EPOCH};
use moka::future::Cache;
use std::sync::Arc;

/// 会话状态：上次生成的消息ID
#[derive(Clone)]
struct SessionState {
    last_msg_id: Arc<Mutex<i64>>,
}

impl SessionState {
    fn new() -> Self {
        Self {
            last_msg_id: Arc::new(Mutex::new(0)),
        }
    }
}

/// 服务器消息ID生成器
///
/// 为每个会话维护独立的消息ID序列，使用 moka 缓存管理
pub struct ServerMessageIdGenerator {
    /// 会话ID -> 会话状态
    sessions: Cache<i64, SessionState>,
    /// 时间偏移（秒），用于时钟同步
    time_offset: i32,
}

impl ServerMessageIdGenerator {
    /// 创建新的消息ID生成器
    ///
    /// # 参数
    /// - `max_capacity`: 最大缓存容量（会话数）
    /// - `ttl`: 会话状态的生存时间
    pub fn new(max_capacity: u64, ttl: Duration) -> Self {
        let sessions = Cache::builder()
            .max_capacity(max_capacity)
            .time_to_live(ttl)
            .build();

        Self {
            sessions,
            time_offset: 0,
        }
    }

    /// 使用默认配置创建生成器
    /// - 最大容量: 10000 个会话
    /// - TTL: 1小时
    pub fn with_defaults() -> Self {
        Self::new(10_000, Duration::from_secs(3600))
    }

    /// 创建带时间偏移的消息ID生成器
    pub fn with_time_offset(max_capacity: u64, ttl: Duration, time_offset: i32) -> Self {
        let sessions = Cache::builder()
            .max_capacity(max_capacity)
            .time_to_live(ttl)
            .build();

        Self {
            sessions,
            time_offset,
        }
    }

    /// 为指定会话生成下一个消息ID
    ///
    /// # 参数
    /// - `session_id`: 会话ID
    ///
    /// # 返回
    /// 生成的消息ID，保证 message_id & 3 == 0 且严格递增
    pub async fn next_id(&self, session_id: i64) -> i64 {
        // 获取或创建会话状态
        let state = self
            .sessions
            .get_with(session_id, async { SessionState::new() })
            .await;

        let mut last_msg_id = state.last_msg_id.lock();

        // 获取当前时间
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time is before epoch");

        // 计算秒数（加上时间偏移）
        let seconds = (now.as_secs() as i32 + self.time_offset) as u64;

        // 获取纳秒数
        let nanoseconds = now.subsec_nanos() as u64;

        // 生成新的消息ID: (seconds << 32) | (nanoseconds << 2)
        let mut new_msg_id = ((seconds << 32) | (nanoseconds << 2)) as i64;

        // 如果新ID不大于上次ID，则使用 last_msg_id + 3
        if *last_msg_id >= new_msg_id {
            new_msg_id = *last_msg_id + 3;
        }

        // 确保服务器消息ID满足 & 3 == 0 (最后2位全为0)
        // 与客户端相反：如果最后2位不为0，则调整
        while new_msg_id & 3 != 0 {
            new_msg_id += 1;
        }

        // 更新会话状态
        *last_msg_id = new_msg_id;

        // 确保满足服务器规则
        debug_assert_eq!(new_msg_id & 3, 0, "服务器消息ID必须满足 & 3 == 0");

        new_msg_id
    }

    /// 清除指定会话的状态
    pub async fn clear_session(&self, session_id: i64) {
        self.sessions.invalidate(&session_id).await;
    }

    /// 清除所有会话状态
    pub async fn clear_all(&self) {
        self.sessions.invalidate_all();
    }

    /// 获取当前缓存的会话数量
    pub fn session_count(&self) -> u64 {
        self.sessions.entry_count()
    }
}

impl Default for ServerMessageIdGenerator {
    fn default() -> Self {
        Self::with_defaults()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_server_message_id_last_two_bits_zero() {
        let generator = ServerMessageIdGenerator::with_defaults();

        for _ in 0..100 {
            let id = generator.next_id(1).await;
            assert_eq!(id & 3, 0, "服务器消息ID最后2位必须全为0");
        }
    }

    #[tokio::test]
    async fn test_server_message_id_strictly_increasing() {
        let generator = ServerMessageIdGenerator::with_defaults();
        let session_id = 1;

        let mut last_id = 0;
        for _ in 0..100 {
            let id = generator.next_id(session_id).await;
            assert!(id > last_id, "消息ID必须严格递增");
            last_id = id;
        }
    }

    #[tokio::test]
    async fn test_multiple_sessions() {
        let generator = ServerMessageIdGenerator::with_defaults();

        let id1 = generator.next_id(1).await;
        let id2 = generator.next_id(2).await;
        let id3 = generator.next_id(1).await;

        assert_eq!(id1 & 3, 0);
        assert_eq!(id2 & 3, 0);
        assert_eq!(id3 & 3, 0);
        assert!(id3 > id1);
    }

    #[tokio::test]
    async fn test_clear_session() {
        let generator = ServerMessageIdGenerator::with_defaults();

        let id1 = generator.next_id(1).await;
        generator.clear_session(1).await;
        let id2 = generator.next_id(1).await;

        assert_eq!(id1 & 3, 0);
        assert_eq!(id2 & 3, 0);
    }

    #[tokio::test]
    async fn test_cache_capacity() {
        let generator = ServerMessageIdGenerator::new(2, Duration::from_secs(60));

        generator.next_id(1).await;
        generator.next_id(2).await;
        generator.next_id(3).await;

        // 由于容量为2，应该有会话被淘汰
        // 但至少有2个会话在缓存中
        assert!(generator.session_count() <= 2);
    }
}
