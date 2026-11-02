use serde::{Deserialize, Serialize};

/// P2P route candidates available for a target device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pRouteCandidate {
    pub direct_available: bool,
    pub relay_available: bool,
    pub mailbox_allowed: bool,
}

/// SDK route values used by the P2P planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pRouteValue {
    DirectP2p,
    RelayP2p,
    MailboxFallback,
    Failed,
}

/// Final routing state exposed to SDK callers and Demo UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pRouteFinalState {
    Deliverable,
    MailboxQueued,
    Failed,
}

/// A single route attempt in planner order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pRouteAttempt {
    pub route: P2pRouteValue,
    pub success: bool,
    pub failure_reason: Option<String>,
}

/// Complete route decision for one target device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pRouteDecision {
    pub route: P2pRouteValue,
    pub attempts: Vec<P2pRouteAttempt>,
    pub final_state: P2pRouteFinalState,
    pub failure_reason: Option<String>,
    pub mailbox_allowed: bool,
}

/// Deterministic route planner for direct -> relay -> mailbox fallback.
#[derive(Debug, Default, Clone, Copy)]
pub struct P2pRoutePlanner;

impl P2pRoutePlanner {
    /// Plan a route using the required fallback order.
    pub fn plan(&self, candidate: P2pRouteCandidate) -> P2pRouteDecision {
        let mut attempts = Vec::new();

        attempts.push(P2pRouteAttempt {
            route: P2pRouteValue::DirectP2p,
            success: candidate.direct_available,
            failure_reason: (!candidate.direct_available)
                .then(|| "direct p2p unavailable".to_string()),
        });
        if candidate.direct_available {
            return P2pRouteDecision {
                route: P2pRouteValue::DirectP2p,
                attempts,
                final_state: P2pRouteFinalState::Deliverable,
                failure_reason: None,
                mailbox_allowed: candidate.mailbox_allowed,
            };
        }

        attempts.push(P2pRouteAttempt {
            route: P2pRouteValue::RelayP2p,
            success: candidate.relay_available,
            failure_reason: (!candidate.relay_available)
                .then(|| "relay p2p unavailable".to_string()),
        });
        if candidate.relay_available {
            return P2pRouteDecision {
                route: P2pRouteValue::RelayP2p,
                attempts,
                final_state: P2pRouteFinalState::Deliverable,
                failure_reason: None,
                mailbox_allowed: candidate.mailbox_allowed,
            };
        }

        attempts.push(P2pRouteAttempt {
            route: P2pRouteValue::MailboxFallback,
            success: candidate.mailbox_allowed,
            failure_reason: (!candidate.mailbox_allowed)
                .then(|| "mailbox fallback disabled".to_string()),
        });
        if candidate.mailbox_allowed {
            return P2pRouteDecision {
                route: P2pRouteValue::MailboxFallback,
                attempts,
                final_state: P2pRouteFinalState::MailboxQueued,
                failure_reason: None,
                mailbox_allowed: true,
            };
        }

        P2pRouteDecision {
            route: P2pRouteValue::Failed,
            attempts,
            final_state: P2pRouteFinalState::Failed,
            failure_reason: Some(
                "direct and relay unavailable; mailbox fallback disabled".to_string(),
            ),
            mailbox_allowed: false,
        }
    }
}
