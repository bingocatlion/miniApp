// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use mp_sdk_core::p2p::{P2pRouteCandidate, P2pRouteFinalState, P2pRoutePlanner, P2pRouteValue};

#[test]
fn route_planner_uses_direct_when_available() {
    let decision = P2pRoutePlanner::default().plan(P2pRouteCandidate {
        direct_available: true,
        relay_available: true,
        mailbox_allowed: true,
    });

    assert_eq!(decision.route, P2pRouteValue::DirectP2p);
    assert_eq!(decision.final_state, P2pRouteFinalState::Deliverable);
    assert_eq!(decision.attempts.len(), 1);
    assert_eq!(decision.attempts[0].route, P2pRouteValue::DirectP2p);
    assert!(decision.failure_reason.is_none());
}

#[test]
fn route_planner_falls_back_to_relay_after_direct_failure() {
    let decision = P2pRoutePlanner::default().plan(P2pRouteCandidate {
        direct_available: false,
        relay_available: true,
        mailbox_allowed: true,
    });

    assert_eq!(decision.route, P2pRouteValue::RelayP2p);
    assert_eq!(decision.final_state, P2pRouteFinalState::Deliverable);
    assert_eq!(
        decision
            .attempts
            .iter()
            .map(|attempt| attempt.route)
            .collect::<Vec<_>>(),
        vec![P2pRouteValue::DirectP2p, P2pRouteValue::RelayP2p]
    );
}

#[test]
fn route_planner_uses_mailbox_after_direct_and_relay_failure() {
    let decision = P2pRoutePlanner::default().plan(P2pRouteCandidate {
        direct_available: false,
        relay_available: false,
        mailbox_allowed: true,
    });

    assert_eq!(decision.route, P2pRouteValue::MailboxFallback);
    assert_eq!(decision.final_state, P2pRouteFinalState::MailboxQueued);
    assert_eq!(decision.attempts.len(), 3);
    assert_eq!(decision.attempts[2].route, P2pRouteValue::MailboxFallback);
}

#[test]
fn route_planner_fails_when_mailbox_is_disabled() {
    let decision = P2pRoutePlanner::default().plan(P2pRouteCandidate {
        direct_available: false,
        relay_available: false,
        mailbox_allowed: false,
    });

    assert_eq!(decision.route, P2pRouteValue::Failed);
    assert_eq!(decision.final_state, P2pRouteFinalState::Failed);
    assert_eq!(decision.attempts.len(), 3);
    assert_eq!(decision.attempts[2].route, P2pRouteValue::MailboxFallback);
    assert_eq!(
        decision.failure_reason.as_deref(),
        Some("direct and relay unavailable; mailbox fallback disabled")
    );
}
