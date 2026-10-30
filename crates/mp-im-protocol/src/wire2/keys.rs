//! Server static keys: key_id, key-set states, rotation and the signed key-set document (wire2-spec §4.3).
//!
//! `key_id = SHA-256("agentbase.wire2.key_id" || server_static_pub)[0..8]`. Keys move `next → active →
//! retiring → (removed)`; `revoked` is terminal. The Edge accepts `active` and `retiring` keys inside their
//! validity window; clients pin the `active` key with the newest `not_before` from a key-set signed by the offline
//! Ed25519 wire root (never from an unauthenticated HS_REJECT).

use super::reason::{WireError, WireReason, WireResult};

/// Domain separation label of the key id.
pub const KEY_ID_LABEL: &[u8] = b"agentbase.wire2.key_id";
/// Rotation period (days).
pub const ROTATION_PERIOD_DAYS: i64 = 180;
/// Minimum `next` pre-publication and `retiring` overlap (days).
pub const OVERLAP_DAYS: i64 = 30;
/// One day in microseconds.
pub const DAY_US: i64 = 86_400_000_000;

/// 8-byte key id of an X25519 public key.
pub fn key_id(public: &[u8; 32]) -> [u8; 8] {
    use sha2::{Digest, Sha256};
    let digest = Sha256::new()
        .chain_update(KEY_ID_LABEL)
        .chain_update(public)
        .finalize();
    digest[..8].try_into().expect("8 bytes of a SHA-256 digest")
}

/// X25519 public key of a private key.
pub fn x25519_public(private: &[u8; 32]) -> [u8; 32] {
    let secret = x25519_dalek::StaticSecret::from(*private);
    x25519_dalek::PublicKey::from(&secret).to_bytes()
}

/// Lifecycle state of a server static key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyState {
    /// Published ahead of activation (≥ 30 days); not yet accepted.
    Next,
    /// Accepted; clients pin the newest active key.
    Active,
    /// Superseded but still accepted during the overlap window.
    Retiring,
    /// Emergency-revoked; rejected immediately.
    Revoked,
}

/// One server static X25519 key. The private half never leaves this type except for the Noise responder.
#[derive(Clone)]
pub struct ServerStaticKey {
    key_id: [u8; 8],
    public: [u8; 32],
    private: [u8; 32],
    state: KeyState,
    not_before_us: i64,
    not_after_us: i64,
}

impl std::fmt::Debug for ServerStaticKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerStaticKey")
            .field("key_id", &hex::encode(self.key_id))
            .field("state", &self.state)
            .field("not_before_us", &self.not_before_us)
            .field("not_after_us", &self.not_after_us)
            .finish_non_exhaustive()
    }
}

impl Drop for ServerStaticKey {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.private.zeroize();
    }
}

impl ServerStaticKey {
    /// Wrap an existing private key (e.g. unwrapped from KMS).
    pub fn from_private(
        private: [u8; 32],
        state: KeyState,
        not_before_us: i64,
        not_after_us: i64,
    ) -> Self {
        let public = x25519_public(&private);
        Self {
            key_id: key_id(&public),
            public,
            private,
            state,
            not_before_us,
            not_after_us,
        }
    }

    /// Generate a fresh key from the OS RNG.
    pub fn generate(state: KeyState, not_before_us: i64, not_after_us: i64) -> Self {
        use rand::RngCore;
        let mut private = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut private);
        Self::from_private(private, state, not_before_us, not_after_us)
    }

    /// Key id.
    pub fn key_id(&self) -> [u8; 8] {
        self.key_id
    }

    /// Public key.
    pub fn public(&self) -> [u8; 32] {
        self.public
    }

    /// State.
    pub fn state(&self) -> KeyState {
        self.state
    }

    /// Validity start (UTC µs).
    pub fn not_before_us(&self) -> i64 {
        self.not_before_us
    }

    /// Validity end (UTC µs).
    pub fn not_after_us(&self) -> i64 {
        self.not_after_us
    }

    pub(crate) fn private(&self) -> &[u8; 32] {
        &self.private
    }

    /// Public key-set entry.
    pub fn entry(&self) -> KeySetEntry {
        KeySetEntry {
            key_id: hex::encode(self.key_id),
            pubkey: hex::encode(self.public),
            not_before_us: self.not_before_us,
            not_after_us: self.not_after_us,
            state: self.state,
        }
    }
}

/// Public entry of the key-set document.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KeySetEntry {
    /// Hex key id.
    pub key_id: String,
    /// Hex X25519 public key.
    pub pubkey: String,
    /// Validity start (UTC µs).
    pub not_before_us: i64,
    /// Validity end (UTC µs).
    pub not_after_us: i64,
    /// State.
    pub state: KeyState,
}

/// Key pinned by a client for the prologue `server_key_id` and the Noise `<- s` pre-message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedServerKey {
    /// Key id.
    pub key_id: [u8; 8],
    /// X25519 public key.
    pub public: [u8; 32],
}

impl PinnedServerKey {
    /// Pin a public key (key id derived).
    pub fn from_public(public: [u8; 32]) -> Self {
        Self {
            key_id: key_id(&public),
            public,
        }
    }
}

/// Server-side key set (Edge memory; private keys unwrapped from KMS, ADR-0004).
#[derive(Debug, Clone, Default)]
pub struct ServerKeySet {
    keys: Vec<ServerStaticKey>,
}

impl ServerKeySet {
    /// Build from keys; key ids must be unique.
    pub fn new(keys: Vec<ServerStaticKey>) -> WireResult<Self> {
        for (i, k) in keys.iter().enumerate() {
            if keys[..i].iter().any(|p| p.key_id == k.key_id) {
                return Err(err(
                    WireReason::HsUnknownKeyId,
                    format!("duplicate key id {}", hex::encode(k.key_id)),
                ));
            }
        }
        Ok(Self { keys })
    }

    /// Key set with one active key valid for one rotation period from `now_us`.
    pub fn single_active(private: [u8; 32], now_us: i64) -> Self {
        let key = ServerStaticKey::from_private(
            private,
            KeyState::Active,
            now_us,
            now_us.saturating_add(ROTATION_PERIOD_DAYS * DAY_US),
        );
        Self { keys: vec![key] }
    }

    /// Keys in insertion order.
    pub fn keys(&self) -> &[ServerStaticKey] {
        &self.keys
    }

    /// Key accepted for a handshake naming `key_id` at `now_us` (active or retiring, inside its window).
    pub fn lookup_for_handshake(
        &self,
        key_id: &[u8; 8],
        now_us: i64,
    ) -> WireResult<&ServerStaticKey> {
        self.keys
            .iter()
            .find(|k| {
                &k.key_id == key_id
                    && matches!(k.state, KeyState::Active | KeyState::Retiring)
                    && k.not_before_us <= now_us
                    && now_us < k.not_after_us
            })
            .ok_or_else(|| {
                err(
                    WireReason::HsUnknownKeyId,
                    format!("key id {} not accepted", hex::encode(key_id)),
                )
            })
    }

    /// Active key with the newest `not_before` at `now_us` (what clients pin).
    pub fn active_key(&self, now_us: i64) -> Option<&ServerStaticKey> {
        self.keys
            .iter()
            .filter(|k| {
                k.state == KeyState::Active && k.not_before_us <= now_us && now_us < k.not_after_us
            })
            .max_by_key(|k| k.not_before_us)
    }

    /// Publish a key in state `next` (≥ 30 days before activation).
    pub fn publish_next(&mut self, key: ServerStaticKey) -> WireResult<()> {
        if key.state != KeyState::Next {
            return Err(err(
                WireReason::HsUnknownKeyId,
                "publish_next requires state next",
            ));
        }
        if self.keys.iter().any(|k| k.key_id == key.key_id) {
            return Err(err(WireReason::HsUnknownKeyId, "duplicate key id"));
        }
        self.keys.push(key);
        Ok(())
    }

    /// Promote every `next` key whose `not_before` has passed to `active`; previously active keys become
    /// `retiring` and stay accepted for at least the 30-day overlap.
    pub fn promote_next(&mut self, now_us: i64) -> usize {
        let due: Vec<usize> = self
            .keys
            .iter()
            .enumerate()
            .filter(|(_, k)| k.state == KeyState::Next && k.not_before_us <= now_us)
            .map(|(i, _)| i)
            .collect();
        if due.is_empty() {
            return 0;
        }
        let overlap_end = now_us.saturating_add(OVERLAP_DAYS * DAY_US);
        for k in self.keys.iter_mut().filter(|k| k.state == KeyState::Active) {
            // accepted for exactly the overlap window after the switch, then pruned (wire2-spec §4.3)
            k.state = KeyState::Retiring;
            k.not_after_us = overlap_end;
        }
        for &i in &due {
            self.keys[i].state = KeyState::Active;
        }
        due.len()
    }

    /// Emergency revoke; the Edge rejects the key id immediately.
    pub fn revoke(&mut self, key_id: &[u8; 8]) -> bool {
        match self.keys.iter_mut().find(|k| &k.key_id == key_id) {
            Some(k) => {
                k.state = KeyState::Revoked;
                true
            }
            None => false,
        }
    }

    /// Drop retiring keys whose window ended.
    pub fn prune(&mut self, now_us: i64) -> usize {
        let before = self.keys.len();
        self.keys
            .retain(|k| !(k.state == KeyState::Retiring && k.not_after_us <= now_us));
        before - self.keys.len()
    }

    /// Public entries for the signed key-set document.
    pub fn entries(&self) -> Vec<KeySetEntry> {
        self.keys.iter().map(ServerStaticKey::entry).collect()
    }
}

/// Ed25519 signing key of the offline wire root (re-exported for key-set signing tools and tests).
pub use ed25519_dalek::SigningKey as Ed25519SigningKey;

/// Key-set document signed by the offline Ed25519 wire root.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SignedKeySet {
    /// Monotonic document version.
    pub version: u64,
    /// Issue time (UTC µs).
    pub issued_at_us: i64,
    /// Entries.
    pub keys: Vec<KeySetEntry>,
    /// Hex Ed25519 signature over [`SignedKeySet::signing_bytes`].
    pub signature: String,
}

impl SignedKeySet {
    /// Domain separation prefix of the signed bytes.
    pub const DOMAIN: &'static [u8] = b"agentbase.wire2.keyset.v1\n";

    /// Canonical bytes covered by the signature.
    pub fn signing_bytes(version: u64, issued_at_us: i64, keys: &[KeySetEntry]) -> Vec<u8> {
        #[derive(serde::Serialize)]
        struct Body<'a> {
            version: u64,
            issued_at_us: i64,
            keys: &'a [KeySetEntry],
        }
        let mut out = Self::DOMAIN.to_vec();
        out.extend(
            serde_json::to_vec(&Body {
                version,
                issued_at_us,
                keys,
            })
            .expect("key-set entries serialize"),
        );
        out
    }

    /// Sign entries with the wire root.
    pub fn sign(
        version: u64,
        issued_at_us: i64,
        keys: Vec<KeySetEntry>,
        root: &ed25519_dalek::SigningKey,
    ) -> Self {
        use ed25519_dalek::Signer;
        let signature = root.sign(&Self::signing_bytes(version, issued_at_us, &keys));
        Self {
            version,
            issued_at_us,
            keys,
            signature: hex::encode(signature.to_bytes()),
        }
    }

    /// Verify the root signature (only signed key-sets are trusted; never HS_REJECT content).
    pub fn verify(&self, root: &ed25519_dalek::VerifyingKey) -> WireResult<()> {
        let bytes: [u8; 64] = hex::decode(&self.signature)
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| err(WireReason::HsUnknownKeyId, "key-set signature malformed"))?;
        let signature = ed25519_dalek::Signature::from_bytes(&bytes);
        root.verify_strict(
            &Self::signing_bytes(self.version, self.issued_at_us, &self.keys),
            &signature,
        )
        .map_err(|_| err(WireReason::HsUnknownKeyId, "key-set signature invalid"))
    }

    /// [`Self::select_active`] with the pinned root given as raw Ed25519 public key bytes (SDK configuration).
    pub fn select_active_with_root(
        &self,
        root_public: &[u8; 32],
        now_us: i64,
    ) -> WireResult<PinnedServerKey> {
        let root = ed25519_dalek::VerifyingKey::from_bytes(root_public)
            .map_err(|_| err(WireReason::HsUnknownKeyId, "wire root public key malformed"))?;
        self.select_active(&root, now_us)
    }

    /// Verify and pin the active key with the newest `not_before` valid at `now_us`.
    pub fn select_active(
        &self,
        root: &ed25519_dalek::VerifyingKey,
        now_us: i64,
    ) -> WireResult<PinnedServerKey> {
        self.verify(root)?;
        let mut best: Option<(i64, PinnedServerKey)> = None;
        for e in &self.keys {
            if e.state != KeyState::Active || e.not_before_us > now_us || now_us >= e.not_after_us {
                continue;
            }
            let public: [u8; 32] = hex::decode(&e.pubkey)
                .ok()
                .and_then(|b| b.try_into().ok())
                .ok_or_else(|| err(WireReason::HsUnknownKeyId, "key-set pubkey malformed"))?;
            let pinned = PinnedServerKey::from_public(public);
            if hex::encode(pinned.key_id) != e.key_id {
                return Err(err(
                    WireReason::HsUnknownKeyId,
                    "key-set key_id does not match pubkey",
                ));
            }
            if best.as_ref().map_or(true, |(nb, _)| e.not_before_us > *nb) {
                best = Some((e.not_before_us, pinned));
            }
        }
        best.map(|(_, k)| k)
            .ok_or_else(|| err(WireReason::HsUnknownKeyId, "no active key in key-set"))
    }
}

fn err(reason: WireReason, detail: impl Into<String>) -> WireError {
    WireError::new(reason, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000_000;

    fn key(seed: u8, state: KeyState, nb: i64, na: i64) -> ServerStaticKey {
        ServerStaticKey::from_private([seed; 32], state, nb, na)
    }

    #[test]
    fn key_id_is_derived_from_the_public_key() {
        let k = key(1, KeyState::Active, 0, i64::MAX);
        assert_eq!(k.public(), x25519_public(&[1; 32]));
        assert_eq!(k.key_id(), key_id(&k.public()));
        assert_ne!(key(2, KeyState::Active, 0, i64::MAX).key_id(), k.key_id());
        assert!(
            !format!("{k:?}").contains(&hex::encode([1u8; 32])),
            "Debug must not print the private key"
        );
    }

    #[test]
    fn generated_keys_are_distinct() {
        let a = ServerStaticKey::generate(KeyState::Active, 0, i64::MAX);
        let b = ServerStaticKey::generate(KeyState::Active, 0, i64::MAX);
        assert_ne!(a.public(), b.public());
        assert_eq!(a.key_id(), key_id(&a.public()));
    }

    #[test]
    fn duplicate_key_ids_are_rejected() {
        let e = ServerKeySet::new(vec![
            key(1, KeyState::Active, 0, i64::MAX),
            key(1, KeyState::Next, 0, i64::MAX),
        ])
        .unwrap_err();
        assert_eq!(e.reason, WireReason::HsUnknownKeyId);
    }

    #[test]
    fn handshake_lookup_accepts_active_and_retiring_inside_the_window_only() {
        let set = ServerKeySet::new(vec![
            key(1, KeyState::Active, NOW - 10, NOW + 10),
            key(2, KeyState::Retiring, NOW - 10, NOW + 10),
            key(3, KeyState::Next, NOW + 5, NOW + 100),
            key(4, KeyState::Revoked, NOW - 10, NOW + 10),
            key(5, KeyState::Active, NOW - 10, NOW - 1),
        ])
        .unwrap();
        let id = |s: u8| key_id(&x25519_public(&[s; 32]));
        assert_eq!(
            set.lookup_for_handshake(&id(1), NOW).unwrap().key_id(),
            id(1)
        );
        assert_eq!(
            set.lookup_for_handshake(&id(2), NOW).unwrap().key_id(),
            id(2)
        );
        for s in [3u8, 4, 5, 9] {
            assert_eq!(
                set.lookup_for_handshake(&id(s), NOW).unwrap_err().reason,
                WireReason::HsUnknownKeyId,
                "seed {s}"
            );
        }
    }

    #[test]
    fn rotation_promotes_next_and_keeps_the_old_key_for_the_overlap() {
        let mut set = ServerKeySet::single_active([1; 32], NOW);
        let old = set.active_key(NOW).unwrap().key_id();
        let activate_at = NOW + OVERLAP_DAYS * DAY_US;
        set.publish_next(key(
            2,
            KeyState::Next,
            activate_at,
            activate_at + ROTATION_PERIOD_DAYS * DAY_US,
        ))
        .unwrap();
        assert_eq!(
            set.promote_next(NOW),
            0,
            "next is not promoted before not_before"
        );
        assert_eq!(set.active_key(NOW).unwrap().key_id(), old);
        assert_eq!(set.promote_next(activate_at), 1);
        let new = set.active_key(activate_at).unwrap().key_id();
        assert_ne!(new, old);
        let retiring = set.lookup_for_handshake(&old, activate_at).unwrap();
        assert_eq!(retiring.state(), KeyState::Retiring);
        assert!(retiring.not_after_us() >= activate_at + OVERLAP_DAYS * DAY_US);
        assert_eq!(set.prune(activate_at + OVERLAP_DAYS * DAY_US + 1), 1);
        assert_eq!(
            set.lookup_for_handshake(&old, activate_at + OVERLAP_DAYS * DAY_US + 1)
                .unwrap_err()
                .reason,
            WireReason::HsUnknownKeyId
        );
    }

    #[test]
    fn publish_next_requires_state_next() {
        let mut set = ServerKeySet::single_active([1; 32], NOW);
        assert_eq!(
            set.publish_next(key(2, KeyState::Active, NOW, NOW + 1))
                .unwrap_err()
                .reason,
            WireReason::HsUnknownKeyId
        );
    }

    #[test]
    fn revocation_takes_effect_immediately() {
        let mut set = ServerKeySet::single_active([1; 32], NOW);
        let id = set.active_key(NOW).unwrap().key_id();
        assert!(set.revoke(&id));
        assert!(!set.revoke(&[0; 8]));
        assert_eq!(
            set.lookup_for_handshake(&id, NOW).unwrap_err().reason,
            WireReason::HsUnknownKeyId
        );
        assert!(set.active_key(NOW).is_none());
    }

    #[test]
    fn signed_key_set_verifies_and_pins_the_newest_active_key() {
        let root = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let set = ServerKeySet::new(vec![
            key(1, KeyState::Active, NOW - 100, NOW + 100),
            key(2, KeyState::Active, NOW - 10, NOW + 100),
            key(3, KeyState::Next, NOW + 50, NOW + 300),
        ])
        .unwrap();
        let doc = SignedKeySet::sign(7, NOW, set.entries(), &root);
        doc.verify(&root.verifying_key()).unwrap();
        let pinned = doc.select_active(&root.verifying_key(), NOW).unwrap();
        assert_eq!(
            pinned,
            PinnedServerKey::from_public(x25519_public(&[2; 32]))
        );
        let json = serde_json::to_string(&doc).unwrap();
        let back: SignedKeySet = serde_json::from_str(&json).unwrap();
        assert_eq!(back, doc);
    }

    #[test]
    fn tampered_or_foreign_key_sets_are_rejected() {
        let root = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let other = ed25519_dalek::SigningKey::from_bytes(&[8; 32]);
        let set = ServerKeySet::single_active([1; 32], NOW);
        let doc = SignedKeySet::sign(1, NOW, set.entries(), &root);
        assert_eq!(
            doc.verify(&other.verifying_key()).unwrap_err().reason,
            WireReason::HsUnknownKeyId
        );
        let mut tampered = doc.clone();
        tampered.keys[0].pubkey = hex::encode(x25519_public(&[2; 32]));
        assert_eq!(
            tampered.verify(&root.verifying_key()).unwrap_err().reason,
            WireReason::HsUnknownKeyId
        );
        let mut wrong_id = SignedKeySet::sign(1, NOW, set.entries(), &root);
        wrong_id.keys[0].key_id = hex::encode([0u8; 8]);
        let wrong_id = SignedKeySet::sign(1, NOW, wrong_id.keys, &root);
        assert_eq!(
            wrong_id
                .select_active(&root.verifying_key(), NOW)
                .unwrap_err()
                .reason,
            WireReason::HsUnknownKeyId
        );
    }
}
