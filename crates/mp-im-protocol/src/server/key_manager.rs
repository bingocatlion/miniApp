//! Server key manager: wire2 static keys, rotation and the signed key-set (wire2-spec §4.3, ADR-0019).
//!
//! Replaces the retired device symmetric-key cache (raw X25519 output used as AES key). The manager owns the
//! Edge's [`ServerKeySet`] — private keys stay in memory (KMS-wrapped at rest, ADR-0004) — and hands out
//! per-connection [`ServerEndpoint`]s. Nothing here derives or stores per-device traffic keys: every connection
//! performs a fresh Noise XK handshake.

use crate::error::{ProtocolError, ProtocolResult};
use crate::lock::RwLock;
use crate::wire2::keys::{
    KeyState, PinnedServerKey, ServerKeySet, ServerStaticKey, SignedKeySet, DAY_US,
    ROTATION_PERIOD_DAYS,
};
use crate::wire2::noise::RekeyPolicy;
use crate::wire2::prologue::TransportKind;
use crate::wire2::session::{AcceptPolicy, DefaultAcceptPolicy};
use crate::wire2::{channel::now_us, ServerEndpoint};
use std::sync::Arc;

/// Environment variable with comma-separated hex X25519 private keys; the first is `active`, the rest `retiring`.
pub const SERVER_KEYS_ENV: &str = "MP_WIRE2_SERVER_STATIC_KEYS";

/// Server key manager.
pub struct ServerKeyManager {
    keys: RwLock<Arc<ServerKeySet>>,
    policy: RwLock<Arc<dyn AcceptPolicy>>,
    rekey: RekeyPolicy,
}

impl std::fmt::Debug for ServerKeyManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerKeyManager")
            .field("keys", &self.keys.read().keys())
            .finish_non_exhaustive()
    }
}

impl ServerKeyManager {
    /// Manage `keys` with the default admission policy.
    pub fn new(keys: ServerKeySet) -> Self {
        Self {
            keys: RwLock::new(Arc::new(keys)),
            policy: RwLock::new(Arc::new(DefaultAcceptPolicy::default())),
            rekey: RekeyPolicy::default(),
        }
    }

    /// Keys from [`SERVER_KEYS_ENV`], or `None` when unset.
    pub fn from_env() -> ProtocolResult<Option<Self>> {
        let Ok(raw) = std::env::var(SERVER_KEYS_ENV) else {
            return Ok(None);
        };
        Self::from_hex_list(&raw).map(Some)
    }

    /// Keys from comma-separated hex private keys (first `active`, others `retiring`), valid for one period.
    pub fn from_hex_list(raw: &str) -> ProtocolResult<Self> {
        let now = now_us();
        let mut keys = Vec::new();
        for (i, part) in raw
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .enumerate()
        {
            let private: [u8; 32] = hex::decode(part)
                .ok()
                .and_then(|b| b.try_into().ok())
                .ok_or_else(|| {
                    ProtocolError::InternalError(format!(
                        "{SERVER_KEYS_ENV}: entry {i} is not 32 hex bytes"
                    ))
                })?;
            let state = if i == 0 {
                KeyState::Active
            } else {
                KeyState::Retiring
            };
            keys.push(ServerStaticKey::from_private(
                private,
                state,
                now - 1,
                now + ROTATION_PERIOD_DAYS * DAY_US,
            ));
        }
        if keys.is_empty() {
            return Err(ProtocolError::InternalError(format!(
                "{SERVER_KEYS_ENV} is empty"
            )));
        }
        let set = ServerKeySet::new(keys)?;
        tracing::info!(target: "im_protocol::wire2", keys = set.keys().len(), "wire2 server keys loaded from environment");
        Ok(Self::new(set))
    }

    /// Development/test fallback: one random active key (clients must pin it via [`Self::pinned_key`]).
    pub fn ephemeral_for_development() -> Self {
        let now = now_us();
        let key = ServerStaticKey::generate(
            KeyState::Active,
            now - 1,
            now + ROTATION_PERIOD_DAYS * DAY_US,
        );
        tracing::warn!(
            target: "im_protocol::wire2",
            key_id = %hex::encode(key.key_id()),
            public_key = %hex::encode(key.public()),
            "wire2 server uses an ephemeral static key (set {SERVER_KEYS_ENV} in production; dev clients pin public_key via MP_WIRE2_SERVER_PUBKEY)"
        );
        Self::new(ServerKeySet::new(vec![key]).expect("single key is unique"))
    }

    /// Current key set.
    pub fn key_set(&self) -> Arc<ServerKeySet> {
        self.keys.read().clone()
    }

    /// Replace the key set (rotation / revocation); existing connections keep their sessions.
    pub fn replace_key_set(&self, keys: ServerKeySet) {
        *self.keys.write() = Arc::new(keys);
    }

    /// Apply `f` to a copy of the key set and install it (e.g. `promote_next`, `revoke`).
    pub fn update_key_set<R>(&self, f: impl FnOnce(&mut ServerKeySet) -> R) -> R {
        let mut set = (*self.key_set()).clone();
        let r = f(&mut set);
        self.replace_key_set(set);
        r
    }

    /// Key clients should pin now (newest active).
    pub fn pinned_key(&self) -> Option<PinnedServerKey> {
        self.key_set()
            .active_key(now_us())
            .map(|k| PinnedServerKey::from_public(k.public()))
    }

    /// Install an admission policy (app allow-list, capabilities, rate limits).
    pub fn set_accept_policy(&self, policy: Arc<dyn AcceptPolicy>) {
        *self.policy.write() = policy;
    }

    /// Rekey policy used for new sessions.
    pub fn rekey_policy(&self) -> RekeyPolicy {
        self.rekey
    }

    /// New per-connection endpoint.
    pub fn endpoint(&self, transport: TransportKind) -> ServerEndpoint {
        ServerEndpoint::new(
            self.key_set(),
            self.policy.read().clone(),
            transport,
            self.rekey,
        )
    }

    /// Signed key-set document for bootstrap distribution.
    pub fn signed_key_set(&self, version: u64, root: &ed25519_dalek::SigningKey) -> SignedKeySet {
        SignedKeySet::sign(version, now_us(), self.key_set().entries(), root)
    }
}

impl Default for ServerKeyManager {
    fn default() -> Self {
        match Self::from_env() {
            Ok(Some(km)) => km,
            Ok(None) => Self::ephemeral_for_development(),
            Err(e) => {
                tracing::error!(target: "im_protocol::wire2", error = %e, "invalid {SERVER_KEYS_ENV}; using an ephemeral key");
                Self::ephemeral_for_development()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire2::keys::{key_id, x25519_public};

    #[test]
    fn hex_list_loads_active_then_retiring_keys() {
        let km = ServerKeyManager::from_hex_list(&format!(
            "{},{}",
            hex::encode([1u8; 32]),
            hex::encode([2u8; 32])
        ))
        .unwrap();
        let set = km.key_set();
        assert_eq!(set.keys()[0].state(), KeyState::Active);
        assert_eq!(set.keys()[1].state(), KeyState::Retiring);
        assert_eq!(
            km.pinned_key().unwrap().key_id,
            key_id(&x25519_public(&[1u8; 32]))
        );
    }

    #[test]
    fn malformed_key_lists_are_rejected() {
        assert!(ServerKeyManager::from_hex_list("zz").is_err());
        assert!(ServerKeyManager::from_hex_list(" , ").is_err());
        assert!(ServerKeyManager::from_hex_list(&hex::encode([1u8; 31])).is_err());
    }

    #[test]
    fn revocation_through_the_manager_removes_the_pinned_key() {
        let km = ServerKeyManager::from_hex_list(&hex::encode([3u8; 32])).unwrap();
        let id = km.pinned_key().unwrap().key_id;
        assert!(km.update_key_set(|s| s.revoke(&id)));
        assert!(km.pinned_key().is_none());
    }

    #[test]
    fn signed_key_set_verifies_with_the_root() {
        let km = ServerKeyManager::from_hex_list(&hex::encode([4u8; 32])).unwrap();
        let root = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let doc = km.signed_key_set(1, &root);
        assert_eq!(
            doc.select_active(&root.verifying_key(), now_us()).unwrap(),
            km.pinned_key().unwrap()
        );
    }

    #[test]
    fn debug_output_never_contains_private_keys() {
        let km = ServerKeyManager::from_hex_list(&hex::encode([5u8; 32])).unwrap();
        assert!(!format!("{km:?}").contains(&hex::encode([5u8; 32])));
    }
}
