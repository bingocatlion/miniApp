//! 客户端模块
//!
//! 提供IM协议客户端所需的所有功能，包括：
//! - 设备认证
//! - 消息加解密
//! - 会话密钥管理
//! - Update处理
//! - RPC客户端
//! - 客户端存储

#[cfg(feature = "client")]
pub mod storage;

#[cfg(feature = "client")]
pub mod update;

#[cfg(feature = "client")]
pub mod rpc;

#[cfg(feature = "client")]
pub mod message_id;

#[cfg(feature = "client")]
pub mod connection_state;

#[cfg(feature = "client")]
pub mod callback;

#[cfg(feature = "client")]
pub mod message_client;

#[cfg(feature = "client")]
pub mod uk_handlers;

// 重新导出主要类型
#[cfg(feature = "client")]
pub use storage::{ClientStorage, DeviceInfo, DeviceRecord, InMemoryClientStorage, SessionKey};

#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
pub use storage::RedbClientStorage;

#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
pub use storage::IndexedDbClientStorage;

#[cfg(all(feature = "client-storage-sqlite", not(target_arch = "wasm32")))]
pub use storage::SqliteClientStorage;

#[cfg(all(feature = "client-storage-sqlite-wasm", target_arch = "wasm32"))]
pub use storage::SqliteWasmClientStorage;

#[cfg(feature = "client")]
pub use update::{handlers, InMemoryStateManager, StateManager, UpdateHandler, UpdateProcessor};

#[cfg(feature = "client")]
pub use rpc::{RpcClient, RpcHandler};

#[cfg(feature = "client")]
pub use message_id::ClientMessageIdGenerator;

#[cfg(feature = "client")]
pub use connection_state::{ConnectionState, ConnectionStateHandler};

#[cfg(feature = "client")]
pub use callback::{CallbackWrapper, ResponseCallback};

#[cfg(feature = "client")]
pub use message_client::{
    random_static_key, AuthenticatedSession, ClientConfig, EnvelopePushHandler, MessageClient,
    StreamResponses, WakeupHandler, WireClientConfig,
};

#[cfg(feature = "client")]
pub use uk_handlers::{register_all_uk_methods, register_missing_uk_methods};
