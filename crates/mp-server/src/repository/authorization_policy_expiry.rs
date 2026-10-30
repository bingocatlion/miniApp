//! Durable, fenced claims for natural authorization-policy expiry processing.

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::{AuthSessionScope, AuthorizationPolicyScope, RepositoryError};

/// A bounded lease for one policy scope whose earliest session deadline is due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationPolicyExpiryClaim {
    pub scope: AuthorizationPolicyScope,
    pub policy_version: i64,
    pub due_at: DateTime<Utc>,
    pub lease_owner: String,
    pub lease_token: Uuid,
    pub lease_expires_at: DateTime<Utc>,
}

impl AuthorizationPolicyExpiryClaim {
    /// Reject incomplete or unfenced records before processing a lease claim.
    pub fn validate(&self) -> Result<(), RepositoryError> {
        self.scope.validate().map_err(RepositoryError::Validation)?;
        if self.policy_version <= 0
            || self.lease_owner.trim().is_empty()
            || self.lease_token.is_nil()
        {
            return Err(RepositoryError::Validation(
                "invalid authorization policy expiry claim".to_string(),
            ));
        }
        Ok(())
    }
}

/// Result after a current lease recomputes its scope's natural expiry state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationPolicyExpiryProcessOutcome {
    pub revoked_sessions: Vec<AuthSessionScope>,
    pub next_due_at: Option<DateTime<Utc>>,
}

/// Native durable source for natural authorization-policy expiry claims.
///
/// Each implementation must claim a bounded set with an owner/token fence,
/// revoke only exact expired scopes through the existing session outbox
/// transaction, and CAS-reschedule the next deadline or remove the record.
#[async_trait]
pub trait AuthorizationPolicyExpiryRepository: Send + Sync {
    /// Claim at most `limit` due or expired-lease policy scopes.
    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthorizationPolicyExpiryClaim>, RepositoryError>;

    /// Process a currently fenced claim and atomically reschedule its scope.
    async fn process_claim(
        &self,
        claim: &AuthorizationPolicyExpiryClaim,
        now: DateTime<Utc>,
    ) -> Result<AuthorizationPolicyExpiryProcessOutcome, RepositoryError>;
}
