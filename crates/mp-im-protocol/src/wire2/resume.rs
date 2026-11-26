//! L3 session resumption (wire2-spec §14, ADR-0019 item 6): single-use 32-byte `resume_token`s bound to the
//! authenticated identity, the app and the device Noise static key, valid for 5 minutes after the connection that
//! issued them went away, rotated on every use.
//!
//! The in-process store is a non-authoritative cache for one Edge node. Losing it turns a resume into
//! `RESUME_REJECTED`, after which the client authenticates
//! with its access token and catches up with `im.GetDifference`. Tokens are never stored — entries are keyed by
//! `SHA-256(token)` so a memory dump does not reveal redeemable tokens.

use super::endpoint::static_key_hash;
use super::session::PushResumeState;
use crate::lock::Mutex;
use crate::time::{Duration, Instant};
use std::collections::HashMap;

/// Resume token length in bytes.
pub const RESUME_TOKEN_LEN: usize = 32;
/// Lifetime of a token after its connection detached (5 min).
pub const RESUME_TTL_MS: u32 = 300_000;
/// Default bound on stored entries (oldest detached entries are evicted first).
pub const DEFAULT_MAX_ENTRIES: usize = 100_000;

/// Why a resume token was not accepted (the client falls back to its access token).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeRejection {
    /// Unknown, already used, rotated or evicted token.
    Unknown,
    /// The token's TTL elapsed.
    Expired,
    /// The connection that owns the token is still attached (a new token is issued per connection).
    StillAttached,
    /// The device key, app or negotiated protocol mode differs from the stored binding.
    BindingMismatch,
    /// Malformed token (not 32 bytes).
    Malformed,
}

impl ResumeRejection {
    /// Safe status message for SESSION(RESUME_REJECTED).
    pub fn safe_message(self) -> &'static str {
        match self {
            ResumeRejection::Unknown => "RESUME_TOKEN_UNKNOWN",
            ResumeRejection::Expired => "RESUME_TOKEN_EXPIRED",
            ResumeRejection::StillAttached => "RESUME_SESSION_STILL_ATTACHED",
            ResumeRejection::BindingMismatch => "RESUME_BINDING_MISMATCH",
            ResumeRejection::Malformed => "RESUME_TOKEN_MALFORMED",
        }
    }
}

/// The v2 role and live-update permission carried by a detached connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeGate {
    /// The new link must classify itself and synchronize before receiving live updates.
    Pending,
    /// The link remains dedicated to file transfers.
    FileTransferOnly,
    /// The link was a synchronized main connection and can receive live updates and replay.
    Synchronized,
}

/// A redeemed token: the identity to re-bind and the push state to replay.
#[derive(Debug, Clone)]
pub struct Redeemed<T> {
    /// Identity bound at issue time (re-validate it against the session store before trusting it).
    pub identity: T,
    /// Push state snapshot taken when the previous connection detached.
    pub push: PushResumeState,
    /// The detached v2 gate. Legacy links have no v2 gate.
    pub gate: Option<ResumeGate>,
}

#[derive(Debug)]
enum EntryState {
    Attached {
        connection_id: String,
    },
    Detached {
        expires_at: Instant,
        push: PushResumeState,
        gate: Option<ResumeGate>,
    },
}

#[derive(Debug)]
struct Entry<T> {
    identity: T,
    app_ref: String,
    static_key_hash: [u8; 32],
    state: EntryState,
}

/// An attached entry removed from the local store for transfer to a shared store.
#[cfg(feature = "server")]
pub(crate) struct ResumeAttachment<T> {
    pub(crate) token_hash: [u8; 32],
    pub(crate) identity: T,
    pub(crate) app_ref: String,
    pub(crate) static_key_hash: [u8; 32],
}

#[derive(Debug)]
struct Inner<T> {
    entries: HashMap<[u8; 32], Entry<T>>,
    by_connection: HashMap<String, [u8; 32]>,
}

/// In-process resume token store.
pub struct ResumeStore<T> {
    inner: Mutex<Inner<T>>,
    ttl: Duration,
    max_entries: usize,
}

impl<T> std::fmt::Debug for ResumeStore<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never prints identities or token hashes
        f.debug_struct("ResumeStore")
            .field("ttl", &self.ttl)
            .field("max_entries", &self.max_entries)
            .finish_non_exhaustive()
    }
}

impl<T: Clone> Default for ResumeStore<T> {
    fn default() -> Self {
        Self::new(
            Duration::from_millis(u64::from(RESUME_TTL_MS)),
            DEFAULT_MAX_ENTRIES,
        )
    }
}

impl<T: Clone> ResumeStore<T> {
    /// Store with an explicit TTL and entry bound.
    pub fn new(ttl: Duration, max_entries: usize) -> Self {
        Self {
            inner: Mutex::new(Inner {
                entries: HashMap::new(),
                by_connection: HashMap::new(),
            }),
            ttl,
            max_entries: max_entries.max(1),
        }
    }

    /// Issue a fresh token for an attached connection (rotating any token the connection held before).
    pub fn issue(
        &self,
        connection_id: &str,
        identity: T,
        app_ref: &str,
        client_static: &[u8; 32],
    ) -> [u8; RESUME_TOKEN_LEN] {
        use rand::RngCore;
        let mut token = [0u8; RESUME_TOKEN_LEN];
        rand::rngs::OsRng.fill_bytes(&mut token);
        let key = token_key(&token);
        let mut inner = self.inner.lock();
        if let Some(old) = inner.by_connection.remove(connection_id) {
            inner.entries.remove(&old);
        }
        if inner.entries.len() >= self.max_entries {
            Self::evict_one(&mut inner);
        }
        inner.entries.insert(
            key,
            Entry {
                identity,
                app_ref: app_ref.to_string(),
                static_key_hash: static_key_hash(client_static),
                state: EntryState::Attached {
                    connection_id: connection_id.to_string(),
                },
            },
        );
        inner.by_connection.insert(connection_id.to_string(), key);
        tracing::debug!(target: "im_protocol::wire2", connection_id, entries = inner.entries.len(), "resume token issued");
        token
    }

    /// Evict the detached entry closest to expiry, else the first attached one (bounded memory).
    fn evict_one(inner: &mut Inner<T>) {
        let victim = inner
            .entries
            .iter()
            .filter_map(|(k, e)| match &e.state {
                EntryState::Detached { expires_at, .. } => Some((*k, *expires_at)),
                EntryState::Attached { .. } => None,
            })
            .min_by_key(|(_, at)| *at)
            .map(|(k, _)| k)
            .or_else(|| inner.entries.keys().next().copied());
        if let Some(key) = victim {
            if let Some(Entry {
                state: EntryState::Attached { connection_id },
                ..
            }) = inner.entries.remove(&key)
            {
                inner.by_connection.remove(&connection_id);
            }
            tracing::debug!(target: "im_protocol::wire2", "resume store full; evicted one entry");
        }
    }

    /// The connection went away: start the TTL and keep its push state for replay. No-op without a token.
    pub fn detach(&self, connection_id: &str, push: PushResumeState, now: Instant) -> bool {
        self.detach_with_gate(connection_id, push, None, now)
    }

    /// Saves the push state and v2 gate in the same detached token entry.
    pub fn detach_with_gate(
        &self,
        connection_id: &str,
        push: PushResumeState,
        gate: Option<ResumeGate>,
        now: Instant,
    ) -> bool {
        let mut inner = self.inner.lock();
        let Some(key) = inner.by_connection.remove(connection_id) else {
            return false;
        };
        match inner.entries.get_mut(&key) {
            Some(entry) => {
                entry.state = EntryState::Detached {
                    expires_at: now + self.ttl,
                    push,
                    gate,
                };
                tracing::debug!(target: "im_protocol::wire2", connection_id, "resume token detached (TTL started)");
                true
            }
            None => false,
        }
    }

    /// Removes an attachment before transferring it to the shared store.
    #[cfg(feature = "server")]
    pub(crate) fn take_attachment(&self, connection_id: &str) -> Option<ResumeAttachment<T>> {
        let mut inner = self.inner.lock();
        let token_hash = inner.by_connection.remove(connection_id)?;
        let entry = inner.entries.remove(&token_hash)?;
        Some(ResumeAttachment {
            token_hash,
            identity: entry.identity,
            app_ref: entry.app_ref,
            static_key_hash: entry.static_key_hash,
        })
    }

    /// Redeem a token (single use: the entry is removed whatever the outcome).
    pub fn redeem(
        &self,
        token: &[u8],
        app_ref: &str,
        client_static: &[u8; 32],
        now: Instant,
    ) -> Result<Redeemed<T>, ResumeRejection> {
        if token.len() != RESUME_TOKEN_LEN {
            return Err(ResumeRejection::Malformed);
        }
        let mut inner = self.inner.lock();
        let entry = inner
            .entries
            .remove(&token_key(token))
            .ok_or(ResumeRejection::Unknown)?;
        let (push, gate) = match entry.state {
            EntryState::Attached { connection_id } => {
                inner.by_connection.remove(&connection_id);
                return Err(ResumeRejection::StillAttached);
            }
            EntryState::Detached {
                expires_at,
                push,
                gate,
            } => {
                if now >= expires_at {
                    return Err(ResumeRejection::Expired);
                }
                (push, gate)
            }
        };
        if entry.app_ref != app_ref || entry.static_key_hash != static_key_hash(client_static) {
            return Err(ResumeRejection::BindingMismatch);
        }
        Ok(Redeemed {
            identity: entry.identity,
            push,
            gate,
        })
    }

    /// Drop expired detached entries; returns how many were removed.
    pub fn purge_expired(&self, now: Instant) -> usize {
        let mut inner = self.inner.lock();
        let before = inner.entries.len();
        inner.entries.retain(
            |_, e| !matches!(e.state, EntryState::Detached { expires_at, .. } if now >= expires_at),
        );
        before - inner.entries.len()
    }

    /// Stored entries (attached + detached).
    pub fn len(&self) -> usize {
        self.inner.lock().entries.len()
    }

    /// Whether the store is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Resume token TTL in milliseconds (for `SessionState.resume_ttl_ms`).
    pub fn ttl_ms(&self) -> u32 {
        self.ttl.as_millis().min(u128::from(u32::MAX)) as u32
    }
}

/// Hashes a token for lookup without keeping the original credential.
pub(crate) fn token_key(token: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(token).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_A: [u8; 32] = [0xa1; 32];
    const KEY_B: [u8; 32] = [0xb2; 32];

    fn store() -> ResumeStore<&'static str> {
        ResumeStore::new(Duration::from_millis(1_000), 8)
    }

    fn push_state(next: u64) -> PushResumeState {
        PushResumeState {
            next_push_seq: next,
            ..Default::default()
        }
    }

    #[test]
    fn issued_tokens_are_random_32_bytes_and_rotate_per_connection() {
        let s = store();
        let t1 = s.issue("c1", "acct", "app_x", &KEY_A);
        let t2 = s.issue("c1", "acct", "app_x", &KEY_A);
        assert_ne!(t1, [0; 32]);
        assert_ne!(t1, t2, "re-issuing rotates");
        assert_eq!(s.len(), 1, "the rotated token is gone");
        let now = Instant::now();
        assert!(s.detach("c1", push_state(3), now));
        assert_eq!(
            s.redeem(&t1, "app_x", &KEY_A, now).unwrap_err(),
            ResumeRejection::Unknown,
            "old token no longer redeemable"
        );
        let r = s.redeem(&t2, "app_x", &KEY_A, now).unwrap();
        assert_eq!(r.identity, "acct");
        assert_eq!(r.push.next_push_seq, 3);
    }

    #[test]
    fn tokens_are_single_use() {
        let s = store();
        let t = s.issue("c1", "acct", "app_x", &KEY_A);
        let now = Instant::now();
        s.detach("c1", push_state(1), now);
        assert!(s.redeem(&t, "app_x", &KEY_A, now).is_ok());
        assert_eq!(
            s.redeem(&t, "app_x", &KEY_A, now).unwrap_err(),
            ResumeRejection::Unknown
        );
        assert!(s.is_empty());
    }

    #[test]
    fn attached_tokens_cannot_be_redeemed_and_are_consumed() {
        let s = store();
        let t = s.issue("c1", "acct", "app_x", &KEY_A);
        assert_eq!(
            s.redeem(&t, "app_x", &KEY_A, Instant::now()).unwrap_err(),
            ResumeRejection::StillAttached
        );
        assert!(
            !s.detach("c1", push_state(1), Instant::now()),
            "consumed token leaves nothing to detach"
        );
    }

    #[test]
    fn binding_mismatch_rejects_and_burns_the_token() {
        let s = store();
        let t = s.issue("c1", "acct", "app_x", &KEY_A);
        let now = Instant::now();
        s.detach("c1", push_state(1), now);
        assert_eq!(
            s.redeem(&t, "app_x", &KEY_B, now).unwrap_err(),
            ResumeRejection::BindingMismatch
        );
        assert_eq!(
            s.redeem(&t, "app_x", &KEY_A, now).unwrap_err(),
            ResumeRejection::Unknown,
            "probing burns the token"
        );
        let t = s.issue("c2", "acct", "app_x", &KEY_A);
        s.detach("c2", push_state(1), now);
        assert_eq!(
            s.redeem(&t, "app_other", &KEY_A, now).unwrap_err(),
            ResumeRejection::BindingMismatch
        );
    }

    #[test]
    fn ttl_starts_at_detach_and_expires() {
        let s = store();
        let t = s.issue("c1", "acct", "app_x", &KEY_A);
        let detached_at = Instant::now();
        s.detach("c1", push_state(1), detached_at);
        let late = detached_at + Duration::from_millis(1_001);
        assert_eq!(
            s.redeem(&t, "app_x", &KEY_A, late).unwrap_err(),
            ResumeRejection::Expired
        );
        let t = s.issue("c2", "acct", "app_x", &KEY_A);
        s.detach("c2", push_state(1), detached_at);
        assert_eq!(s.purge_expired(late), 1);
        assert_eq!(
            s.redeem(&t, "app_x", &KEY_A, detached_at).unwrap_err(),
            ResumeRejection::Unknown
        );
    }

    #[test]
    fn malformed_tokens_and_unknown_connections() {
        let s = store();
        assert_eq!(
            s.redeem(&[1; 31], "app_x", &KEY_A, Instant::now())
                .unwrap_err(),
            ResumeRejection::Malformed
        );
        assert_eq!(
            s.redeem(&[], "app_x", &KEY_A, Instant::now()).unwrap_err(),
            ResumeRejection::Malformed
        );
        assert!(!s.detach("nope", push_state(1), Instant::now()));
        assert_eq!(s.ttl_ms(), 1_000);
        assert_eq!(ResumeStore::<u8>::default().ttl_ms(), RESUME_TTL_MS);
    }

    #[test]
    fn the_store_is_bounded_and_evicts_detached_entries_first() {
        let s: ResumeStore<u32> = ResumeStore::new(Duration::from_secs(60), 2);
        let now = Instant::now();
        let t1 = s.issue("c1", 1, "app", &KEY_A);
        s.detach("c1", push_state(1), now);
        let _t2 = s.issue("c2", 2, "app", &KEY_A);
        let t3 = s.issue("c3", 3, "app", &KEY_A);
        assert_eq!(s.len(), 2);
        assert_eq!(
            s.redeem(&t1, "app", &KEY_A, now).unwrap_err(),
            ResumeRejection::Unknown,
            "detached entry evicted first"
        );
        s.detach("c3", push_state(1), now);
        assert_eq!(s.redeem(&t3, "app", &KEY_A, now).unwrap().identity, 3);
    }

    #[test]
    fn rejection_messages_are_safe_names() {
        for r in [
            ResumeRejection::Unknown,
            ResumeRejection::Expired,
            ResumeRejection::StillAttached,
            ResumeRejection::BindingMismatch,
            ResumeRejection::Malformed,
        ] {
            assert!(r.safe_message().starts_with("RESUME_"));
        }
        assert_eq!(token_key(b"x"), token_key(b"x"));
    }
}
