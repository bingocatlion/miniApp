use chrono::{DateTime, TimeDelta, Utc};
use mp_miniapp::launch_ticket::{LaunchTicket, LaunchTicketError};

/// Issues a 24-hour ticket and hashes presented tickets under the same namespace.
#[test]
fn should_issue_a_launch_ticket_with_its_original_lifetime_and_digest() {
    let now = DateTime::<Utc>::from_timestamp(1_800_000_000, 123_456_000).unwrap();
    let ticket = LaunchTicket::issue(now).unwrap();
    let another = LaunchTicket::issue(now).unwrap();

    assert_eq!(ticket.expires_at, now + TimeDelta::hours(24));
    assert!(ticket.token.expose().starts_with("mplt_"));
    assert_ne!(ticket.token.hash(), another.token.hash());
    assert_eq!(
        LaunchTicket::presented_hash(ticket.token.expose()),
        Some(ticket.token.hash())
    );
    assert!(LaunchTicket::presented_hash("mplt_bad").is_none());
    assert!(
        LaunchTicket::presented_hash(&ticket.token.expose().replacen("mplt_", "mpmt_", 1))
            .is_none()
    );
}

/// Rejects an unrepresentable expiry before minting the ticket.
#[test]
fn should_reject_an_expiry_beyond_the_supported_clock_range() {
    let latest = DateTime::<Utc>::MAX_UTC;
    let now = latest - TimeDelta::hours(24);

    assert_eq!(LaunchTicket::issue(now).unwrap().expires_at, latest);
    assert!(matches!(
        LaunchTicket::issue(now + TimeDelta::nanoseconds(1)),
        Err(LaunchTicketError::ExpiryOverflow)
    ));
}
