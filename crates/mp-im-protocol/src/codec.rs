//! Message Codec Module (Shared)
//!
//! This module provides encoding and decoding functionality for message containers.
//! It is shared across all features (client, server, and shared components).
//!
//! # Components
//!
//! - `MessageCodec`: Core codec for encoding/decoding MessageContainer with compression support
//! - `CodecStats`: Statistics for codec operations
//!
//! # Encryption Support
//!
//! The `EncryptedMessageCodec` is available when the `client` feature is enabled,
//! providing transparent encryption/decryption during encoding/decoding.

use crate::error::{ProtocolError, ProtocolResult};
use crate::protocol::{CompressionType, MessageContainer};
use flate2::read::{DeflateDecoder, GzDecoder};
use flate2::write::{DeflateEncoder, GzEncoder};
use flate2::Compression;
use prost::Message as ProstMessage;
use std::io::{Read, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressionAlgorithm {
    Gzip,
    Deflate,
}

/// 编解码器 (Shared)
///
/// Core codec for encoding and decoding MessageContainer objects.
/// Supports optional compression based on configurable thresholds.
pub struct MessageCodec {
    max_frame_size: usize,
    compression_threshold: usize,
    compression_enabled: bool,
}

impl MessageCodec {
    /// Create a new MessageCodec with specified limits
    ///
    /// # Arguments
    /// * `max_frame_size` - Maximum allowed frame size in bytes
    /// * `compression_threshold` - Minimum size to trigger compression
    pub fn new(max_frame_size: usize, compression_threshold: usize) -> Self {
        Self {
            max_frame_size,
            compression_threshold,
            compression_enabled: true,
        }
    }

    /// Enable or disable compression
    pub fn set_compression_enabled(&mut self, enabled: bool) {
        self.compression_enabled = enabled;
    }

    /// Get the maximum frame size
    pub fn max_frame_size(&self) -> usize {
        self.max_frame_size
    }

    /// Get the compression threshold
    pub fn compression_threshold(&self) -> usize {
        self.compression_threshold
    }

    /// Check if compression is enabled
    pub fn is_compression_enabled(&self) -> bool {
        self.compression_enabled
    }

    /// 编码MessageContainer（支持压缩）
    pub fn encode_container(&self, container: &MessageContainer) -> ProtocolResult<Vec<u8>> {
        let uncompressed_data = container.encode_to_vec();
        let uncompressed_size = uncompressed_data.len();

        // 检查帧大小限制
        if uncompressed_size > self.max_frame_size {
            return Err(ProtocolError::FrameTooLarge {
                size: uncompressed_size,
                max_size: self.max_frame_size,
            });
        }

        // 如果启用压缩且超过阈值，尝试压缩
        if self.compression_enabled && uncompressed_size >= self.compression_threshold {
            let algorithm =
                if container.compression_type == CompressionType::CompressionDeflate as i32 {
                    CompressionAlgorithm::Deflate
                } else {
                    CompressionAlgorithm::Gzip
                };

            match self.compress_data_with_algorithm(&uncompressed_data, algorithm) {
                Ok(compressed) => {
                    if compressed.len() < uncompressed_size {
                        return Ok(compressed);
                    }
                }
                Err(e) => {
                    tracing::warn!("Compression failed, using uncompressed: {}", e);
                }
            }
        }

        Ok(uncompressed_data)
    }

    /// 解码MessageContainer
    pub fn decode_container(&self, data: &[u8]) -> ProtocolResult<MessageContainer> {
        if data.is_empty() {
            return Err(ProtocolError::InvalidMessageFormat);
        }

        if data.len() > self.max_frame_size {
            return Err(ProtocolError::FrameTooLarge {
                size: data.len(),
                max_size: self.max_frame_size,
            });
        }

        if let Ok(container) = MessageContainer::decode(data) {
            return Ok(container);
        }

        for algorithm in [CompressionAlgorithm::Gzip, CompressionAlgorithm::Deflate] {
            if let Ok(decompressed) = self.decompress_data_with_algorithm(data, algorithm) {
                if let Ok(container) = MessageContainer::decode(decompressed.as_slice()) {
                    return Ok(container);
                }
            }
        }

        MessageContainer::decode(data).map_err(|e| ProtocolError::DecodingError(e.to_string()))
    }

    /// 压缩数据
    pub fn compress_data(&self, data: &[u8]) -> ProtocolResult<Vec<u8>> {
        self.compress_data_with_algorithm(data, CompressionAlgorithm::Gzip)
    }

    /// 解压数据
    pub fn decompress_data(&self, compressed: &[u8]) -> ProtocolResult<Vec<u8>> {
        self.decompress_data_with_algorithm(compressed, CompressionAlgorithm::Gzip)
    }

    pub fn compress_data_with_algorithm(
        &self,
        data: &[u8],
        algorithm: CompressionAlgorithm,
    ) -> ProtocolResult<Vec<u8>> {
        match algorithm {
            CompressionAlgorithm::Gzip => {
                let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
                encoder
                    .write_all(data)
                    .map_err(|e| ProtocolError::CompressionError(e.to_string()))?;

                encoder
                    .finish()
                    .map_err(|e| ProtocolError::CompressionError(e.to_string()))
            }
            CompressionAlgorithm::Deflate => {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
                encoder
                    .write_all(data)
                    .map_err(|e| ProtocolError::CompressionError(e.to_string()))?;

                encoder
                    .finish()
                    .map_err(|e| ProtocolError::CompressionError(e.to_string()))
            }
        }
    }

    pub fn decompress_data_with_algorithm(
        &self,
        compressed: &[u8],
        algorithm: CompressionAlgorithm,
    ) -> ProtocolResult<Vec<u8>> {
        let mut decompressed = Vec::new();

        match algorithm {
            CompressionAlgorithm::Gzip => {
                let mut decoder = GzDecoder::new(compressed);
                decoder
                    .read_to_end(&mut decompressed)
                    .map_err(|e| ProtocolError::DecompressionError(e.to_string()))?;
            }
            CompressionAlgorithm::Deflate => {
                let mut decoder = DeflateDecoder::new(compressed);
                decoder
                    .read_to_end(&mut decompressed)
                    .map_err(|e| ProtocolError::DecompressionError(e.to_string()))?;
            }
        }

        if decompressed.len() > self.max_frame_size {
            return Err(ProtocolError::FrameTooLarge {
                size: decompressed.len(),
                max_size: self.max_frame_size,
            });
        }

        Ok(decompressed)
    }

    /// 计算数据哈希（用于身份验证）
    pub fn calculate_hash(&self, data: &[u8]) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(data);
        hasher.finalize().to_vec()
    }

    /// 验证消息完整性
    pub fn verify_integrity(&self, data: &[u8], hash: &[u8]) -> bool {
        self.calculate_hash(data) == hash
    }
}

/// 性能统计 (Shared)
#[derive(Debug, Clone, Default)]
pub struct CodecStats {
    pub encoded_frames: u64,
    pub decoded_frames: u64,
    pub compressed_frames: u64,
    pub decompressed_frames: u64,
    pub total_uncompressed_bytes: u64,
    pub total_compressed_bytes: u64,
}

impl CodecStats {
    /// Create new empty stats
    pub fn new() -> Self {
        Self::default()
    }

    /// Calculate compression ratio
    pub fn compression_ratio(&self) -> f64 {
        if self.total_uncompressed_bytes == 0 {
            0.0
        } else {
            self.total_compressed_bytes as f64 / self.total_uncompressed_bytes as f64
        }
    }

    /// Record an encoded frame
    pub fn record_encode(&mut self, uncompressed_size: u64, compressed_size: u64) {
        self.encoded_frames += 1;
        self.total_uncompressed_bytes += uncompressed_size;
        if compressed_size < uncompressed_size {
            self.compressed_frames += 1;
            self.total_compressed_bytes += compressed_size;
        } else {
            self.total_compressed_bytes += uncompressed_size;
        }
    }

    /// Record a decoded frame
    pub fn record_decode(&mut self, was_compressed: bool) {
        self.decoded_frames += 1;
        if was_compressed {
            self.decompressed_frames += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_codec_creation() {
        let codec = MessageCodec::new(1024 * 1024, 1024);
        assert_eq!(codec.max_frame_size(), 1024 * 1024);
        assert_eq!(codec.compression_threshold(), 1024);
        assert!(codec.is_compression_enabled());
    }

    #[test]
    fn test_encode_decode_round_trip() {
        let codec = MessageCodec::new(1024 * 1024, 1024);

        let container = crate::protocol::MessageContainer {
            container_id: 1,
            server_timestamp: 0,
            client_timestamp: 0,
            messages: vec![],
            message_count: 0,
            auth_key_hash: vec![],
            seq_no: 0,
            encrypted: false,
            compressed: false,
            compression_type: 0,
            uncompressed_size: 0,
        };

        let encoded = codec.encode_container(&container).expect("should encode");
        let decoded = codec.decode_container(&encoded).expect("should decode");

        assert_eq!(decoded.container_id, container.container_id);
    }

    #[test]
    fn test_compression() {
        let codec = MessageCodec::new(1024 * 1024, 100);

        // 创建一些大的数据
        let data = vec![0u8; 500];
        let compressed = codec.compress_data(&data).expect("should compress");

        // 压缩后应该小于原始大小
        assert!(compressed.len() < data.len());
    }

    #[test]
    fn test_deflate_compression_round_trip() {
        let codec = MessageCodec::new(1024 * 1024, 100);

        let data = vec![1u8; 4096];
        let compressed = codec
            .compress_data_with_algorithm(&data, CompressionAlgorithm::Deflate)
            .expect("should compress with deflate");
        assert!(compressed.len() < data.len());

        let decompressed = codec
            .decompress_data_with_algorithm(&compressed, CompressionAlgorithm::Deflate)
            .expect("should decompress with deflate");
        assert_eq!(decompressed, data);
    }

    #[test]
    fn test_calculate_hash() {
        let codec = MessageCodec::new(1024 * 1024, 1024);

        let data = b"test data";
        let hash1 = codec.calculate_hash(data);
        let hash2 = codec.calculate_hash(data);

        // 相同数据应该产生相同的哈希
        assert_eq!(hash1, hash2);

        // 不同数据应该产生不同的哈希
        let hash3 = codec.calculate_hash(b"different data");
        assert_ne!(hash1, hash3);
    }

    #[test]
    fn test_verify_integrity() {
        let codec = MessageCodec::new(1024 * 1024, 1024);

        let data = b"test data";
        let hash = codec.calculate_hash(data);

        // 验证正确的哈希
        assert!(codec.verify_integrity(data, &hash));

        // 验证错误的哈希
        let wrong_hash = codec.calculate_hash(b"wrong data");
        assert!(!codec.verify_integrity(data, &wrong_hash));
    }

    #[test]
    fn test_frame_too_large() {
        let codec = MessageCodec::new(100, 10); // 非常小的max_frame_size

        // 创建包含大量消息的容器
        let large_message = crate::protocol::Message {
            message_id: 1,
            session_id: 1,
            constructor_id: 100,
            timestamp: 0,
            device_id: 0,
            payload: None,
        };

        let container = crate::protocol::MessageContainer {
            container_id: 1,
            server_timestamp: 0,
            client_timestamp: 0,
            messages: vec![large_message; 100],
            message_count: 100,
            auth_key_hash: vec![],
            seq_no: 0,
            encrypted: false,
            compressed: false,
            compression_type: 0,
            uncompressed_size: 0,
        };

        let result = codec.encode_container(&container);
        assert!(result.is_err());
    }

    #[test]
    fn test_compression_disabled() {
        let mut codec = MessageCodec::new(1024 * 1024, 100);
        codec.set_compression_enabled(false);

        let container = crate::protocol::MessageContainer {
            container_id: 1,
            server_timestamp: 0,
            client_timestamp: 0,
            messages: vec![],
            message_count: 0,
            auth_key_hash: vec![],
            seq_no: 0,
            encrypted: false,
            compressed: false,
            compression_type: 0,
            uncompressed_size: 0,
        };

        let encoded = codec.encode_container(&container).expect("should encode");
        // 当禁用压缩时，应该返回未压缩的数据
        assert_eq!(encoded, container.encode_to_vec());
    }

    #[test]
    fn test_codec_stats() {
        let mut stats = CodecStats::new();

        stats.record_encode(1000, 500);
        assert_eq!(stats.encoded_frames, 1);
        assert_eq!(stats.compressed_frames, 1);
        assert_eq!(stats.total_uncompressed_bytes, 1000);
        assert_eq!(stats.total_compressed_bytes, 500);

        stats.record_decode(true);
        assert_eq!(stats.decoded_frames, 1);
        assert_eq!(stats.decompressed_frames, 1);

        assert!(stats.compression_ratio() < 1.0);
    }
}

// ============================================================================
// Property-Based Tests for Codec Round-Trip
// ============================================================================

#[cfg(test)]
mod property_tests {
    use super::*;
    use crate::protocol::{Message, MessageContainer};
    use proptest::prelude::*;

    /// Strategy for generating valid MessageContainer
    fn arb_message_container() -> impl Strategy<Value = MessageContainer> {
        (
            any::<i64>(),                                // container_id
            any::<i64>(),                                // server_timestamp
            any::<i64>(),                                // client_timestamp
            prop::collection::vec(arb_message(), 0..10), // messages
            any::<i64>(),                                // seq_no (i64)
            prop::collection::vec(any::<u8>(), 0..64),   // auth_key_hash
        )
            .prop_map(
                |(
                    container_id,
                    server_timestamp,
                    client_timestamp,
                    messages,
                    seq_no,
                    auth_key_hash,
                )| {
                    MessageContainer {
                        container_id,
                        server_timestamp,
                        client_timestamp,
                        message_count: messages.len() as i32,
                        messages,
                        seq_no,
                        auth_key_hash,
                        encrypted: false,
                        compressed: false,
                        compression_type: 0,
                        uncompressed_size: 0,
                    }
                },
            )
    }

    /// Strategy for generating valid Message
    fn arb_message() -> impl Strategy<Value = Message> {
        (
            any::<i64>(), // message_id
            any::<i64>(), // session_id
            any::<i32>(), // constructor_id
            any::<i64>(), // timestamp
            any::<i64>(), // device_id
        )
            .prop_map(
                |(message_id, session_id, constructor_id, timestamp, device_id)| Message {
                    message_id,
                    session_id,
                    constructor_id,
                    timestamp,
                    device_id,
                    payload: None,
                },
            )
    }

    proptest! {
        /// **Feature: role-based-refactoring, Property 2: 编解码往返一致性**
        /// **Validates: Requirements 4.1, 4.6**
        ///
        /// For any valid MessageContainer, encoding then decoding should produce
        /// an equivalent container object.
        #[test]
        fn prop_codec_round_trip_consistency(container in arb_message_container()) {
            // Use a large max_frame_size to avoid FrameTooLarge errors
            let codec = MessageCodec::new(10 * 1024 * 1024, 1024);

            // Encode the container
            let encoded = codec.encode_container(&container)?;

            // Decode the container
            let decoded = codec.decode_container(&encoded)?;

            // Verify all fields match
            prop_assert_eq!(container.container_id, decoded.container_id);
            prop_assert_eq!(container.server_timestamp, decoded.server_timestamp);
            prop_assert_eq!(container.client_timestamp, decoded.client_timestamp);
            prop_assert_eq!(container.message_count, decoded.message_count);
            prop_assert_eq!(container.seq_no, decoded.seq_no);
            prop_assert_eq!(container.auth_key_hash, decoded.auth_key_hash);
            prop_assert_eq!(container.encrypted, decoded.encrypted);
            prop_assert_eq!(container.compressed, decoded.compressed);
            prop_assert_eq!(container.compression_type, decoded.compression_type);
            prop_assert_eq!(container.uncompressed_size, decoded.uncompressed_size);

            // Verify messages match
            prop_assert_eq!(container.messages.len(), decoded.messages.len());
            for (orig, dec) in container.messages.iter().zip(decoded.messages.iter()) {
                prop_assert_eq!(orig.message_id, dec.message_id);
                prop_assert_eq!(orig.session_id, dec.session_id);
                prop_assert_eq!(orig.constructor_id, dec.constructor_id);
                prop_assert_eq!(orig.timestamp, dec.timestamp);
            }
        }

    }
}
