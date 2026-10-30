//! RPC 网关模块
//!
//! 实现 `method_id → schema 注册 → TL 参数解码 → 权限校验 → 频控 → 审计日志 → 业务服务`
//! 的完整网关层。设计文档 §14, §17。

pub mod audit;
pub mod method_descriptor;
pub mod method_registry;
pub mod rate_limiter;

pub use audit::GatewayAuditLogger;
#[allow(unused_imports)]
pub use method_registry::MethodRegistry;
pub use rate_limiter::RateLimiter;
