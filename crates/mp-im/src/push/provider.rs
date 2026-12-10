//! 外部推送提供者 trait 定义。

use serde::{Deserialize, Serialize};

use super::external_push_policy::{PushDeliveryClass, VisibleMessagePushSummary};
use super::token_targets::ResolvedDeviceTokenEndpoint;
use crate::push::token_envelope::DeviceTokenEnvelopeError;

/// 推送载荷（平台无关）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushPayload {
    /// 推送标题
    pub title: Option<String>,
    /// 推送正文
    pub body: Option<String>,
    /// 自定义数据（JSON key-value）
    pub data: std::collections::HashMap<String, String>,
    /// 角标计数（iOS）
    pub badge: Option<u32>,
    /// 推送声音标识
    pub sound: Option<String>,
}

impl PushPayload {
    /// Build a generic payload with an explicit visible/muted classification.
    pub fn from_notification_with_classification(
        notification: &crate::updates::types::PushNotification,
        classification: PushDeliveryClass,
    ) -> Self {
        let mut payload = Self::from_notification(notification);
        payload.data.insert(
            "push_classification".to_string(),
            classification.as_str().to_string(),
        );
        payload
    }

    /// 从 PushNotification 构建通用载荷
    pub fn from_notification(notification: &crate::updates::types::PushNotification) -> Self {
        let mut data = std::collections::HashMap::new();
        data.insert("app_id".to_string(), notification.app_id.to_string());
        data.insert("user_id".to_string(), notification.user_id.to_string());
        data.insert(
            "push_type".to_string(),
            format!("{:?}", notification.push_type),
        );
        if let Some(seq) = notification.seq {
            data.insert("seq".to_string(), seq.to_string());
        }
        Self {
            title: None,
            body: Some("New message".to_string()),
            data,
            badge: Some(1),
            sound: Some("default".to_string()),
        }
    }

    /// 从“可见消息摘要”构建外推载荷（白名单策略路径）。
    pub fn from_visible_message_summary(
        notification: &crate::updates::types::PushNotification,
        summary: &VisibleMessagePushSummary,
    ) -> Self {
        let mut data = std::collections::HashMap::new();
        data.insert("app_id".to_string(), notification.app_id.to_string());
        data.insert("user_id".to_string(), notification.user_id.to_string());
        data.insert(
            "push_type".to_string(),
            format!("{:?}", notification.push_type),
        );
        data.insert("push_intent".to_string(), "visible_message".to_string());
        data.insert(
            "push_classification".to_string(),
            PushDeliveryClass::Visible.as_str().to_string(),
        );
        data.insert(
            "external_push_ctor".to_string(),
            summary.external_push_ctor.to_string(),
        );
        data.insert(
            "message_scope".to_string(),
            summary.message_scope.to_string(),
        );
        data.insert("message_id".to_string(), summary.message_id.to_string());
        data.insert("peer_id".to_string(), summary.peer_id.to_string());
        data.insert("sender_id".to_string(), summary.sender_id.to_string());
        if let Some(seq) = notification.seq {
            data.insert("seq".to_string(), seq.to_string());
        }

        Self {
            title: None,
            body: Some(summary.preview_text.clone()),
            data,
            badge: Some(1),
            sound: Some("default".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::push::external_push_policy::VisibleMessagePushSummary;
    use crate::updates::types::{PushNotification, PushType};
    use mp_kernel::im_push::DevicePushProvider;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn payload_from_visible_message_summary_contains_whitelisted_ctor_hint() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::PtsUpdate,
            update_message: None,
            seq: Some(11),
        };
        let summary = VisibleMessagePushSummary {
            message_scope: "private",
            external_push_ctor: "update_short_message",
            message_id: 100,
            peer_id: 200,
            sender_id: 300,
            preview_text: "hello".to_string(),
        };

        let payload = PushPayload::from_visible_message_summary(&notification, &summary);
        assert_eq!(
            payload.data.get("push_intent"),
            Some(&"visible_message".to_string())
        );
        assert_eq!(
            payload.data.get("external_push_ctor"),
            Some(&"update_short_message".to_string())
        );
        assert_eq!(
            payload.data.get("push_classification"),
            Some(&"visible".to_string())
        );
    }

    #[test]
    fn payload_from_notification_keeps_muted_classification_explicit() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::PtsUpdate,
            update_message: None,
            seq: None,
        };

        let payload = PushPayload::from_notification_with_classification(
            &notification,
            PushDeliveryClass::Muted,
        );

        assert_eq!(
            payload.data.get("push_classification"),
            Some(&"muted".to_string())
        );
    }

    #[derive(Debug)]
    struct RecordingProvider {
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl ExternalPushProvider for RecordingProvider {
        fn name(&self) -> &str {
            "fcm"
        }

        async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
            self.calls.fetch_add(1, Ordering::Relaxed);
            PushResult::Sent
        }

        fn is_available(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn endpoint_delivery_rejects_provider_mode_mismatch_before_opening_token() {
        let provider = RecordingProvider {
            calls: AtomicUsize::new(0),
        };
        let endpoint =
            ResolvedDeviceTokenEndpoint::test_endpoint(DevicePushProvider::Apns, "token-1");

        let result = provider
            .send_endpoint(
                &endpoint,
                &PushPayload {
                    title: None,
                    body: Some("test".to_string()),
                    data: Default::default(),
                    badge: None,
                    sound: None,
                },
            )
            .await;

        assert!(matches!(result, PushResult::Unavailable(_)));
        assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
    }
}

/// 推送结果
#[derive(Debug, Clone)]
pub enum PushResult {
    /// 推送成功发送
    Sent,
    /// Token 无效（应从存储中移除）
    InvalidToken,
    /// The provider rejected its signing or authorization credentials.
    CredentialRejected,
    /// 暂时性故障（可重试）
    Transient(String),
    /// 提供者不可用或未配置
    Unavailable(String),
}

/// 外部推送提供者 trait。
///
/// 每个推送平台（FCM、APNS 等）实现此 trait。
/// 实现者必须是线程安全的（`Send + Sync`），以便在异步上下文中共享使用。
#[async_trait::async_trait]
pub trait ExternalPushProvider: Send + Sync + std::fmt::Debug {
    /// 提供者名称（用于日志和指标）
    fn name(&self) -> &str;

    /// 向指定设备 token 发送推送通知
    async fn send(&self, device_token: &str, payload: &PushPayload) -> PushResult;

    /// Sends a native device token with the authenticated app scope available to the provider.
    async fn send_scoped(
        &self,
        _scope: &mp_kernel::im_push::DevicePushTokenScope,
        device_token: &str,
        payload: &PushPayload,
    ) -> PushResult {
        self.send(device_token, payload).await
    }

    /// Deliver an encrypted endpoint without exposing its material to the
    /// resolver or consumer. Decryption is intentionally owned by this
    /// provider-boundary adapter.
    async fn send_endpoint(
        &self,
        endpoint: &ResolvedDeviceTokenEndpoint,
        payload: &PushPayload,
    ) -> PushResult {
        if self.name() != endpoint.provider.as_str() {
            return PushResult::Unavailable("provider does not match endpoint mode".to_string());
        }
        let token = match endpoint.open_token() {
            Ok(token) => token,
            Err(error) => return endpoint_error(error),
        };
        let token = match String::from_utf8(token) {
            Ok(token) => token,
            Err(_) => return PushResult::Unavailable("device token is not UTF-8".to_string()),
        };
        self.send(&token, payload).await
    }

    /// 提供者是否已正确配置并可用
    fn is_available(&self) -> bool;
}

fn endpoint_error(error: DeviceTokenEnvelopeError) -> PushResult {
    PushResult::Unavailable(format!("device-token envelope unavailable: {error}"))
}

pub type SharedExternalPushProvider = std::sync::Arc<dyn ExternalPushProvider>;

/// Result of looking up a provider for a verified tenant and protocol app.
#[derive(Debug)]
pub enum HostPushProvider {
    /// Historical app mapping without a platform host.
    Legacy,
    /// Platform host has no active credential for this provider.
    Unconfigured,
    /// Provider made from the host's current credential revision.
    Configured {
        provider: SharedExternalPushProvider,
        credential: HostPushCredentialScope,
    },
}

/// Identifies the credential selected before a vendor request, without carrying any key material.
#[derive(Debug, Clone, Copy)]
pub struct HostPushCredentialScope {
    pub tenant_id: uuid::Uuid,
    pub app_id: i64,
    pub host_app_id: uuid::Uuid,
    pub provider: mp_kernel::im_push::DevicePushProvider,
    pub revision: i64,
}

/// Scoped provider lookup failure with a sanitized diagnostic and retry policy.
#[derive(Debug, thiserror::Error)]
#[error("host push credential unavailable: {stage}")]
pub struct CredentialSourceError {
    stage: &'static str,
    retryable: bool,
}

impl CredentialSourceError {
    /// A missing or invalid configuration that prevents delivery.
    pub(crate) const fn unavailable(stage: &'static str) -> Self {
        Self {
            stage,
            retryable: false,
        }
    }

    /// A lookup that can succeed on a subsequent attempt.
    pub(crate) const fn transient(stage: &'static str) -> Self {
        Self {
            stage,
            retryable: true,
        }
    }

    /// Carries the lookup policy through the existing delivery outcome.
    pub(crate) fn into_push_result(self) -> PushResult {
        if self.retryable {
            PushResult::Transient(self.to_string())
        } else {
            PushResult::Unavailable(self.to_string())
        }
    }
}

/// Resolves the provider for the current credential revision from the authoritative app mapping.
#[async_trait::async_trait]
pub trait CredentialSource: Send + Sync {
    /// Looks up the current provider for one authenticated app scope.
    async fn resolve(
        &self,
        tenant_id: uuid::Uuid,
        app_id: i64,
        provider: mp_kernel::im_push::DevicePushProvider,
    ) -> Result<HostPushProvider, CredentialSourceError>;

    /// Enqueues a scoped notice for the revision used by a rejected vendor request.
    async fn notify_credential_rejected(
        &self,
        _credential: HostPushCredentialScope,
    ) -> Result<(), CredentialSourceError> {
        Ok(())
    }
}
