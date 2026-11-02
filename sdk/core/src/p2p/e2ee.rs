use crate::errors::{Result, SdkError};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Device-level encryption target.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct P2pDeviceTarget {
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
}

impl P2pDeviceTarget {
    /// Create a device-level encryption target.
    pub fn new(app_id: i64, account_id: i64, device_id: i64) -> Self {
        Self {
            app_id,
            account_id,
            device_id,
        }
    }
}

/// Source used for a resolved target device PreKey Bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pPreKeyBundleSource {
    OnlineP2p,
    Backend,
}

/// Resolved PreKey Bundle metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pPreKeyBundle {
    pub account_id: i64,
    pub device_id: i64,
    pub source: P2pPreKeyBundleSource,
    pub bundle_bytes: Vec<u8>,
}

/// Mockable PreKey resolution mode for the foundation test path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct P2pPreKeyResolveMode {
    pub online_available: bool,
    pub online_request_succeeds: bool,
    pub backend_bundle_available: bool,
}

/// PreKey Bundle resolver with required online-then-backend fallback policy.
#[derive(Debug, Clone)]
pub struct P2pPreKeyResolver {
    mode: P2pPreKeyResolveMode,
}

impl P2pPreKeyResolver {
    /// Create a resolver using a deterministic mock mode.
    pub fn new(mode: P2pPreKeyResolveMode) -> Self {
        Self { mode }
    }

    /// Resolve a target device bundle using online P2P first, backend second.
    pub async fn resolve_prekey_bundle(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<P2pPreKeyBundle> {
        if self.mode.online_available && self.mode.online_request_succeeds {
            return Ok(P2pPreKeyBundle {
                account_id,
                device_id,
                source: P2pPreKeyBundleSource::OnlineP2p,
                bundle_bytes: Self::mock_bundle_bytes(account_id, device_id, "online"),
            });
        }

        if self.mode.backend_bundle_available {
            return Ok(P2pPreKeyBundle {
                account_id,
                device_id,
                source: P2pPreKeyBundleSource::Backend,
                bundle_bytes: Self::mock_bundle_bytes(account_id, device_id, "backend"),
            });
        }

        Err(SdkError::Crypto(format!(
            "prekey bundle unavailable: account_id={}, device_id={}",
            account_id, device_id
        )))
    }

    fn mock_bundle_bytes(account_id: i64, device_id: i64, source: &str) -> Vec<u8> {
        format!("{source}:{account_id}:{device_id}").into_bytes()
    }
}

/// SDK-side P2P E2EE bridge boundary.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pE2eeBridge: Send + Sync {
    async fn encrypt_for_device(
        &self,
        target_device: &P2pDeviceTarget,
        plaintext_payload: &[u8],
    ) -> Result<Vec<u8>>;

    async fn decrypt_from_device(
        &self,
        sender_device: &P2pDeviceTarget,
        encrypted_payload: &[u8],
    ) -> Result<Vec<u8>>;

    async fn resolve_prekey_bundle(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<P2pPreKeyBundle>;
}

/// SDK-side P2P E2EE bridge boundary for WASM.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pE2eeBridge {
    async fn encrypt_for_device(
        &self,
        target_device: &P2pDeviceTarget,
        plaintext_payload: &[u8],
    ) -> Result<Vec<u8>>;

    async fn decrypt_from_device(
        &self,
        sender_device: &P2pDeviceTarget,
        encrypted_payload: &[u8],
    ) -> Result<Vec<u8>>;

    async fn resolve_prekey_bundle(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<P2pPreKeyBundle>;
}

/// Deterministic mock E2EE bridge.
///
/// It is only an interface test double. Real encryption must be provided by
/// `uk-sdk-crypto` behind `P2pE2eeBridge`.
#[derive(Debug, Clone)]
pub struct MockP2pE2eeBridge {
    resolver: P2pPreKeyResolver,
}

impl Default for MockP2pE2eeBridge {
    fn default() -> Self {
        Self {
            resolver: P2pPreKeyResolver::new(P2pPreKeyResolveMode {
                online_available: true,
                online_request_succeeds: true,
                backend_bundle_available: true,
            }),
        }
    }
}

impl MockP2pE2eeBridge {
    /// Encrypt payload for one specific target device.
    pub async fn encrypt_for_device(
        &self,
        target_device: &P2pDeviceTarget,
        plaintext_payload: &[u8],
    ) -> Result<Vec<u8>> {
        <Self as P2pE2eeBridge>::encrypt_for_device(self, target_device, plaintext_payload).await
    }

    /// Decrypt payload from one specific sender device.
    pub async fn decrypt_from_device(
        &self,
        sender_device: &P2pDeviceTarget,
        encrypted_payload: &[u8],
    ) -> Result<Vec<u8>> {
        <Self as P2pE2eeBridge>::decrypt_from_device(self, sender_device, encrypted_payload).await
    }

    fn prefix(device: &P2pDeviceTarget) -> Vec<u8> {
        format!(
            "mock-e2ee:{}:{}:{}:",
            device.app_id, device.account_id, device.device_id
        )
        .into_bytes()
    }

    fn xor_payload(device: &P2pDeviceTarget, payload: &[u8]) -> Vec<u8> {
        let mut key = (device.app_id as u8)
            .wrapping_mul(31)
            .wrapping_add((device.account_id as u8).wrapping_mul(17))
            .wrapping_add(device.device_id as u8);
        if key == 0 {
            key = 0xa5;
        }
        payload.iter().map(|byte| byte ^ key).collect()
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pE2eeBridge for MockP2pE2eeBridge {
    async fn encrypt_for_device(
        &self,
        target_device: &P2pDeviceTarget,
        plaintext_payload: &[u8],
    ) -> Result<Vec<u8>> {
        let mut ciphertext = Self::prefix(target_device);
        ciphertext.extend(Self::xor_payload(target_device, plaintext_payload));
        Ok(ciphertext)
    }

    async fn decrypt_from_device(
        &self,
        sender_device: &P2pDeviceTarget,
        encrypted_payload: &[u8],
    ) -> Result<Vec<u8>> {
        let prefix = Self::prefix(sender_device);
        if !encrypted_payload.starts_with(&prefix) {
            return Err(SdkError::Crypto(format!(
                "encrypted payload is not for account_id={}, device_id={}",
                sender_device.account_id, sender_device.device_id
            )));
        }
        Ok(Self::xor_payload(
            sender_device,
            &encrypted_payload[prefix.len()..],
        ))
    }

    async fn resolve_prekey_bundle(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<P2pPreKeyBundle> {
        self.resolver
            .resolve_prekey_bundle(account_id, device_id)
            .await
    }
}
