//! Launch plan and `dist.launch.check` offline cache (mp-sdk-core.md §2 `updates/launch.rs`, R27).

use serde::{Deserialize, Serialize};

/// An `allowed` launch decision may be reused offline for this long (24 h).
pub const LAUNCH_ALLOWED_CACHE_TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// Result of `prepare_launch` (`bindings.md` `dictionary LaunchPlan`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LaunchPlan {
    /// Whether the app may start.
    pub allowed: bool,
    /// Refusal reason from `dist.launch.check` (`allowed=false`).
    pub reason: Option<String>,
    /// Suggested host action, e.g. `uninstall`, passed through unchanged.
    pub action: Option<String>,
    /// `mplt_` launch ticket (only when allowed).
    pub ticket: Option<String>,
    /// Manifest URL for dimina (only when allowed).
    pub manifest_url: Option<String>,
    /// Entry path (only when allowed).
    pub entry_path: Option<String>,
}

impl LaunchPlan {
    /// A refused plan: no ticket and no manifest URL are issued (SC-10).
    pub fn refused(reason: Option<String>, action: Option<String>) -> Self {
        Self {
            allowed: false,
            reason,
            action,
            ..Self::default()
        }
    }
}

/// Server decision class of `dist.launch.check` that drives offline caching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchDecision {
    /// Launch allowed; cached for [`LAUNCH_ALLOWED_CACHE_TTL_MS`].
    Allowed,
    /// App delisted; cached without expiry.
    Delisted,
    /// App suspended; cached without expiry.
    Suspended,
    /// Any other refusal; not reused offline.
    Refused,
}

/// A cached `dist.launch.check` decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchCacheEntry {
    /// Decision class.
    pub decision: LaunchDecision,
    /// When the decision was received, Unix milliseconds.
    pub checked_at_ms: i64,
}

impl LaunchCacheEntry {
    /// True when the entry may answer a launch at `now_ms` while offline (SC-10:
    /// allowed for 24 h; delisted / suspended never expire; other refusals never reused).
    pub fn usable_offline(&self, now_ms: i64) -> bool {
        match self.decision {
            LaunchDecision::Allowed => {
                now_ms.saturating_sub(self.checked_at_ms) < LAUNCH_ALLOWED_CACHE_TTL_MS
            }
            LaunchDecision::Delisted | LaunchDecision::Suspended => true,
            LaunchDecision::Refused => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_not_issue_ticket_when_refused() {
        let plan = LaunchPlan::refused(Some("delisted".into()), Some("uninstall".into()));
        assert!(!plan.allowed);
        assert_eq!(plan.action.as_deref(), Some("uninstall"));
        assert!(plan.ticket.is_none() && plan.manifest_url.is_none());
    }

    #[test]
    fn should_expire_allowed_cache_after_24h() {
        let entry = LaunchCacheEntry {
            decision: LaunchDecision::Allowed,
            checked_at_ms: 1_000,
        };
        assert!(entry.usable_offline(1_000 + LAUNCH_ALLOWED_CACHE_TTL_MS - 1));
        assert!(!entry.usable_offline(1_000 + LAUNCH_ALLOWED_CACHE_TTL_MS));
    }

    #[test]
    fn should_keep_delisted_and_suspended_forever_and_never_reuse_refused() {
        for (decision, usable) in [
            (LaunchDecision::Delisted, true),
            (LaunchDecision::Suspended, true),
            (LaunchDecision::Refused, false),
        ] {
            let entry = LaunchCacheEntry {
                decision,
                checked_at_ms: 0,
            };
            assert_eq!(entry.usable_offline(i64::MAX), usable);
        }
    }

    #[test]
    fn should_serialize_decision_in_snake_case() {
        assert_eq!(
            serde_json::to_string(&LaunchDecision::Suspended).unwrap(),
            "\"suspended\""
        );
    }
}
