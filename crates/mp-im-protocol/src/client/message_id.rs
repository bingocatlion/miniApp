//! 客户端消息ID生成器
//!
//! 消息ID生成规则：
//! - 消息ID是64位整数
//! - 高32位：Unix时间戳（秒）
//! - 低32位：纳秒左移2位
//! - 客户端生成的消息ID必须满足 message_id & 3 != 0 (最后2位不全为0)
//! - 确保消息ID严格递增且唯一

use crate::time::{SystemTime, UNIX_EPOCH};
use std::collections::HashMap;
use std::sync::Mutex;

/// 客户端消息ID生成器
///
/// 为每个会话维护独立的消息ID序列
pub struct ClientMessageIdGenerator {
    /// 会话ID -> 上次生成的消息ID
    sessions: Mutex<HashMap<i64, i64>>,
    /// 时间偏移（秒），用于时钟同步
    time_offset: i32,
}

impl ClientMessageIdGenerator {
    /// 创建新的消息ID生成器
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            time_offset: 0,
        }
    }

    /// 创建带时间偏移的消息ID生成器
    ///
    /// # 参数
    /// - `time_offset`: 时间偏移（秒），用于与服务器时间同步
    pub fn with_time_offset(time_offset: i32) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            time_offset,
        }
    }

    /// 设置时间偏移
    pub fn set_time_offset(&mut self, offset: i32) {
        self.time_offset = offset;
    }

    /// 为指定会话生成下一个消息ID
    ///
    /// # 参数
    /// - `session_id`: 会话ID
    ///
    /// # 返回
    /// 生成的消息ID，保证 message_id & 3 != 0 且严格递增
    pub fn next_id(&self, session_id: i64) -> i64 {
        let mut sessions = self.sessions.lock().unwrap();

        // 获取上次生成的消息ID
        let last_msg_id = *sessions.get(&session_id).unwrap_or(&0);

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
        if last_msg_id >= new_msg_id {
            new_msg_id = last_msg_id + 3;
        }

        // 确保客户端消息ID满足 & 3 != 0 (最后2位不全为0)
        while new_msg_id & 3 == 0 {
            new_msg_id += 1;
        }

        // 更新会话状态
        sessions.insert(session_id, new_msg_id);

        // 确保满足客户端规则
        debug_assert_ne!(new_msg_id & 3, 0, "客户端消息ID必须满足 & 3 != 0");
        debug_assert!(
            new_msg_id > last_msg_id || last_msg_id == 0,
            "消息ID必须严格递增"
        );

        new_msg_id
    }

    /// 清除指定会话的状态
    pub fn clear_session(&self, session_id: i64) {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.remove(&session_id);
    }

    /// 清除所有会话状态
    pub fn clear_all(&self) {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.clear();
    }
}

impl Default for ClientMessageIdGenerator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_client_message_id_last_two_bits_not_zero() {
        let generator = ClientMessageIdGenerator::new();

        for _ in 0..100 {
            let id = generator.next_id(1);
            assert_ne!(id & 3, 0, "客户端消息ID最后2位不能全为0");
        }
    }

    #[test]
    fn test_client_message_id_strictly_increasing() {
        let generator = ClientMessageIdGenerator::new();
        let session_id = 1;

        let mut last_id = 0;
        for _ in 0..100 {
            let id = generator.next_id(session_id);
            assert!(id > last_id, "消息ID必须严格递增");
            last_id = id;
        }
    }

    #[test]
    fn test_multiple_sessions() {
        let generator = ClientMessageIdGenerator::new();

        let id1 = generator.next_id(1);
        let id2 = generator.next_id(2);
        let id3 = generator.next_id(1);

        assert_ne!(id1 & 3, 0);
        assert_ne!(id2 & 3, 0);
        assert_ne!(id3 & 3, 0);
        assert!(id3 > id1);
    }

    #[test]
    fn test_clear_session() {
        let generator = ClientMessageIdGenerator::new();

        let id1 = generator.next_id(1);
        generator.clear_session(1);
        let id2 = generator.next_id(1);

        assert_ne!(id1 & 3, 0);
        assert_ne!(id2 & 3, 0);
    }

    #[test]
    fn test_time_offset() {
        let generator = ClientMessageIdGenerator::with_time_offset(3600); // 1小时偏移

        let id = generator.next_id(1);
        assert_ne!(id & 3, 0);
    }
}
