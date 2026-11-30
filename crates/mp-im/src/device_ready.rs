//! First-sync event contract for a queue consumer.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

/// Durable job kind emitted by the first-sync transaction.
pub const DEVICE_READY_KIND: &str = "im.device_ready";

/// Account authorization whose first synchronization reached the outbound queue.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeviceReady {
    /// Tenant owning the job and authorization.
    #[serde(skip)]
    pub tenant_id: Uuid,
    /// Host protocol application.
    pub app_id: i64,
    /// Protocol account.
    pub user_id: i64,
    /// Account device.
    pub device_id: i64,
    /// Login that established its first synchronization baseline.
    pub auth_session_id: Uuid,
    /// Database time of the first synchronization in Unix milliseconds.
    pub at_ms: i64,
}

impl DeviceReady {
    /// Parses a released event using the tenant from its trusted queue row.
    pub fn from_released_payload(tenant_id: Uuid, payload: Value) -> Result<Self, &'static str> {
        if payload["response_enqueued"].as_bool() != Some(true) {
            return Err("ineligible DeviceReady job");
        }
        let mut event: Self =
            serde_json::from_value(payload).map_err(|_| "invalid DeviceReady payload")?;
        event.tenant_id = tenant_id;
        if event.tenant_id.is_nil()
            || event.app_id <= 0
            || event.user_id <= 0
            || event.device_id <= 0
            || event.auth_session_id.is_nil()
            || event.at_ms <= 0
        {
            return Err("invalid DeviceReady scope");
        }
        Ok(event)
    }

    /// Provides the persisted welcome-message idempotency key for this authorization.
    pub fn welcome_random_id(&self) -> i64 {
        let auth_id = self.auth_session_id.hyphenated().to_string();
        let digest = Sha256::new()
            .chain_update(b"welcome")
            .chain_update(self.user_id.to_be_bytes())
            .chain_update(self.device_id.to_be_bytes())
            .chain_update(auth_id.as_bytes())
            .finalize();
        let id = i64::from_be_bytes(digest[..8].try_into().expect("SHA-256 prefix"));
        if id == 0 {
            1
        } else {
            id
        }
    }
}

/// Callback registered by a host before consuming first-sync events.
#[async_trait]
pub trait DeviceReadyHook: Send + Sync {
    /// Stable callback name.
    fn name(&self) -> &'static str;

    /// Runs the callback. Repeated attempts for the same authorization must be idempotent.
    async fn on_device_ready(&self, event: &DeviceReady) -> Result<(), String>;
}

/// Ordered first-sync callbacks independent of the host's queue backend.
#[derive(Default)]
pub struct DeviceReadyHooks {
    hooks: Vec<Arc<dyn DeviceReadyHook>>,
}

impl DeviceReadyHooks {
    /// Registers a hook in dispatch order.
    pub fn register_device_ready_hook(
        &mut self,
        hook: Arc<dyn DeviceReadyHook>,
    ) -> Result<(), &'static str> {
        let name = hook.name();
        if name.is_empty() || self.hooks.iter().any(|existing| existing.name() == name) {
            return Err("DeviceReady hooks require distinct, nonempty names");
        }
        self.hooks.push(hook);
        Ok(())
    }

    /// Invokes hooks until the first error so the consumer can retry the authorization.
    pub async fn dispatch(&self, event: &DeviceReady) -> Result<(), String> {
        for hook in &self.hooks {
            let name = hook.name();
            let result = hook.on_device_ready(event).await;
            tracing::debug!(
                app_id = event.app_id,
                hook = name,
                succeeded = result.is_ok(),
                "IM DeviceReady hook returned"
            );
            if result.is_err() {
                tracing::warn!(
                    app_id = event.app_id,
                    hook = name,
                    "IM DeviceReady hook failed"
                );
            }
            result?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The job's tenant outranks any serialized copy, and a held payload cannot dispatch.
    #[test]
    fn should_parse_only_released_payload_with_the_trusted_tenant() {
        let tenant_id = Uuid::new_v4();
        let auth_session_id = Uuid::new_v4();
        let mut payload = json!({
            "tenant_id": Uuid::new_v4(),
            "app_id": 7,
            "user_id": 1001,
            "device_id": 2002,
            "auth_session_id": auth_session_id,
            "at_ms": 1_800_000_000_000_i64,
            "response_enqueued": true,
        });
        assert_eq!(
            DeviceReady::from_released_payload(tenant_id, payload.clone()),
            Ok(DeviceReady {
                tenant_id,
                app_id: 7,
                user_id: 1001,
                device_id: 2002,
                auth_session_id,
                at_ms: 1_800_000_000_000,
            })
        );
        payload["response_enqueued"] = json!(false);
        assert_eq!(
            DeviceReady::from_released_payload(tenant_id, payload),
            Err("ineligible DeviceReady job")
        );
    }

    /// A failed hook prevents later side effects and the host can retry in the same order.
    #[tokio::test]
    async fn should_retry_hook_dispatch_in_registration_order() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        };

        struct Hook {
            name: &'static str,
            calls: Arc<Mutex<Vec<&'static str>>>,
            fail_once: AtomicBool,
        }

        #[async_trait::async_trait]
        impl DeviceReadyHook for Hook {
            /// Identifies the callback in the ordered chain.
            fn name(&self) -> &'static str {
                self.name
            }

            /// Validates the stable key and simulates a transient error for one hook.
            async fn on_device_ready(&self, event: &DeviceReady) -> Result<(), String> {
                assert_eq!(event.welcome_random_id(), 7_677_139_582_161_939_134);
                self.calls.lock().unwrap().push(self.name);
                if self.fail_once.swap(false, Ordering::SeqCst) {
                    return Err("temporary callback error".into());
                }
                Ok(())
            }
        }

        let event = DeviceReady {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 1001,
            device_id: 2002,
            auth_session_id: Uuid::from_u128(0x3f2a1c9e_8b4d_4e6f_9a0b_1c2d3e4f5a6b),
            at_ms: 1_800_000_000_000,
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut hooks = DeviceReadyHooks::default();
        for (name, fail_once) in [("welcome", false), ("follow-up", true), ("final", false)] {
            let hook: Arc<dyn DeviceReadyHook> = Arc::new(Hook {
                name,
                calls: Arc::clone(&calls),
                fail_once: AtomicBool::new(fail_once),
            });
            hooks.register_device_ready_hook(Arc::clone(&hook)).unwrap();
            assert!(hooks.register_device_ready_hook(hook).is_err());
        }
        assert_eq!(
            hooks.dispatch(&event).await,
            Err("temporary callback error".into())
        );
        assert_eq!(*calls.lock().unwrap(), ["welcome", "follow-up"]);
        hooks.dispatch(&event).await.unwrap();
        assert_eq!(
            *calls.lock().unwrap(),
            ["welcome", "follow-up", "welcome", "follow-up", "final"]
        );
    }
}
