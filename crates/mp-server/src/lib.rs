#![doc = include_str!("../../../docs/server/README.md")]

//! Backend 库导出
//!
//! 将主要模块导出供外部测试使用

// 直接转发协议定义，供测试和外部调用统一通过 mp_server::protocol 访问。
#[cfg(feature = "im")]
pub use im_protocol::protocol;

// 数据库模块 (SQL 后端)
#[cfg(feature = "diesel-backend")]
pub mod db;

#[cfg(feature = "diesel-backend")]
mod db_types;
#[cfg(feature = "diesel-backend")]
pub mod schema;
// ab_im 表（feature `im`，由 schema.rs 重新导出）
#[cfg(feature = "im")]
pub mod schema_im;
#[cfg(test)]
mod test_support;

// 数据模型模块
pub mod models;

// 仓储模块
pub mod repository;

// API 和服务
pub mod api;
pub mod errors;
pub mod middleware;
// 请求级上下文（request_id），供无 HttpRequest 的代码读取
pub mod request_context;
// 分页提取器（页码 / 游标）
pub mod pagination;
// 乐观并发 revision 校验（3901）
pub mod revision;
// 七个 API 面与 AppState（mp-server.md §5–6）
pub mod services;
pub mod shutdown;
/// Startup dependency policy (f2 task 13.1).
pub mod startup;
pub mod surfaces;
// 构建 / 契约版本与 SDK 版本门（1006）
pub mod version;
// 健康与就绪探针（f2 任务 5.14）
pub mod health;
// 幂等写（f2 第 9 组）
/// Durable tenant-scoped async jobs (f2 task 11.3).
#[cfg(feature = "diesel-backend")]
pub mod async_job;
#[cfg(feature = "diesel-backend")]
pub mod audit_archive;
#[cfg(feature = "diesel-backend")]
pub mod host_key_expirer;
pub mod idempotency;
#[cfg(feature = "diesel-backend")]
pub mod mail_sender;
#[cfg(feature = "diesel-backend")]
pub mod oauth_revocation;
/// Tenant-scoped transactional outbox writing (f2 task 11.1).
#[cfg(feature = "diesel-backend")]
pub mod outbox;
/// PostgreSQL partition maintenance (f2 task 11.4).
#[cfg(feature = "diesel-backend")]
pub mod partition_maintainer;
/// Bounded TTL cleanup for shared platform data (f2 task 11.5).
#[cfg(feature = "diesel-backend")]
pub mod ttl_cleaner;
#[cfg(feature = "diesel-backend")]
pub mod upload_session_reaper;
// worker 框架：PG 租约、心跳、栅栏、有界批（f2 第 10 组）
#[cfg(feature = "diesel-backend")]
pub mod worker;

// 安全模块
pub mod security;

// 消息模块（feature `im`，backend-copy-plan §2.1）
#[cfg(feature = "im")]
pub mod messaging;
#[cfg(feature = "im")]
pub mod updates;

// 集群管理（只服务 updates 分片，feature `im`，backend-copy-plan §2.6）
#[cfg(feature = "im")]
pub use mp_im::cluster;

// 启动迁移断言（mp-server.md §3 第 6 步）
#[cfg(feature = "diesel-backend")]
pub mod migration_gate;

// 配置和国际化
pub mod config;
// MP_ROLE 解析（services/mp-server.md §4）
pub mod i18n;
pub mod roles;

// 监控和审计
pub mod audit;
pub mod monitoring;
pub mod observability;

// 分析模块
pub mod analytics;

// P2P 辅助服务（归入 feature `im`，ADR-0001）
#[cfg(feature = "im")]
pub mod p2p;

// CLI 模块
pub mod cli;

// Redis 缓存模块 (可选)
#[cfg(feature = "redis-cache")]
pub mod cache;

// KV 存储模块 (可选)

// 搜索引擎模块 (可选)
pub mod search;
pub mod search_index;

// Basu is built into every server. NATS is selected by the mq-nats feature.
pub mod mq;

// 存储模块
pub mod storage;
