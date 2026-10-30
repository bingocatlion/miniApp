use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use mp_server::repository::{
    AuthorizationPolicyExpiryClaim, AuthorizationPolicyExpiryProcessOutcome,
    AuthorizationPolicyExpiryRepository, AuthorizationPolicyScope, RepositoryError,
};
use mp_server::services::AuthorizationPolicyExpiryDispatcher;
use parking_lot::Mutex;
use uuid::Uuid;

#[derive(Default)]
struct RecordingExpiryRepository {
    claims: Mutex<Vec<AuthorizationPolicyExpiryClaim>>,
    processed: Mutex<Vec<AuthorizationPolicyExpiryClaim>>,
}

#[async_trait]
impl AuthorizationPolicyExpiryRepository for RecordingExpiryRepository {
    async fn claim_due(
        &self,
        _lease_owner: &str,
        _now: DateTime<Utc>,
        _lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthorizationPolicyExpiryClaim>, RepositoryError> {
        let mut claims = self.claims.lock();
        let count = limit.min(claims.len());
        Ok(claims.drain(..count).collect())
    }

    async fn process_claim(
        &self,
        claim: &AuthorizationPolicyExpiryClaim,
        _now: DateTime<Utc>,
    ) -> Result<AuthorizationPolicyExpiryProcessOutcome, RepositoryError> {
        self.processed.lock().push(claim.clone());
        Ok(AuthorizationPolicyExpiryProcessOutcome {
            revoked_sessions: Vec::new(),
            next_due_at: None,
        })
    }
}

fn claim() -> AuthorizationPolicyExpiryClaim {
    AuthorizationPolicyExpiryClaim {
        scope: AuthorizationPolicyScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 91,
        },
        policy_version: 3,
        due_at: Utc::now(),
        lease_owner: "node-a".to_string(),
        lease_token: Uuid::new_v4(),
        lease_expires_at: Utc::now() + chrono::Duration::seconds(30),
    }
}

#[tokio::test]
async fn should_process_only_the_bounded_claim_set_when_expiry_dispatcher_runs() {
    let repository = Arc::new(RecordingExpiryRepository::default());
    repository.claims.lock().extend([claim(), claim()]);
    let dispatcher = AuthorizationPolicyExpiryDispatcher::new(
        Arc::clone(&repository) as Arc<dyn AuthorizationPolicyExpiryRepository>,
        "node-a",
    );

    let processed = dispatcher
        .dispatch_due(Utc::now(), 1)
        .await
        .expect("bounded expiry dispatch must succeed");

    assert_eq!(processed, 1);
    assert_eq!(repository.processed.lock().len(), 1);
    assert_eq!(repository.claims.lock().len(), 1);
}

#[tokio::test]
async fn should_not_process_any_scope_when_no_expiry_claim_is_due() {
    let repository = Arc::new(RecordingExpiryRepository::default());
    let dispatcher = AuthorizationPolicyExpiryDispatcher::new(
        Arc::clone(&repository) as Arc<dyn AuthorizationPolicyExpiryRepository>,
        "node-a",
    );

    let processed = dispatcher
        .dispatch_due(Utc::now(), 64)
        .await
        .expect("empty due queue is successful");

    assert_eq!(processed, 0);
    assert!(repository.processed.lock().is_empty());
}
