//! # IM Protocol Library
//!
//! A comprehensive instant messaging protocol library built on Rust with prost,
//! based on a request/update RPC model with Uk protocol framing. This library provides both
//! client and server components for building secure, end-to-end encrypted messaging
//! systems.
//!
//! ## Features
//!
//! - **wire2 transport security** (ADR-0019): Noise_XK_25519_ChaChaPoly_SHA256 handshake, AEAD records,
//!   rekey, header-first frame limits; the retired MCAV/ECDH/AES-IGE layer is rejected on the wire
//! - **Cross-Platform**: Supports both Native (TCP) and WASM (WebSocket) platforms
//! - **Message Client**: Unified client with automatic reconnection and heartbeat
//! - **Message Server**: Scalable server with device registry and broadcasting
//! - **RPC System**: Type-safe request/response handling with callbacks
//! - **Update System**: Real-time server-to-client update delivery
//! - **Storage Abstraction**: Pluggable storage backends (Redb, IndexedDB, PostgreSQL)
//! - **Connection Abstraction**: Support for TCP, WebSocket, and custom transports
//!
//! ## Quick Start
//!
//! ### Client Example
//!
//! (Compiled only with the `client` feature; the server key is pinned through `ClientConfig.wire`.)
#![cfg_attr(
    feature = "client",
    doc = r##"
```rust,no_run
use mp_im_protocol::{
    client::{ClientConfig, InMemoryClientStorage, InMemoryStateManager, MessageClient, WireClientConfig},
    transport::Connection,
    wire2::PinnedServerKey,
};
use std::sync::Arc;

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let storage = Arc::new(InMemoryClientStorage::new());
let state_manager = Arc::new(InMemoryStateManager::new());
# struct MyConnection;
# #[async_trait::async_trait]
# impl Connection for MyConnection {
#     async fn send(&mut self, _data: &[u8]) -> mp_im_protocol::ProtocolResult<()> { Ok(()) }
#     async fn receive(&mut self) -> mp_im_protocol::ProtocolResult<Vec<u8>> { Ok(vec![]) }
#     async fn close(&mut self) -> mp_im_protocol::ProtocolResult<()> { Ok(()) }
#     fn is_connected(&self) -> bool { true }
#     fn connection_id(&self) -> String { "test".to_string() }
#     fn remote_addr(&self) -> Option<String> { None }
# }
// server key from the signed key-set (or trusted SDK configuration); never from the environment
let mut wire = WireClientConfig::new(PinnedServerKey::from_public([9u8; 32]), "app_example");
wire.access_token = Some("<access token, sent only in msg3>".to_string());
let config = ClientConfig { wire: Some(wire), ..ClientConfig::default() };
let client = MessageClient::new(MyConnection, storage, state_manager, config);
client.start().await?; // Noise XK handshake, then SESSION(AUTHENTICATED)
let request_id = client.send_request(100, vec![1, 2, 3], None).await?;
println!("Sent request with ID: {}", request_id);
# Ok(())
# }
```
"##
)]
//!
//! ### Server Example
//!
//! ```ignore
//! use mp_im_protocol::server::{MessageServer, ServerConfig, InMemoryServerStorage};
//! use std::sync::Arc;
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! // Create storage
//! let storage = Arc::new(InMemoryServerStorage::new());
//!
//! // Create and configure server
//! let config = ServerConfig {
//!     max_devices_per_user: Some(5),
//!     session_key_ttl: mp_im_protocol::time::Duration::from_secs(3600),
//! };
//! let mut server = MessageServer::new(storage, config);
//!
//! // Initialize platform-specific functionality
//! server.initialize_platform().await?;
//!
//! // Register RPC handlers
//! // server.rpc_server_mut().register_handler(Box::new(MyRpcHandler));
//!
//! // Handle client connections
//! // server.handle_connection(&mut connection).await?;
//! # Ok(())
//! # }
//! ```
//!
//! ## Architecture Overview
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────────┐
//! │                         Application Layer                        │
//! │  (Your messaging app using MessageClient/MessageServer)         │
//! └────────────────────────┬────────────────────────────────────────┘
//!                          │
//!          ┌───────────────┴───────────────┐
//!          │                               │
//! ┌────────▼────────┐            ┌────────▼────────┐
//! │  MessageClient  │            │  MessageServer  │
//! │  - Handshake    │            │  - Handshake    │
//! │  - Encryption   │◄──────────►│  - Encryption   │
//! │  - RPC Client   │   E2EE     │  - RPC Server   │
//! │  - Updates      │  Messages  │  - Broadcasting │
//! │  - Reconnect    │            │  - Registry     │
//! └────────┬────────┘            └────────┬────────┘
//!          │                               │
//!          │  ┌─────────────────────────┐  │
//!          └──►  Connection Trait       ◄──┘
//!             │  (Transport Abstraction)│
//!             └────────┬────────────────┘
//!                      │
//!          ┌───────────┴───────────┐
//!          │                       │
//!     ┌────▼────┐            ┌────▼────────┐
//!     │   TCP   │            │  WebSocket  │
//!     └─────────┘            └─────────────┘
//! ```
//!
//! ## Platform Support
//!
//! | Platform | Client | Server | Storage | Transport |
//! |----------|--------|--------|---------|-----------|
//! | Native   | ✅     | ✅     | Redb, PostgreSQL | TCP, WebSocket |
//! | WASM     | ✅     | ❌     | IndexedDB | WebSocket |
//!
//! ## Thread Safety
//!
//! All public APIs are thread-safe and can be shared across multiple threads using `Arc<T>`.
//! The library uses efficient read-write locks and atomic operations internally.
//!
//! ## Error Handling
//!
//! The library uses a comprehensive error system with the [`ProtocolError`] enum that covers:
//! - Network connection errors
//! - Encryption/decryption failures
//! - Protocol violations
//! - Storage errors
//! - Authentication failures
//!
//! ## Security Considerations
//!
//! - Every connection runs a full Noise XK handshake against a pinned server static key (key_id, signed key-set)
//! - Records are ChaCha20-Poly1305 with implicit nonces: replay/reorder/tamper are fatal, nonces stop at 2^48
//! - Rekey every 2^20 records / 1 GiB / 60 min; no 0-RTT; credentials only in forward-secret msg3 or records
//! - No per-device traffic keys are stored anywhere

// ========== 共享模块（始终可用）==========

// Protocol模块（由build.rs生成）
// prost-generated wire oneofs; boxing variants would change the generated public API.
#[allow(clippy::large_enum_variant)]
pub mod protocol {
    include!(concat!(env!("OUT_DIR"), "/im.protocol.rs"));

    impl UkUpdate {
        /// Identifies read receipts with canonical coordinates that require negotiated v2 sync.
        pub fn is_canonical_read_receipt(&self) -> bool {
            match self.kind.as_ref() {
                Some(uk_update::Kind::UpdateReadHistoryInbox(read)) => read.conversation.is_some(),
                Some(uk_update::Kind::UpdateReadHistoryOutbox(read)) => read.conversation.is_some(),
                _ => false,
            }
        }
    }
}

/// Full generated protobuf descriptors, including source positions and comments.
#[cfg(feature = "descriptor-set")]
pub const PROTOCOL_DESCRIPTOR_SET: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/im-protocol-descriptor.bin"));

/// Generated protobuf descriptors for ProtoJSON reflection without source positions or comments.
#[cfg(feature = "descriptor-set")]
pub const PROTOCOL_REFLECTION_DESCRIPTOR_SET: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/im-protocol-reflection.bin"));

/// Protobuf descriptors used for native and browser message history.
#[cfg(feature = "descriptor-set")]
pub const PROTOCOL_HISTORY_DESCRIPTOR_SET: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/im-history-reflection.bin"));

// 核心共享模块
pub mod attachment_media;
pub mod codec;
pub mod constants;
pub mod error;
pub mod file_transfer_methods;
pub mod lock;
pub mod message;
pub mod performance;
pub mod platform;
pub mod rpc_context;
pub mod time;
pub mod transport;
pub mod wire2;

// ========== 客户端模块 ==========
#[cfg(feature = "client")]
pub mod client;

// ========== 服务器模块 ==========
#[cfg(feature = "server")]
pub mod server;

// ========== 旧模块（向后兼容，已废弃）==========
#[deprecated(
    since = "0.2.0",
    note = "请使用 `server::MessageContainerManager` 代替"
)]
pub mod container;

// ========== 共享模块导出 ==========
pub use codec::{CodecStats, MessageCodec};
pub use constants::{api, heartbeat, update};
pub use error::{ProtocolError, ProtocolResult};
pub use file_transfer_methods::is_file_transfer_rpc_method_id;
pub use message::{update_ids, MessageBuilder, UpdateBuilder};
pub use rpc_context::{RpcContext, RpcContextBuilder};

// 网络传输协议导出 (wire2: Noise XK + AEAD records; MCAV v1 is rejected)
pub use wire2::{WireError, WireReason};

// 平台特定工具导出
pub use platform::{
    get_platform_info, get_platform_timestamp, get_recommended_connection_type,
    initialize_platform, supports_server, supports_tcp, PlatformInfo, PlatformType,
};

// 性能分析和优化工具导出
#[cfg(all(not(target_arch = "wasm32"), feature = "server"))]
pub use performance::{
    global_metrics, global_profiler, BroadcastBenchmarkResult, EncryptionBenchmarkResult,
    ErrorType, HandshakeBenchmarkResult, MemoryBenchmarkResult, MetricsSnapshot,
    PerformanceBenchmarks, PerformanceMetrics, PerformanceProfiler, RegistryBenchmarkResult,
};

#[cfg(all(not(target_arch = "wasm32"), not(feature = "server")))]
pub use performance::{
    global_metrics, global_profiler, EncryptionBenchmarkResult, ErrorType,
    HandshakeBenchmarkResult, MetricsSnapshot, PerformanceBenchmarks, PerformanceMetrics,
    PerformanceProfiler,
};

#[cfg(target_arch = "wasm32")]
pub use performance::{
    global_metrics, global_profiler, BroadcastBenchmarkResult, ErrorType, MetricsSnapshot,
    PerformanceBenchmarks, PerformanceMetrics, PerformanceProfiler,
};

// ========== 客户端模块导出 ==========
#[cfg(feature = "client")]
pub use client::{
    ClientStorage, DeviceInfo, DeviceRecord as ClientDeviceRecord, InMemoryClientStorage,
    RpcClient, RpcHandler as ClientRpcHandler, SessionKey, StateManager, UpdateHandler,
    UpdateProcessor,
};

// 客户端存储后端导出
#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
pub use client::RedbClientStorage;

#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
pub use client::IndexedDbClientStorage;

#[cfg(all(feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
pub use client::SqliteClientStorage;

#[cfg(all(feature = "client-storage-sqlite-wasm", target_arch = "wasm32"))]
pub use client::SqliteWasmClientStorage;

// ========== 服务器模块导出 ==========
#[cfg(feature = "server")]
pub use server::{
    ContainerStats, DeviceContext, DeviceRecord as ServerDeviceRecord, DeviceRegistry,
    InMemoryServerStorage, MessageContainerManager, RandomRecord, RpcHandler as ServerRpcHandler,
    RpcServer, ServerStorage, StorageStats,
};

// 服务器存储后端导出

#[cfg(feature = "server-storage-postgres")]
pub use server::PostgresServerStorage;

// ========== 向后兼容的re-export（已废弃）==========

// 旧的容器管理器导出
#[deprecated(
    since = "0.2.0",
    note = "请使用 `server::MessageContainerManager` 代替"
)]
#[cfg(feature = "server")]
pub use server::MessageContainerManager as OldMessageContainerManager;

#[deprecated(since = "0.2.0", note = "请使用 `server::ContainerStats` 代替")]
#[cfg(feature = "server")]
pub use server::ContainerStats as OldContainerStats;

#[deprecated(since = "0.2.0", note = "请使用 `client::UpdateProcessor` 代替")]
#[cfg(feature = "client")]
pub use client::UpdateProcessor as OldUpdateProcessor;

#[deprecated(since = "0.2.0", note = "请使用 `client::StateManager` 代替")]
#[cfg(feature = "client")]
pub use client::StateManager as OldStateManager;

#[deprecated(since = "0.2.0", note = "请使用 `client::RpcClient` 代替")]
#[cfg(feature = "client")]
pub use client::RpcClient as OldRpcClient;

#[deprecated(since = "0.2.0", note = "请使用 `client::ClientStorage` 代替")]
#[cfg(feature = "client")]
pub trait DeviceStorage: client::ClientStorage {}

#[allow(deprecated)]
#[cfg(feature = "client")]
impl<T: client::ClientStorage + ?Sized> DeviceStorage for T {}

/// 旧设备存储模块路径兼容桥接。
#[deprecated(since = "0.2.0", note = "请使用 `client::storage` 模块代替")]
#[cfg(feature = "client")]
pub mod device_storage {
    pub use crate::client::{
        DeviceInfo, DeviceRecord, InMemoryClientStorage as InMemoryDeviceStorage, SessionKey,
    };
}

#[deprecated(since = "0.2.0", note = "请使用 `server::DeviceRecord` 代替")]
#[cfg(feature = "server")]
pub use server::DeviceRecord as OldDeviceRecord;

#[deprecated(since = "0.2.0", note = "请使用 `server::RandomRecord` 代替")]
#[cfg(feature = "server")]
pub use server::RandomRecord as OldRandomRecord;

/// 协议库版本
pub const PROTOCOL_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 协议库名称
pub const PROTOCOL_NAME: &str = "IM-Protocol";

// ========== 平台特定类型别名 ==========

/// 默认客户端存储实现（平台特定）
///
/// - WASM平台: IndexedDbClientStorage (使用 IndexedDB API)
/// - Native平台: RedbClientStorage (使用 Redb 嵌入式数据库)
///
/// # 使用示例
///
/// ```rust
/// #[cfg(target_arch = "wasm32")]
/// use mp_im_protocol::DefaultClientStorage;
///
/// #[cfg(not(target_arch = "wasm32"))]
/// use mp_im_protocol::DefaultClientStorage;
///
/// // 在任何平台上都可以使用相同的代码
/// let storage = DefaultClientStorage::new().await?;
/// ```
#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
pub type DefaultClientStorage = client::IndexedDbClientStorage;

#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
pub type DefaultClientStorage = client::RedbClientStorage;

/// 推荐的连接类型（平台特定）
///
/// 这些类型别名提供了平台特定的连接建议：
/// - WASM平台: 推荐使用 WebSocket 连接
/// - Native平台: 推荐使用 TCP 连接
///
/// 注意：实际的连接实现在 examples/ 目录中提供，
/// 应用程序需要根据需要选择合适的连接实现。
///
/// # 使用示例
///
/// ```ignore
/// // 参考 examples/websocket_connection.rs (WASM)
/// // 参考 examples/tcp_connection.rs (Native)
/// use mp_im_protocol::transport::Connection;
///
/// // 使用具体的连接实现
/// #[cfg(target_arch = "wasm32")]
/// type RecommendedConnection = WebSocketConnection;
///
/// #[cfg(not(target_arch = "wasm32"))]
/// type RecommendedConnection = TcpConnection;
/// ```
pub use transport::Connection as DefaultConnection;

// 注意: 由于协议文件重构为三层架构，集成测试需要相应更新
// 临时禁用这些测试，稍后将创建新的测试
/*
#[cfg(test)]
mod integration_tests {
    use super::*;
    use std::sync::Arc;
    use crate::time::Duration;

    #[test]
    fn test_full_message_flow() {
        // 1. 创建消息容器管理器
        let mut container_manager = MessageContainerManager::new(5, 1000);

        // 2. 创建Update处理器
        let state_manager = Arc::new(InMemoryStateManager::new());
        let mut update_processor = UpdateProcessor::new(state_manager.clone());

        // 3. 创建RPC客户端
        let mut rpc_client = RpcClient::new(Duration::from_secs(30));
        rpc_client.register_method(Box::new(rpc::GetUserInfoHandler));

        // 4. 创建消息
        let update = UpdateBuilder::new(1, 100, 1)
            .build_new_message(
                1001,
                PeerFactory::user(1),
                PeerFactory::user(2),
                "Hello, World!".to_string(),
            )
            .expect("should build update");

        // 5. 添加到容器
        container_manager.add_update(update);

        // 6. 刷新容器
        let container = container_manager.flush().expect("should flush");
        assert_eq!(container.message_count, 1);

        // 7. 编码和解码
        let codec = MessageCodec::new(1024 * 1024, 1024);
        let encoded = codec.encode_container(&container).expect("should encode");
        let decoded = codec.decode_container(&encoded).expect("should decode");
        assert_eq!(decoded.container_id, container.container_id);
    }

    #[test]
    fn test_protocol_version() {
        assert!(!PROTOCOL_VERSION.is_empty());
        assert_eq!(PROTOCOL_NAME, "IM-Protocol");
    }

    #[test]
    fn test_concurrent_container_processing() {
        use std::sync::Arc;
        use std::sync::Mutex;

        let manager = Arc::new(Mutex::new(MessageContainerManager::new(10, 1000)));

        // 在多个线程中并行添加更新
        let handles: Vec<_> = (0..3)
            .map(|thread_id| {
                let manager_clone = Arc::clone(&manager);
                std::thread::spawn(move || {
                    for i in 0..5 {
                        let update = UpdateBuilder::new(
                            thread_id * 5 + i + 1,
                            100 + (thread_id * 5 + i),
                            1,
                        )
                        .build_new_message(
                            1000 + (thread_id * 5 + i),
                            PeerFactory::user(thread_id as i64 + 1),
                            PeerFactory::user(2),
                            format!("Message from thread {}", thread_id),
                        )
                        .expect("should build update");

                        let mut mgr = manager_clone.lock().expect("should lock");
                        mgr.add_update(update);
                    }
                })
            })
            .collect();

        // 等待所有线程完成
        for handle in handles {
            handle.join().expect("should join");
        }
    }

    #[test]
    fn test_rpc_request_handling() {
        let mut client = RpcClient::new(Duration::from_secs(30));
        client.register_method(Box::new(rpc::SendMessageHandler));

        let request = client
            .create_request(1002, vec![1, 2, 3, 4, 5, 6, 7, 8])
            .expect("should create request");

        let result = client
            .handle_request(&request)
            .expect("should handle request");

        assert_eq!(result.request_id, request.request_id);
    }

    #[test]
    fn test_codec_with_large_data() {
        let codec = MessageCodec::new(10 * 1024 * 1024, 1024);

        let mut container = protocol::MessageContainer {
            container_id: 1,
            server_timestamp: 0,
            client_timestamp: 0,
            messages: vec![],
            message_count: 0,
            auth_key_hash: vec![],
            seq_no: 0,
            compressed: false,
            compression_type: 0,
            uncompressed_size: 0,
        };

        // 添加多个消息
        for i in 0..100 {
            let msg = protocol::Message {
                message_id: i,
                session_id: 1,
                constructor_id: 100,
                timestamp: 0,
                payload: None,
            };
            container.messages.push(msg);
        }

        let encoded = codec.encode_container(&container).expect("should encode");
        let decoded = codec.decode_container(&encoded).expect("should decode");

        assert_eq!(container.messages.len(), decoded.messages.len());
    }

    #[test]
    fn test_update_processor_with_multiple_updates() {
        let state_manager = Arc::new(InMemoryStateManager::new());
        let mut processor = UpdateProcessor::new(state_manager);

        // 注册处理器
        processor.register_handler(Box::new(update::DefaultNewMessageHandler));
        processor.register_handler(Box::new(update::MessageAckHandler));

        // 创建多个更新
        let mut updates = Vec::new();
        for i in 0..10 {
            let update = UpdateBuilder::new(i + 1, 100 + i, 1)
                .build_new_message(
                    1000 + i,
                    PeerFactory::user(1),
                    PeerFactory::user(2),
                    format!("Message {}", i),
                )
                .expect("should build update");
            updates.push(update);
        }

        // 处理所有更新
        processor
            .process_updates(updates)
            .expect("should process updates");

        let stats = processor.stats();
        assert_eq!(stats.last_update_id, 10);
    }
}
*/
