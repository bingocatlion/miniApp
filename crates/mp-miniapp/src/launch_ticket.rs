//! Token format and lifetime for an authorized miniapp launch.

use std::num::NonZeroU16;

use chrono::{DateTime, TimeDelta, Utc};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};

/// Why a launch ticket could not be issued.
#[derive(Debug)]
pub enum LaunchTicketError {
    /// The clock value plus the ticket lifetime exceeds the supported range.
    ExpiryOverflow,
    /// The system random source could not generate a credential.
    RandomSourceUnavailable,
}

/// The opaque launch credential and its expiry.
#[derive(Debug)]
pub struct LaunchTicket {
    pub token: OpaqueToken,
    pub expires_at: DateTime<Utc>,
}

impl LaunchTicket {
    /// Mints a ticket valid for 24 hours from the supplied time.
    pub fn issue(now: DateTime<Utc>) -> Result<Self, LaunchTicketError> {
        Self::issue_with_ttl(now, NonZeroU16::new(24).unwrap())
    }

    /// Mints a ticket for the supplied positive number of hours.
    pub fn issue_with_ttl(
        now: DateTime<Utc>,
        ttl_hours: NonZeroU16,
    ) -> Result<Self, LaunchTicketError> {
        let expires_at = now
            .checked_add_signed(TimeDelta::hours(i64::from(ttl_hours.get())))
            .ok_or(LaunchTicketError::ExpiryOverflow)?;
        let token = OpaqueToken::generate(TokenPrefix::LaunchTicket)
            .map_err(|_| LaunchTicketError::RandomSourceUnavailable)?;
        tracing::debug!(%expires_at, "miniapp launch ticket minted");
        Ok(Self { token, expires_at })
    }

    /// Returns the storage digest of a canonical launch credential.
    pub fn presented_hash(presented: &str) -> Option<[u8; 32]> {
        OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, presented)
    }
}
