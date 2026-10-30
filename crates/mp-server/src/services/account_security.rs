//! Durable account-security policy operations.

use std::sync::Arc;

use uuid::Uuid;

use crate::repository::{
    AuthorizationPolicyEntity, AuthorizationPolicyRepository, AuthorizationPolicyScope,
    RepositoryError,
};
use crate::services::authorization_policy_cache::AuthorizationPolicyCache;

/// Bounds accepted by the server regardless of SDK-side validation.
const MIN_AUTHORIZATION_TTL_DAYS: i32 = 1;
const MAX_AUTHORIZATION_TTL_DAYS: i32 = 3650;
const MAX_POLICY_CAS_ATTEMPTS: u8 = 3;

/// Coordinates versioned authorization policy writes.
#[derive(Clone)]
pub struct AccountSecurityService {
    authorization_policies: Arc<dyn AuthorizationPolicyRepository>,
    policy_cache: Option<Arc<AuthorizationPolicyCache>>,
}

impl AccountSecurityService {
    /// Build the service around a native authorization-policy repository.
    pub fn new(authorization_policies: Arc<dyn AuthorizationPolicyRepository>) -> Self {
        Self {
            authorization_policies,
            policy_cache: None,
        }
    }

    /// Attach the node-local policy cache used by reads and cluster invalidation.
    pub fn with_policy_cache(mut self, cache: Arc<AuthorizationPolicyCache>) -> Self {
        self.policy_cache = Some(cache);
        self
    }

    /// Return the configured policy cache for event-consumer wiring.
    pub fn policy_cache(&self) -> Option<Arc<AuthorizationPolicyCache>> {
        self.policy_cache.clone()
    }

    /// Persist one tenant/app/user authorization TTL through bounded CAS retries.
    pub async fn set_authorization_ttl(
        &self,
        scope: AuthorizationPolicyScope,
        authorization_ttl_days: i32,
        actor_session_id: Uuid,
    ) -> Result<AuthorizationPolicyEntity, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        if !(MIN_AUTHORIZATION_TTL_DAYS..=MAX_AUTHORIZATION_TTL_DAYS)
            .contains(&authorization_ttl_days)
        {
            return Err(RepositoryError::Validation(format!(
                "authorization_ttl_days must be in {MIN_AUTHORIZATION_TTL_DAYS}..={MAX_AUTHORIZATION_TTL_DAYS}"
            )));
        }
        if actor_session_id.is_nil() {
            return Err(RepositoryError::Validation(
                "actor_session_id must not be nil".to_string(),
            ));
        }

        for _ in 0..MAX_POLICY_CAS_ATTEMPTS {
            let current = self.authorization_policies.get(&scope).await?;
            let expected_version = current.as_ref().map(|policy| policy.version);
            if let Some(outcome) = self
                .authorization_policies
                .set_policy_and_revoke_expired_sessions(
                    &scope,
                    expected_version,
                    authorization_ttl_days,
                    actor_session_id,
                    chrono::Utc::now(),
                )
                .await?
            {
                let policy = outcome.policy;
                if let Some(cache) = &self.policy_cache {
                    cache.put(policy.clone());
                }
                return Ok(policy);
            }
        }

        Err(RepositoryError::Configuration(
            "authorization policy CAS retry budget exhausted".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use chrono::{DateTime, Utc};
    use uuid::Uuid;

    use super::AccountSecurityService;
    use crate::repository::{
        AuthorizationPolicyEntity, AuthorizationPolicyRepository, AuthorizationPolicyScope,
        AuthorizationPolicyUpdateOutcome, RepositoryError,
    };
    use crate::services::authorization_policy_cache::AuthorizationPolicyCache;

    #[derive(Default)]
    struct InMemoryAuthorizationPolicyRepository {
        policies: Mutex<HashMap<AuthorizationPolicyScope, AuthorizationPolicyEntity>>,
        fail_writes: bool,
        conflicts_before_success: Mutex<u8>,
        writes: Mutex<u32>,
        aggregate_writes: Mutex<u32>,
    }

    #[async_trait]
    impl AuthorizationPolicyRepository for InMemoryAuthorizationPolicyRepository {
        async fn get(
            &self,
            scope: &AuthorizationPolicyScope,
        ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
            Ok(self
                .policies
                .lock()
                .expect("policy fixture lock")
                .get(scope)
                .cloned())
        }

        async fn compare_and_set(
            &self,
            scope: &AuthorizationPolicyScope,
            expected_version: Option<i64>,
            authorization_ttl_days: i32,
            actor_session_id: Uuid,
        ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
            if self.fail_writes {
                return Err(RepositoryError::Connection(
                    "policy store unavailable".to_string(),
                ));
            }
            let mut conflicts = self
                .conflicts_before_success
                .lock()
                .expect("conflict fixture lock");
            if *conflicts > 0 {
                *conflicts -= 1;
                return Ok(None);
            }
            let mut policies = self.policies.lock().expect("policy fixture lock");
            let current = policies.get(scope);
            if current.map(|policy| policy.version) != expected_version {
                return Ok(None);
            }
            let policy = AuthorizationPolicyEntity::new(
                scope.clone(),
                authorization_ttl_days,
                expected_version.unwrap_or(0) + 1,
                actor_session_id,
            );
            policies.insert(scope.clone(), policy.clone());
            *self.writes.lock().expect("write fixture lock") += 1;
            Ok(Some(policy))
        }

        async fn set_policy_and_revoke_expired_sessions(
            &self,
            scope: &AuthorizationPolicyScope,
            expected_version: Option<i64>,
            authorization_ttl_days: i32,
            actor_session_id: Uuid,
            _now: DateTime<Utc>,
        ) -> Result<Option<AuthorizationPolicyUpdateOutcome>, RepositoryError> {
            *self
                .aggregate_writes
                .lock()
                .expect("aggregate write fixture lock") += 1;
            self.compare_and_set(
                scope,
                expected_version,
                authorization_ttl_days,
                actor_session_id,
            )
            .await
            .map(|policy| {
                policy.map(|policy| AuthorizationPolicyUpdateOutcome {
                    policy,
                    revoked_sessions: Vec::new(),
                })
            })
        }
    }

    fn scope(app_id: i64, tenant_id: Uuid) -> AuthorizationPolicyScope {
        AuthorizationPolicyScope {
            tenant_id,
            app_id,
            user_id: 91,
        }
    }

    #[tokio::test]
    async fn should_create_versioned_policy_when_authorization_ttl_is_valid() {
        let repository = Arc::new(InMemoryAuthorizationPolicyRepository::default());
        let service = AccountSecurityService::new(repository.clone());
        let scope = scope(7, Uuid::new_v4());

        let policy = service
            .set_authorization_ttl(scope.clone(), 30, Uuid::new_v4())
            .await
            .expect("valid policy must persist");

        assert_eq!(policy.scope, scope);
        assert_eq!(policy.authorization_ttl_days, 30);
        assert_eq!(policy.version, 1);
        assert_eq!(
            *repository
                .aggregate_writes
                .lock()
                .expect("aggregate write fixture lock"),
            1,
            "the service must use the aggregate path, never bare policy CAS"
        );
    }

    #[tokio::test]
    async fn should_reject_out_of_range_ttl_without_writing_when_value_is_invalid() {
        let repository = Arc::new(InMemoryAuthorizationPolicyRepository::default());
        let service = AccountSecurityService::new(repository.clone());
        let scope = scope(7, Uuid::new_v4());

        for ttl in [0, -1, 3651] {
            let error = service
                .set_authorization_ttl(scope.clone(), ttl, Uuid::new_v4())
                .await
                .expect_err("invalid TTL must be rejected");
            assert!(matches!(error, RepositoryError::Validation(_)));
        }
        assert_eq!(*repository.writes.lock().expect("write fixture lock"), 0);
    }

    #[tokio::test]
    async fn should_isolate_policy_when_same_user_uses_another_tenant_or_app() {
        let repository = Arc::new(InMemoryAuthorizationPolicyRepository::default());
        let service = AccountSecurityService::new(repository.clone());
        let tenant_id = Uuid::new_v4();
        let primary_scope = scope(7, tenant_id);
        let other_app_scope = scope(8, tenant_id);
        let other_tenant_scope = scope(7, Uuid::new_v4());

        service
            .set_authorization_ttl(primary_scope.clone(), 7, Uuid::new_v4())
            .await
            .unwrap();

        assert!(repository.get(&other_app_scope).await.unwrap().is_none());
        assert!(repository.get(&other_tenant_scope).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn should_retry_compare_and_set_without_overwriting_when_first_write_conflicts() {
        let repository = Arc::new(InMemoryAuthorizationPolicyRepository {
            conflicts_before_success: Mutex::new(1),
            ..Default::default()
        });
        let service = AccountSecurityService::new(repository.clone());

        let policy = service
            .set_authorization_ttl(scope(7, Uuid::new_v4()), 14, Uuid::new_v4())
            .await
            .expect("one retry must resolve a transient conflict");

        assert_eq!(policy.version, 1);
        assert_eq!(*repository.writes.lock().expect("write fixture lock"), 1);
    }

    #[tokio::test]
    async fn should_preserve_existing_policy_when_durable_write_fails() {
        let tenant_id = Uuid::new_v4();
        let scope = scope(7, tenant_id);
        let repository = Arc::new(InMemoryAuthorizationPolicyRepository {
            fail_writes: true,
            ..Default::default()
        });
        let service = AccountSecurityService::new(repository.clone());

        let error = service
            .set_authorization_ttl(scope.clone(), 30, Uuid::new_v4())
            .await
            .expect_err("storage failure must not become success");

        assert!(matches!(error, RepositoryError::Connection(_)));
        assert!(repository.get(&scope).await.unwrap().is_none());
        assert_eq!(*repository.writes.lock().expect("write fixture lock"), 0);
    }

    #[tokio::test]
    async fn should_return_policy_after_durable_aggregate_commits_without_synchronous_publish() {
        let repository = Arc::new(InMemoryAuthorizationPolicyRepository::default());
        let service = AccountSecurityService::new(repository);
        let tenant_id = Uuid::new_v4();
        let actor_session_id = Uuid::new_v4();

        let policy = service
            .set_authorization_ttl(scope(7, tenant_id), 30, actor_session_id)
            .await
            .expect("durable policy update must not depend on synchronous broker availability");

        assert_eq!(policy.scope.tenant_id, tenant_id);
        assert_eq!(policy.updated_by_session_id, actor_session_id);
    }

    #[tokio::test]
    async fn should_fill_and_invalidate_policy_cache_only_for_newer_scoped_versions() {
        let repository = Arc::new(InMemoryAuthorizationPolicyRepository::default());
        let cache = Arc::new(AuthorizationPolicyCache::default());
        let service = AccountSecurityService::new(repository).with_policy_cache(cache.clone());
        let tenant_id = Uuid::new_v4();
        let scope = scope(7, tenant_id);
        let policy = service
            .set_authorization_ttl(scope.clone(), 30, Uuid::new_v4())
            .await
            .expect("successful aggregate must populate the policy cache");

        assert_eq!(cache.get(&scope).expect("cached policy"), policy);
        cache.invalidate_if_version_at_most(&scope, policy.version - 1);
        assert!(
            cache.get(&scope).is_some(),
            "stale event must not evict cache"
        );
        cache.invalidate_if_version_at_most(&scope, policy.version);
        assert!(cache.get(&scope).is_none(), "newer event must evict cache");
    }
}
