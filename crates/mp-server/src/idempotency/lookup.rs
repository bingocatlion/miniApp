//! Pre-execution lookup: replay, conflict (3900) or execute (f2 design §7).

use super::key::{IdempotencyKey, StoredResponse};
use crate::errors::ErrorCode;
use futures_util::future::LocalBoxFuture;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static REPLAYS: AtomicU64 = AtomicU64::new(0);

/// Number of replayed responses in this process (`mp_idempotency_replay_total`).
pub fn replay_total() -> u64 {
    REPLAYS.load(Ordering::Relaxed)
}

/// Reads live idempotency records (`store::PgIdempotencyStore` in production, doubles in tests).
pub trait IdempotencyStore: Send + Sync + 'static {
    /// Live record for `key`; `Err` carries the code to return (1003 when the store is down).
    fn find(
        &self,
        key: IdempotencyKey,
    ) -> LocalBoxFuture<'static, Result<Option<StoredResponse>, ErrorCode>>;
}

/// What to do with a request whose key is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// No live record: run the handler (its transaction saves the record, task 9.3).
    Execute,
    /// Same key and hash: answer with the first response.
    Replay(StoredResponse),
    /// Same key, different hash: 3900.
    Conflict,
}

/// Decision for a request with `request_hash` given the live record for its key.
pub fn decide(stored: Option<StoredResponse>, request_hash: &[u8]) -> Decision {
    match stored {
        None => Decision::Execute,
        Some(s) if s.request_hash == request_hash => Decision::Replay(s),
        Some(_) => Decision::Conflict,
    }
}

type HmacSha256 = Hmac<Sha256>;

/// Store plus the key that pseudonymizes anonymous callers.
pub struct IdempotencyDeps {
    store: Arc<dyn IdempotencyStore>,
    anon_key: Vec<u8>,
}

impl std::fmt::Debug for IdempotencyDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdempotencyDeps { anon_key: <redacted> }")
    }
}

impl IdempotencyDeps {
    /// The anonymous-principal key is derived from the server secret, so it never equals a JWT key.
    pub fn new(store: Arc<dyn IdempotencyStore>, server_secret: &[u8]) -> Self {
        let mut mac =
            HmacSha256::new_from_slice(server_secret).expect("hmac accepts any key length");
        mac.update(b"mp-idempotency-anon-v1");
        Self {
            store,
            anon_key: mac.finalize().into_bytes().to_vec(),
        }
    }

    /// Principal of an anonymous public-surface caller: `anon:` + HMAC(ip) (no raw IP is stored).
    pub fn anon_principal(&self, ip: &str) -> String {
        let mut mac =
            HmacSha256::new_from_slice(&self.anon_key).expect("hmac accepts any key length");
        mac.update(ip.as_bytes());
        format!("anon:{}", hex::encode(&mac.finalize().into_bytes()[..16]))
    }

    /// Looks `key` up and decides; counts replays.
    pub async fn lookup(
        &self,
        key: IdempotencyKey,
        request_hash: &[u8],
    ) -> Result<Decision, ErrorCode> {
        let request_id = key.request_id;
        let surface = key.surface.clone();
        let decision = decide(self.store.find(key).await?, request_hash);
        if matches!(decision, Decision::Replay(_)) {
            REPLAYS.fetch_add(1, Ordering::Relaxed);
        }
        tracing::debug!(
            %request_id,
            %surface,
            decision = match &decision {
                Decision::Execute => "execute",
                Decision::Replay(_) => "replay",
                Decision::Conflict => "conflict",
            },
            "idempotency lookup"
        );
        Ok(decision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn stored(hash: u8) -> StoredResponse {
        StoredResponse {
            request_hash: vec![hash; 32],
            status_code: 200,
            response: serde_json::json!({}),
            expires_at: chrono::DateTime::<Utc>::UNIX_EPOCH,
        }
    }

    #[test]
    fn decide_by_record_and_hash() {
        assert_eq!(decide(None, &[1; 32]), Decision::Execute);
        assert_eq!(
            decide(Some(stored(1)), &[1; 32]),
            Decision::Replay(stored(1))
        );
        assert_eq!(decide(Some(stored(1)), &[2; 32]), Decision::Conflict);
    }

    struct NoStore;
    impl IdempotencyStore for NoStore {
        fn find(
            &self,
            _: IdempotencyKey,
        ) -> LocalBoxFuture<'static, Result<Option<StoredResponse>, ErrorCode>> {
            Box::pin(std::future::ready(Ok(None)))
        }
    }

    #[test]
    fn anon_principal_is_stable_per_ip_and_secret() {
        let a = IdempotencyDeps::new(Arc::new(NoStore), b"s1");
        let b = IdempotencyDeps::new(Arc::new(NoStore), b"s2");
        assert_eq!(a.anon_principal("1.2.3.4"), a.anon_principal("1.2.3.4"));
        assert_ne!(a.anon_principal("1.2.3.4"), a.anon_principal("1.2.3.5"));
        assert_ne!(a.anon_principal("1.2.3.4"), b.anon_principal("1.2.3.4"));
        assert!(a.anon_principal("1.2.3.4").starts_with("anon:"));
        assert!(!a.anon_principal("1.2.3.4").contains("1.2.3.4"));
        assert!(!format!("{a:?}").contains("s1"));
    }
}
