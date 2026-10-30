//! Restored in migration S2: this contract only uses in-memory fakes; the upstream `sqlite-backend` gate
//! was incidental, so it now runs under the default PostgreSQL build.
#![cfg(feature = "diesel-backend")]

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use actix_web::{test, web, App};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use mp_server::monitoring::SystemMetrics;
use mp_server::repository::{
    AuthorizationPolicyEventOutboxEntity, AuthorizationPolicyEventOutboxRepository,
    AuthorizationPolicyEventOutboxStatus, AuthorizationPolicyScope, RepositoryError,
};
use mp_server::services::{
    AuthorizationPolicyEventOutboxDispatcher, AuthorizationPolicyEventPublisher,
};
use mp_server::updates::types::UpdatesEvent;
use uuid::Uuid;

#[derive(Default)]
struct SharedLeaseRepository {
    events: Mutex<Vec<AuthorizationPolicyEventOutboxEntity>>,
}

#[async_trait]
impl AuthorizationPolicyEventOutboxRepository for SharedLeaseRepository {
    async fn list_by_policy(
        &self,
        _scope: &AuthorizationPolicyScope,
        _policy_version: i64,
    ) -> Result<Vec<AuthorizationPolicyEventOutboxEntity>, RepositoryError> {
        Ok(self.events.lock().unwrap().clone())
    }

    async fn claim_due(
        &self,
        owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthorizationPolicyEventOutboxEntity>, RepositoryError> {
        let mut events = self.events.lock().unwrap();
        let Some(event) = events.iter_mut().find(|event| {
            event.status == AuthorizationPolicyEventOutboxStatus::Pending
                || (event.status == AuthorizationPolicyEventOutboxStatus::Leased
                    && event.lease_expires_at.is_some_and(|expires| expires <= now))
        }) else {
            return Ok(Vec::new());
        };
        event.status = AuthorizationPolicyEventOutboxStatus::Leased;
        event.lease_owner = Some(owner.to_string());
        event.lease_token = Some(Uuid::new_v4());
        event.lease_expires_at = Some(now + chrono::Duration::from_std(lease_duration).unwrap());
        Ok(events.iter().take(limit).cloned().collect())
    }

    async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        owner: &str,
        token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        let mut events = self.events.lock().unwrap();
        let event = events
            .iter_mut()
            .find(|event| event.event_id == event_id)
            .ok_or_else(|| RepositoryError::NotFound("event".to_string()))?;
        if event.status != AuthorizationPolicyEventOutboxStatus::Leased
            || event.lease_owner.as_deref() != Some(owner)
            || event.lease_token.map(|value| value.to_string()).as_deref() != Some(token)
        {
            return Err(RepositoryError::Internal("stale lease".to_string()));
        }
        event.status = AuthorizationPolicyEventOutboxStatus::Pending;
        event.retry_count += 1;
        event.last_error = Some(error.to_string());
        event.next_attempt_at = next_attempt_at;
        event.lease_owner = None;
        event.lease_token = None;
        event.lease_expires_at = None;
        Ok(())
    }

    async fn mark_delivered(
        &self,
        event_id: Uuid,
        owner: &str,
        token: &str,
    ) -> Result<(), RepositoryError> {
        let mut events = self.events.lock().unwrap();
        let event = events
            .iter_mut()
            .find(|event| event.event_id == event_id)
            .ok_or_else(|| RepositoryError::NotFound("event".to_string()))?;
        if event.status != AuthorizationPolicyEventOutboxStatus::Leased
            || event.lease_owner.as_deref() != Some(owner)
            || event.lease_token.map(|value| value.to_string()).as_deref() != Some(token)
        {
            return Err(RepositoryError::Internal("stale lease".to_string()));
        }
        event.status = AuthorizationPolicyEventOutboxStatus::Delivered;
        event.delivered_at = Some(Utc::now());
        event.lease_owner = None;
        event.lease_token = None;
        event.lease_expires_at = None;
        Ok(())
    }
}

#[derive(Default)]
struct FakeRepository {
    events: Mutex<Vec<AuthorizationPolicyEventOutboxEntity>>,
}

#[async_trait]
impl AuthorizationPolicyEventOutboxRepository for FakeRepository {
    async fn list_by_policy(
        &self,
        _scope: &AuthorizationPolicyScope,
        _policy_version: i64,
    ) -> Result<Vec<AuthorizationPolicyEventOutboxEntity>, RepositoryError> {
        Ok(self.events.lock().unwrap().clone())
    }

    async fn claim_due(
        &self,
        owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthorizationPolicyEventOutboxEntity>, RepositoryError> {
        let mut events = self.events.lock().unwrap();
        let event = events
            .iter_mut()
            .find(|event| event.status == AuthorizationPolicyEventOutboxStatus::Pending)
            .ok_or_else(|| RepositoryError::NotFound("no pending event".to_string()))?;
        event.status = AuthorizationPolicyEventOutboxStatus::Leased;
        event.lease_owner = Some(owner.to_string());
        event.lease_token = Some(Uuid::new_v4());
        event.lease_expires_at = Some(now + chrono::Duration::from_std(lease_duration).unwrap());
        Ok(events.iter().take(limit).cloned().collect())
    }

    async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        _owner: &str,
        _token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        let mut events = self.events.lock().unwrap();
        let event = events
            .iter_mut()
            .find(|event| event.event_id == event_id)
            .unwrap();
        event.status = AuthorizationPolicyEventOutboxStatus::Pending;
        event.retry_count += 1;
        event.last_error = Some(error.to_string());
        event.next_attempt_at = next_attempt_at;
        event.lease_owner = None;
        event.lease_token = None;
        Ok(())
    }

    async fn mark_delivered(
        &self,
        event_id: Uuid,
        _owner: &str,
        _token: &str,
    ) -> Result<(), RepositoryError> {
        let mut events = self.events.lock().unwrap();
        let event = events
            .iter_mut()
            .find(|event| event.event_id == event_id)
            .unwrap();
        event.status = AuthorizationPolicyEventOutboxStatus::Delivered;
        event.delivered_at = Some(Utc::now());
        event.lease_owner = None;
        event.lease_token = None;
        Ok(())
    }
}

#[derive(Default)]
struct FakePublisher {
    fail: Mutex<bool>,
    published: Mutex<Vec<UpdatesEvent>>,
}

#[derive(Default)]
struct FlakyPublisher {
    attempts: AtomicUsize,
}

#[async_trait]
impl AuthorizationPolicyEventPublisher for FlakyPublisher {
    async fn publish(&self, _event: UpdatesEvent) -> Result<(), String> {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        if attempt == 0 {
            Err("transient broker outage".to_string())
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl AuthorizationPolicyEventPublisher for FakePublisher {
    async fn publish(&self, event: UpdatesEvent) -> Result<(), String> {
        if *self.fail.lock().unwrap() {
            return Err("broker unavailable".to_string());
        }
        self.published.lock().unwrap().push(event);
        Ok(())
    }
}

fn pending_event() -> AuthorizationPolicyEventOutboxEntity {
    AuthorizationPolicyEventOutboxEntity {
        event_id: Uuid::new_v4(),
        scope: AuthorizationPolicyScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 91,
        },
        policy_version: 2,
        status: AuthorizationPolicyEventOutboxStatus::Pending,
        retry_count: 0,
        next_attempt_at: Utc::now(),
        lease_owner: None,
        lease_token: None,
        lease_expires_at: None,
        last_error: None,
        delivered_at: None,
    }
}

#[tokio::test]
async fn should_publish_and_ack_when_policy_event_is_due() {
    let repository = Arc::new(FakeRepository::default());
    repository.events.lock().unwrap().push(pending_event());
    let publisher = Arc::new(FakePublisher::default());
    let dispatcher =
        AuthorizationPolicyEventOutboxDispatcher::new(repository.clone(), publisher.clone());

    assert_eq!(dispatcher.dispatch_due(Utc::now(), 1).await.unwrap(), 1);
    assert_eq!(publisher.published.lock().unwrap().len(), 1);
    assert_eq!(
        repository.events.lock().unwrap()[0].status,
        AuthorizationPolicyEventOutboxStatus::Delivered
    );
}

#[tokio::test]
async fn should_persist_retry_when_policy_event_publish_fails() {
    let repository = Arc::new(FakeRepository::default());
    repository.events.lock().unwrap().push(pending_event());
    let publisher = Arc::new(FakePublisher::default());
    *publisher.fail.lock().unwrap() = true;
    let dispatcher = AuthorizationPolicyEventOutboxDispatcher::new(repository.clone(), publisher);

    assert_eq!(dispatcher.dispatch_due(Utc::now(), 1).await.unwrap(), 0);
    let event = &repository.events.lock().unwrap()[0];
    assert_eq!(event.status, AuthorizationPolicyEventOutboxStatus::Pending);
    assert_eq!(event.retry_count, 1);
    assert_eq!(event.last_error.as_deref(), Some("broker unavailable"));
}

#[tokio::test]
async fn should_allow_only_one_node_to_claim_shared_policy_event() {
    let repository = Arc::new(SharedLeaseRepository::default());
    repository.events.lock().unwrap().push(pending_event());
    let publisher = Arc::new(FakePublisher::default());
    let node_a = AuthorizationPolicyEventOutboxDispatcher::new_with_lease_owner(
        repository.clone(),
        publisher.clone(),
        "node-a",
    );
    let node_b = AuthorizationPolicyEventOutboxDispatcher::new_with_lease_owner(
        repository.clone(),
        publisher,
        "node-b",
    );

    assert_eq!(node_a.dispatch_due(Utc::now(), 1).await.unwrap(), 1);
    assert_eq!(node_b.dispatch_due(Utc::now(), 1).await.unwrap(), 0);
    assert_eq!(repository.events.lock().unwrap()[0].retry_count, 0);
    assert_eq!(
        repository.events.lock().unwrap()[0].status,
        AuthorizationPolicyEventOutboxStatus::Delivered
    );
}

#[tokio::test]
async fn should_recover_after_transient_publish_failure_until_shutdown() {
    let repository = Arc::new(SharedLeaseRepository::default());
    repository.events.lock().unwrap().push(pending_event());
    let publisher = Arc::new(FlakyPublisher::default());
    let dispatcher = AuthorizationPolicyEventOutboxDispatcher::new_with_lease_owner(
        repository.clone(),
        publisher.clone(),
        "node-recovery",
    )
    .with_retry_delay(Duration::from_millis(1));
    let (shutdown_tx, shutdown_rx) = tokio::sync::broadcast::channel(1);
    let worker = tokio::spawn(async move {
        dispatcher
            .run_until_shutdown(shutdown_rx, Duration::from_millis(1), 1)
            .await;
    });

    tokio::time::sleep(Duration::from_millis(25)).await;
    shutdown_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), worker)
        .await
        .expect("dispatcher must stop after shutdown")
        .expect("dispatcher task must not panic");

    assert!(publisher.attempts.load(Ordering::SeqCst) >= 2);
    assert_eq!(
        repository.events.lock().unwrap()[0].status,
        AuthorizationPolicyEventOutboxStatus::Delivered
    );
}

#[tokio::test]
async fn should_record_low_cardinality_metrics_when_policy_event_delivery_retries_and_recovers() {
    let repository = Arc::new(SharedLeaseRepository::default());
    repository.events.lock().unwrap().push(pending_event());
    let publisher = Arc::new(FlakyPublisher::default());
    let metrics = Arc::new(SystemMetrics::default());
    let dispatcher = AuthorizationPolicyEventOutboxDispatcher::new_with_lease_owner(
        repository.clone(),
        publisher,
        "node-observability",
    )
    .with_retry_delay(Duration::from_millis(1))
    .with_system_metrics(metrics.clone());

    assert_eq!(dispatcher.dispatch_due(Utc::now(), 1).await.unwrap(), 0);
    tokio::time::sleep(Duration::from_millis(2)).await;
    assert_eq!(dispatcher.dispatch_due(Utc::now(), 1).await.unwrap(), 1);

    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(metrics.clone()))
            .configure(mp_server::monitoring::configure),
    )
    .await;
    let response =
        test::call_service(&app, test::TestRequest::get().uri("/metrics").to_request()).await;
    let output =
        String::from_utf8(test::read_body(response).await.to_vec()).expect("metrics response utf8");
    assert!(output.contains("authorization_policy_event_outbox_dispatch_runs_total 2"));
    assert!(output.contains("authorization_policy_event_outbox_claimed_total 2"));
    assert!(output.contains("authorization_policy_event_outbox_delivered_total 1"));
    assert!(output.contains("authorization_policy_event_outbox_failures_total 1"));
    assert!(output.contains("authorization_policy_event_outbox_last_success_timestamp_seconds"));
    assert!(
        !output.contains("tenant_id")
            && !output.contains("app_id")
            && !output.contains("user_id")
            && !output.contains("request_id"),
        "policy-event dispatcher metrics must not expose scope or request labels"
    );
}
