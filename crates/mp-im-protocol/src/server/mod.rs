//! 服务器模块
//!
//! 提供服务器端专用功能，包括：
//! - 设备认证（ServerDeviceAuthenticator）
//! - 消息容器管理（MessageContainerManager）
//! - RPC处理器（RpcServer）
//! - 服务器存储（ServerStorage trait及实现）
//! - 握手缓存（HandshakeCache）

// 条件编译：仅在启用server特性时可用
#[cfg(feature = "server")]
pub mod connection_role;

#[cfg(feature = "server")]
pub mod container;

#[cfg(feature = "server")]
pub mod rpc;

#[cfg(feature = "server")]
pub mod storage;

#[cfg(feature = "server")]
pub mod key_manager;

#[cfg(feature = "server")]
pub mod message_id;

#[cfg(feature = "server")]
mod node_identity;

#[cfg(feature = "server")]
pub use node_identity::configured_cluster_node_label;

#[cfg(feature = "server")]
pub mod device_registry;

#[cfg(feature = "server")]
pub mod user_registry;

#[cfg(feature = "server")]
pub mod online_registry;

#[cfg(feature = "server")]
pub mod auth_checker;

#[cfg(feature = "server")]
pub mod message_server;

#[cfg(feature = "server")]
pub mod session_auth;

#[cfg(feature = "server")]
pub mod stream_rpc;

#[cfg(feature = "server")]
pub mod uk_handlers;

// 重新导出主要类型
#[cfg(feature = "server")]
pub use connection_role::ConnectionRole;

#[cfg(feature = "server")]
pub use container::{ContainerStats, MessageContainerManager};

#[cfg(feature = "server")]
pub use rpc::{LoginHandler, RpcHandler, RpcServer, SimpleLoginHandler};

#[cfg(feature = "server")]
pub use session_auth::{AuthenticatedIdentity, SessionAuthenticator, Wire2SessionAuth};

#[cfg(feature = "server")]
pub use stream_rpc::{RpcItemStream, StreamRpcHandler};

#[cfg(feature = "server")]
pub use storage::{DeviceRecord, InMemoryServerStorage, RandomRecord, ServerStorage, StorageStats};

#[cfg(feature = "server")]
pub use key_manager::ServerKeyManager;

#[cfg(feature = "server")]
pub use message_id::ServerMessageIdGenerator;

#[cfg(feature = "server")]
pub use device_registry::{DeviceContext, DeviceRegistry, SecureSink, SharedConnection};

#[cfg(feature = "server")]
pub use user_registry::UserRegistry;

#[cfg(feature = "server")]
pub use online_registry::{ConnectionContext, OnlineDeviceRegistry, OnlineRegistryConfig};

#[cfg(feature = "server")]
pub use auth_checker::{AuthChecker, DefaultAuthChecker};

#[cfg(feature = "server")]
pub use message_server::{MessageServer, ServerConfig, WIRE2_SESSION_ID};

#[cfg(feature = "server")]
pub use uk_handlers::{register_all_uk_handlers, register_missing_uk_handlers};

// 条件导出 Redb 存储实现

// 条件导出 PostgreSQL 存储实现
#[cfg(all(feature = "server-storage-postgres", feature = "server"))]
pub use storage::PostgresServerStorage;
