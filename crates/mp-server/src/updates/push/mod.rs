//! 外部推送模块（FCM/APNS）。
//!
//! 当 WebSocket 投递失败（用户离线）时，通过外部推送服务发送通知。
//!
//! ## 架构
//!
//! - [`ExternalPushProvider`] — 外部推送服务抽象 trait
//! - [`FcmProvider`] — Firebase Cloud Messaging 提供者
//! - [`ApnsProvider`] — Apple Push Notification Service 提供者
//! - [`DeviceTokenStore`] — 设备推送 token 存储 trait
//! - [`ExternalPushService`] — 编排推送投递的服务层

pub mod apns;
#[cfg(feature = "diesel-backend")]
pub mod credential_source;
pub use mp_im::push::external_push_failure_store;
pub mod external_push_policy;
pub mod external_push_retry_worker;
pub mod external_push_runtime;
pub mod external_push_token_resolver;
pub mod fcm;
pub mod harmony;
pub(crate) mod plain_dm;
pub mod provider;
pub mod token_store;

pub use apns::ApnsProvider;
pub use external_push_failure_store::{
    ExternalPushEndpointIdentity, ExternalPushFailureRecord, ExternalPushFailureStatus,
    ExternalPushFailureStore, InMemoryExternalPushFailureStore,
};
pub use external_push_policy::PushDeliveryClass;
pub use external_push_retry_worker::{
    ExternalPushRetryMetricsSink, ExternalPushRetryRuntimeConfig, ExternalPushRetryWorker,
    ExternalPushRetryWorkerConfig, ExternalPushRetryWorkerReport,
};
pub use external_push_runtime::{
    build_external_push_providers_from_env, ExternalPushRuntimeHandle, ExternalPushRuntimeParts,
    ExternalPushRuntimeStartResult, ExternalPushRuntimeStartSkipped,
    ExternalPushRuntimeWorkerParts,
};
pub use external_push_token_resolver::{
    test_resolved_device_push_token, DeviceTokenEndpointPushResolver,
    EndpointExternalPushTokenResolver, ExternalPushTokenResolver,
    InMemoryExternalPushTokenResolver, ResolvedDevicePushToken, ResolvedDeviceTokenEndpoint,
    ResolvedExternalPushTarget,
};
pub use fcm::FcmProvider;
pub use provider::{ExternalPushProvider, PushPayload, PushResult, SharedExternalPushProvider};
pub use token_store::{DeviceToken, DeviceTokenStore, InMemoryDeviceTokenStore, PushPlatform};
