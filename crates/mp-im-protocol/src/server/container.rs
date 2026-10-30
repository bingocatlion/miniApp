//! 服务器端消息容器管理模块
//!
//! 负责将多个Update批量打包成MessageContainer，
//! 支持压缩、批处理和序列验证

use crate::error::{ProtocolError, ProtocolResult};
use crate::protocol::{self, Message, UkUpdates};
use crate::time::{Duration, SystemTime, UNIX_EPOCH};
use flate2::write::{DeflateEncoder, GzEncoder};
use flate2::Compression;
use prost::Message as ProstMessage;
use std::collections::VecDeque;

/// 消息容器管理器
pub struct MessageContainerManager {
    pending_updates: VecDeque<UkUpdates>,
    max_batch_size: usize,
    #[allow(dead_code)]
    max_batch_delay: Duration,
    compression_enabled: bool,
    compression_threshold: usize,
    preferred_compression_type: protocol::CompressionType,
    next_container_id: i64,
    next_message_id: i64,
}

impl MessageContainerManager {
    pub fn new(max_batch_size: usize, max_batch_delay_ms: u64) -> Self {
        Self {
            pending_updates: VecDeque::new(),
            max_batch_size,
            max_batch_delay: Duration::from_millis(max_batch_delay_ms),
            compression_enabled: true,
            compression_threshold: 1024,
            preferred_compression_type: protocol::CompressionType::CompressionGzip,
            next_container_id: 1,
            next_message_id: 1,
        }
    }

    pub fn set_compression(&mut self, enabled: bool, threshold: usize) {
        self.compression_enabled = enabled;
        self.compression_threshold = threshold;
    }

    pub fn set_compression_type(&mut self, compression_type: protocol::CompressionType) {
        self.preferred_compression_type = compression_type;
    }

    /// 添加单个更新到批次
    pub fn add_update(&mut self, updates: UkUpdates) -> Option<protocol::MessageContainer> {
        self.pending_updates.push_back(updates);

        if self.pending_updates.len() >= self.max_batch_size {
            Some(self.create_message_container())
        } else {
            None
        }
    }

    /// 创建消息容器
    pub fn create_message_container(&mut self) -> protocol::MessageContainer {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        let mut messages = Vec::new();

        // 只取max_batch_size个更新，而不是全部
        let batch_count = self.max_batch_size.min(self.pending_updates.len());
        for _ in 0..batch_count {
            if let Some(update) = self.pending_updates.pop_front() {
                let message = Message {
                    message_id: self.next_message_id(),
                    session_id: 0,
                    constructor_id: 300, // UPDATE_LIST
                    timestamp,
                    device_id: 0, // 服务器推送消息不需要device_id
                    payload: Some(protocol::message::Payload::UkUpdates(update)),
                };
                messages.push(message);
            }
        }

        let message_count = messages.len() as i32;
        let mut container = protocol::MessageContainer {
            container_id: self.next_container_id,
            server_timestamp: timestamp,
            client_timestamp: timestamp,
            messages,
            message_count,
            auth_key_hash: vec![],
            encrypted: false,
            seq_no: 0,
            compressed: false,
            compression_type: protocol::CompressionType::CompressionNone as i32,
            uncompressed_size: 0,
        };

        self.next_container_id += 1;

        // 如果启用压缩，尝试压缩
        if self.compression_enabled {
            let _ = self.compress_container(&mut container);
        }

        container
    }

    /// 强制刷新容器（即使未满）
    pub fn flush(&mut self) -> Option<protocol::MessageContainer> {
        if !self.pending_updates.is_empty() {
            Some(self.create_message_container())
        } else {
            None
        }
    }

    /// 处理收到的更新列表
    pub fn process_update_list(&mut self, _updates: UkUpdates) -> ProtocolResult<()> {
        Ok(())
    }

    /// 压缩容器
    fn compress_container(&self, container: &mut protocol::MessageContainer) -> ProtocolResult<()> {
        if self.preferred_compression_type == protocol::CompressionType::CompressionNone {
            return Ok(());
        }

        let uncompressed_data = protocol::MessageContainer {
            container_id: container.container_id,
            server_timestamp: container.server_timestamp,
            client_timestamp: container.client_timestamp,
            messages: container.messages.clone(),
            message_count: container.message_count,
            auth_key_hash: container.auth_key_hash.clone(),
            encrypted: false,
            seq_no: container.seq_no,
            compressed: false,
            compression_type: protocol::CompressionType::CompressionNone as i32,
            uncompressed_size: 0,
        };

        let uncompressed_bytes = uncompressed_data.encode_to_vec();
        let uncompressed_size = uncompressed_bytes.len();

        if uncompressed_size < self.compression_threshold {
            return Ok(());
        }

        let compressed_bytes = match self.preferred_compression_type {
            protocol::CompressionType::CompressionGzip => {
                let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
                std::io::Write::write_all(&mut encoder, &uncompressed_bytes)
                    .map_err(|e| ProtocolError::CompressionError(e.to_string()))?;
                encoder
                    .finish()
                    .map_err(|e| ProtocolError::CompressionError(e.to_string()))?
            }
            protocol::CompressionType::CompressionDeflate => {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
                std::io::Write::write_all(&mut encoder, &uncompressed_bytes)
                    .map_err(|e| ProtocolError::CompressionError(e.to_string()))?;
                encoder
                    .finish()
                    .map_err(|e| ProtocolError::CompressionError(e.to_string()))?
            }
            protocol::CompressionType::CompressionNone => return Ok(()),
        };

        // 仅写入压缩提示，不破坏容器内容。
        // 真正压缩在 WireProtocol 编码层执行，避免此处丢失 messages。
        if compressed_bytes.len() < uncompressed_size {
            container.compressed = false;
            container.compression_type = self.preferred_compression_type as i32;
            container.uncompressed_size = uncompressed_size as i32;
        }

        Ok(())
    }

    fn next_message_id(&mut self) -> i64 {
        let id = self.next_message_id;
        self.next_message_id += 1;
        id
    }

    /// 获取当前统计信息
    pub fn stats(&self) -> ContainerStats {
        ContainerStats {
            pending_updates_count: self.pending_updates.len(),
            next_container_id: self.next_container_id,
            next_message_id: self.next_message_id,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ContainerStats {
    pub pending_updates_count: usize,
    pub next_container_id: i64,
    pub next_message_id: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::UpdateBuilder;
    use proptest::prelude::*;

    // ========== 属性测试 ==========

    /// **Feature: role-based-refactoring, Property 6: 消息容器批处理正确性**
    /// **Validates: Requirements 3.3**
    ///
    /// 属性6: 消息容器批处理正确性
    /// 对于任意Update序列，当达到批处理大小时，容器管理器应返回包含正确数量消息的容器
    #[test]
    fn property_container_batch_processing_correctness() {
        proptest!(|(
            batch_size in 1usize..=20,
            num_updates in 1usize..=100,
            base_update_id in 1i64..=1000,
            base_pts in 1i64..=1000
        )| {
            let mut manager = MessageContainerManager::new(batch_size, 1000);
            // 禁用压缩以便测试批处理逻辑
            manager.set_compression(false, 1024);
            let mut containers_created = 0;
            let mut total_messages_in_containers = 0;

            // 添加更新
            for i in 0..num_updates {
                let update = UpdateBuilder::new(
                    base_update_id + i as i64,
                    base_pts + i as i64,
                    1
                )
                .build_new_message(
                    1000 + i as i64,
                    1,
                    2,
                    format!("Message {}", i)
                )
                .expect("should build update");

                if let Some(container) = manager.add_update(update) {
                    containers_created += 1;
                    total_messages_in_containers += container.message_count as usize;

                    // 属性：每个容器应该包含正确数量的消息（等于batch_size）
                    prop_assert_eq!(
                        container.message_count as usize,
                        batch_size,
                        "Container should contain exactly batch_size messages"
                    );
                }
            }

            // 刷新剩余的更新
            if let Some(final_container) = manager.flush() {
                containers_created += 1;
                total_messages_in_containers += final_container.message_count as usize;

                // 属性：最后一个容器应该包含剩余的消息（<= batch_size）
                prop_assert!(
                    final_container.message_count as usize <= batch_size,
                    "Final container should contain at most batch_size messages"
                );
            }

            // 属性：所有消息都应该被包含在容器中
            prop_assert_eq!(
                total_messages_in_containers,
                num_updates,
                "All updates should be included in containers"
            );

            // 属性：容器数量应该正确
            let expected_containers = (num_updates + batch_size - 1) / batch_size;
            prop_assert_eq!(
                containers_created,
                expected_containers,
                "Number of containers should match expected"
            );
        });
    }

    // ========== 单元测试 ==========

    #[test]
    fn test_message_container_creation() {
        let mut manager = MessageContainerManager::new(5, 1000);

        // 添加更新
        for i in 0..3 {
            let update = UpdateBuilder::new(i + 1, 100 + i, 1)
                .build_new_message(1000 + i, 1, 2, format!("Message {}", i))
                .expect("should build update");

            manager.add_update(update);
        }

        let stats = manager.stats();
        assert_eq!(stats.pending_updates_count, 3);

        // 添加到达最大批处理大小
        for i in 3..5 {
            let update = UpdateBuilder::new(i + 1, 100 + i, 1)
                .build_new_message(1000 + i, 1, 2, format!("Message {}", i))
                .expect("should build update");

            let container = manager.add_update(update);
            if i == 4 {
                assert!(container.is_some());
            }
        }
    }

    #[test]
    fn test_update_process_noop() {
        let mut manager = MessageContainerManager::new(10, 1000);
        let update = UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 1, 2, "Test".to_string())
            .expect("should build update");
        assert!(manager.process_update_list(update).is_ok());
    }

    #[test]
    fn test_flush_partial_updates() {
        let mut manager = MessageContainerManager::new(10, 1000);

        for i in 0..3 {
            let update = UpdateBuilder::new(i + 1, 100 + i, 1)
                .build_new_message(1000 + i, 1, 2, format!("Message {}", i))
                .expect("should build update");

            manager.add_update(update);
        }

        let stats_before = manager.stats();
        assert_eq!(stats_before.pending_updates_count, 3);

        let container = manager.flush().expect("should flush");
        assert_eq!(container.message_count, 3);

        let stats_after = manager.stats();
        assert_eq!(stats_after.pending_updates_count, 0);
    }

    #[test]
    fn test_compression_settings() {
        let mut manager = MessageContainerManager::new(5, 1000);
        manager.set_compression(false, 512);

        assert!(!manager.compression_enabled);
        assert_eq!(manager.compression_threshold, 512);
    }

    #[test]
    fn test_compression_enabled_does_not_drop_messages() {
        let mut manager = MessageContainerManager::new(1, 1000);
        manager.set_compression(true, 1);
        manager.set_compression_type(protocol::CompressionType::CompressionDeflate);

        let update = UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 1, 2, "A".repeat(4096))
            .expect("should build update");

        let container = manager
            .add_update(update)
            .expect("should produce container");
        assert_eq!(container.message_count, 1);
        assert_eq!(container.messages.len(), 1);
        assert!(!container.compressed);
        assert_eq!(
            container.compression_type,
            protocol::CompressionType::CompressionDeflate as i32
        );
        assert!(container.uncompressed_size > 0);
    }
}
