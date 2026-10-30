//! Split admin API module assembled from domain files.

include!("common.rs");
// IM 运营视图（backend-copy-plan §2.2 gate im）；admin_users 的全部处理器经 IntegratedMessagingService
// 取仓储，P0 随 im 门控
#[cfg(feature = "im")]
include!("admin_users.rs");
#[cfg(feature = "im")]
include!("admin_chats.rs");
#[cfg(feature = "im")]
include!("admin_messages.rs");
#[cfg(feature = "im")]
include!("admin_reports.rs");
#[cfg(feature = "im")]
include!("admin_moderation.rs");
#[cfg(feature = "im")]
include!("admin_protocol.rs");
#[cfg(feature = "diesel-backend")]
include!("admin_analytics.rs");
#[cfg(not(feature = "diesel-backend"))]
include!("admin_analytics_stub.rs");
include!("admin_operations.rs");
