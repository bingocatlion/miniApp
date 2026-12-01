//! Bounded runner for durable natural authorization-policy expiry claims.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use tracing::{debug, warn};

use crate::repository::{AuthorizationPolicyExpiryRepository, RepositoryError};

/// Claims and processes natural expiration without retaining node-local state.
pub struct AuthorizationPolicyExpiryDispatcher {
    repository: Arc<dyn AuthorizationPolicyExpiryRepository>,
    lease_owner: String,
    lease_duration: Duration,
}

impl AuthorizationPolicyExpiryDispatcher {
    /// Construct a dispatcher with a stable, cluster-visible lease owner.
    pub fn new(
        repository: Arc<dyn AuthorizationPolicyExpiryRepository>,
        lease_owner: impl Into<String>,
    ) -> Self {
        Self {
            repository,
            lease_owner: lease_owner.into(),
            lease_duration: Duration::from_secs(30),
        }
    }

    /// Claim and process at most `limit` scopes due at `now`.
    pub async fn dispatch_due(
        &self,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<usize, RepositoryError> {
        if self.lease_owner.trim().is_empty() || limit == 0 {
            return Err(RepositoryError::Validation(
                "authorization policy expiry lease owner and limit are required".to_string(),
            ));
        }
        let claims = self
            .repository
            .claim_due(&self.lease_owner, now, self.lease_duration, limit)
            .await?;
        let mut processed = 0;
        for claim in claims {
            claim.validate()?;
            self.repository.process_claim(&claim, now).await?;
            processed += 1;
        }
        debug!(
            processed,
            limit, "processed durable authorization policy expiry claims"
        );
        Ok(processed)
    }

    /// Continue bounded due processing until shutdown is requested.
    pub async fn run_until_shutdown(
        &self,
        mut shutdown: tokio::sync::broadcast::Receiver<()>,
        poll_interval: Duration,
        limit: usize,
    ) {
        let interval = if poll_interval.is_zero() {
            Duration::from_secs(1)
        } else {
            poll_interval
        };
        loop {
            tokio::select! {
                biased;
                _ = shutdown.recv() => break,
                _ = tokio::time::sleep(interval) => {
                    if let Err(error) = self.dispatch_due(Utc::now(), limit).await {
                        warn!(error = %error, "authorization policy expiry dispatch failed");
                    }
                }
            }
        }
    }
}
