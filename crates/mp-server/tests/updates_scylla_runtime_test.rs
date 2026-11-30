#![cfg(feature = "scylla-backend")]

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use im_protocol::protocol::UkUpdate;
use mp_server::repository::DevicePushProvider;
use mp_server::updates::backends::scylla_backend::{
    ensure_updates_schema, updates_schema_cql_statements, ScyllaUpdatesBackend,
    DEFAULT_UPDATES_SCYLLA_KEYSPACE,
};
use mp_server::updates::push::{
    test_resolved_device_push_token, ExternalPushFailureRecord, ExternalPushFailureStatus,
    ExternalPushFailureStore, ExternalPushProvider, ExternalPushRetryWorker,
    ExternalPushRetryWorkerConfig, ExternalPushTokenResolver, InMemoryExternalPushTokenResolver,
    PushPayload, PushResult,
};
use mp_server::updates::traits::cleanup::CleanupTaskStore;
use mp_server::updates::traits::counters::{
    AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
};
use mp_server::updates::traits::delivery_msg_id_map::{
    DeliveryMsgIdMapStore, DeliveryMsgIdMapping,
};
use mp_server::updates::traits::event_dedup::EventDedupStore;
use mp_server::updates::traits::message_stores::{
    ChannelMessageStore, PtsMessageStore, QtsMessageStore,
};
use mp_server::updates::traits::push_progress::DevicePushProgress;
use mp_server::updates::traits::seq_queue::SeqQueueStore;
use mp_server::updates::types::{TaskStatus, UpdateMessage, UpdatePartitionKey};
use scylla::client::execution_profile::ExecutionProfile;
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use scylla::statement::{Consistency, SerialConsistency};

#[derive(Debug)]
struct RecordingProvider {
    calls: AtomicUsize,
}

#[async_trait]
impl ExternalPushProvider for RecordingProvider {
    fn name(&self) -> &str {
        "fcm"
    }

    async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
        self.calls.fetch_add(1, Ordering::Relaxed);
        PushResult::Sent
    }

    fn is_available(&self) -> bool {
        true
    }
}

fn updates_scylla_contact_points() -> Option<String> {
    match std::env::var("UPDATES_SCYLLA_CONTACT_POINTS")
        .or_else(|_| std::env::var("UPDATES_SCYLLA_URL"))
    {
        Ok(value) if !value.trim().is_empty() => Some(value),
        _ => {
            eprintln!(
                "skip real scylla updates runtime test: UPDATES_SCYLLA_CONTACT_POINTS is not set"
            );
            None
        }
    }
}

fn updates_scylla_keyspace() -> String {
    std::env::var("UPDATES_SCYLLA_KEYSPACE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_UPDATES_SCYLLA_KEYSPACE.to_string())
}

fn unique_suffix(test_name: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before epoch")
        .as_nanos();
    format!("{test_name}_{nanos}")
}

fn unique_i64() -> i64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before epoch")
        .as_nanos();
    (nanos % 9_000_000_000_000) as i64
}

fn runtime_message(
    app_id: i64,
    channel_id: Option<i64>,
    user_id: i64,
    device_id: i64,
    pts: i64,
    qts: i64,
    seq: i64,
    pts_count: i32,
    qts_count: i32,
    target_device_id: Option<i64>,
    account_seq: Option<i64>,
    delivery_seq: Option<i64>,
    event_id: &str,
) -> UpdateMessage {
    UpdateMessage {
        app_id,
        channel_id,
        user_id,
        device_id,
        pts,
        qts,
        seq,
        pts_count,
        qts_count,
        target_device_id,
        account_seq,
        delivery_seq,
        event_id: Some(event_id.to_string()),
        update: UkUpdate { kind: None },
    }
}

async fn scylla_session() -> Option<(Arc<Session>, String)> {
    let contact_points = updates_scylla_contact_points()?;
    let nodes: Vec<&str> = contact_points
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect();
    if nodes.is_empty() {
        eprintln!("skip real scylla updates runtime test: contact points are empty");
        return None;
    }

    let runtime_profile = ExecutionProfile::builder()
        .consistency(Consistency::LocalOne)
        .serial_consistency(Some(SerialConsistency::LocalSerial))
        .build();
    let mut builder = SessionBuilder::new()
        .known_nodes(&nodes)
        .default_execution_profile_handle(runtime_profile.into_handle());
    if let Some(translator) = scylla_address_translator(&nodes) {
        builder = builder.address_translator(Arc::new(translator));
    }
    let session = builder
        .build()
        .await
        .expect("UPDATES_SCYLLA_CONTACT_POINTS is set but Scylla session failed");
    let keyspace = updates_scylla_keyspace();
    ensure_updates_schema(&session, &keyspace)
        .await
        .expect("ensure updates scylla schema");
    Some((Arc::new(session), keyspace))
}

async fn scylla_backend() -> Option<ScyllaUpdatesBackend> {
    let (session, keyspace) = scylla_session().await?;
    Some(ScyllaUpdatesBackend::new(session, keyspace).expect("create scylla updates backend"))
}

/// Exercises legacy import, atomic ownership, retries and retention on a real CQL server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scylla_cleanup_imports_legacy_rows_and_claims_each_attempt_once() {
    let Some((session, _)) = scylla_session().await else {
        return;
    };
    let keyspace = format!("mp_cleanup_{}", uuid::Uuid::new_v4().simple());
    session.query_unpaged(
        format!("CREATE KEYSPACE {keyspace} WITH replication = {{'class': 'SimpleStrategy', 'replication_factor': 1}}"),
        (),
    ).await.unwrap();
    let cleanup_prefix = format!("CREATE TABLE IF NOT EXISTS {keyspace}.cleanup_tasks");
    for ddl in updates_schema_cql_statements(&keyspace)
        .unwrap()
        .into_iter()
        .filter(|statement| statement.starts_with(&cleanup_prefix))
    {
        session.query_unpaged(ddl, ()).await.unwrap();
    }
    let primary = ScyllaUpdatesBackend::new(session.clone(), &keyspace).unwrap();
    let error = primary
        .pending_tasks(7, 1)
        .expect_err("the copy must complete before polling");
    assert!(error
        .to_string()
        .contains("cleanup legacy copy has not completed"));
    let created = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let partition = UpdatePartitionKey::Device {
        app_id: 91,
        user_id: 17,
        device_id: 32,
    };
    for (status, id, completed) in [
        ("pending", "legacy", None),
        ("pending", "finished", None),
        ("completed", "finished", Some(1_700_000_001_i64)),
    ] {
        session.query_unpaged(
            format!("INSERT INTO {keyspace}.cleanup_tasks (status, created_at, id, partition_key, task_type, shard_id, parameters, retry_count, scheduled_at, completed_at)
                VALUES (?, ?, ?, ?, 'qts_device_logout', 7, '{{}}', 0, 0, ?)"),
            (status, created, id, partition.to_db_key(), completed),
        ).await.unwrap();
    }

    ensure_updates_schema(&session, &keyspace).await.unwrap();
    let (other_session, _) = scylla_session().await.expect("open another driver session");
    let secondary = ScyllaUpdatesBackend::new(other_session, &keyspace).unwrap();
    let snapshot = primary.get_by_id("legacy").unwrap().expect("imported task");
    assert_eq!(snapshot.created_at, created.timestamp());
    assert_eq!(snapshot.partition, partition);
    assert_eq!(
        secondary.get_by_id("finished").unwrap().unwrap().status,
        TaskStatus::Completed
    );
    assert_eq!(primary.pending_tasks(7, 1).unwrap()[0].id, snapshot.id);
    assert_eq!(
        secondary.count_by_status(7, TaskStatus::Pending).unwrap(),
        1
    );

    let start = Arc::new(std::sync::Barrier::new(2));
    let claim = |worker: ScyllaUpdatesBackend| {
        let start = start.clone();
        let snapshot = snapshot.clone();
        tokio::spawn(async move {
            start.wait();
            worker.claim_pending(&snapshot).unwrap()
        })
    };
    let (left, right) = tokio::join!(claim(primary.clone()), claim(secondary.clone()));
    assert_ne!(
        left.unwrap(),
        right.unwrap(),
        "one worker must own the attempt"
    );
    secondary.save_task(snapshot.clone()).unwrap();
    assert_eq!(
        primary.get_by_id("legacy").unwrap().unwrap().status,
        TaskStatus::Running
    );

    primary
        .update_status("legacy", TaskStatus::Failed, Some("attempt failed".into()))
        .unwrap();
    let failed = secondary.get_by_id("legacy").unwrap().unwrap();
    assert_eq!(secondary.get_failed_tasks(7, 1).unwrap()[0].retry_count, 0);
    assert!(primary.requeue_failed(&failed, 1).unwrap());
    assert!(!secondary.requeue_failed(&failed, 1).unwrap());
    assert!(!secondary.claim_pending(&snapshot).unwrap());
    let retried = secondary.get_by_id("legacy").unwrap().unwrap();
    assert_eq!(retried.retry_count, 1);
    assert_eq!(retried.started_at, None);
    assert_eq!(retried.completed_at, None);
    assert_eq!(retried.error_message, None);
    primary.update_shard_id("legacy", 8).unwrap();
    assert!(!secondary.claim_pending(&retried).unwrap());
    let moved = secondary.get_by_id("legacy").unwrap().unwrap();
    assert_eq!(moved.shard_id, 8);
    assert!(secondary.claim_pending(&moved).unwrap());
    secondary
        .update_status("legacy", TaskStatus::Failed, None)
        .unwrap();
    assert!(!primary
        .requeue_failed(&primary.get_by_id("legacy").unwrap().unwrap(), 1)
        .unwrap());
    primary
        .update_status("legacy", TaskStatus::Completed, None)
        .unwrap();
    assert_eq!(primary.delete_completed_before(i64::MAX).unwrap(), 2);
    assert!(secondary.get_by_id("legacy").unwrap().is_none());

    // Replaying a legacy copy cannot resurrect rows pruned by the canonical store.
    session
        .query_unpaged(
            format!("DELETE FROM {keyspace}.cleanup_tasks_migration WHERE version = 1"),
            (),
        )
        .await
        .unwrap();
    ensure_updates_schema(&session, &keyspace).await.unwrap();
    let restarted = ScyllaUpdatesBackend::new(session.clone(), &keyspace).unwrap();
    assert!(restarted.get_by_id("legacy").unwrap().is_none());
    assert!(restarted.get_by_id("finished").unwrap().is_none());

    let fresh = mp_server::updates::types::CleanupTask {
        id: "fresh".into(),
        ..snapshot.clone()
    };
    restarted.save_task(fresh).unwrap();
    restarted.delete_task("fresh").unwrap();
    let rows = session
        .query_unpaged(
            format!("SELECT id FROM {keyspace}.cleanup_tasks_by_id WHERE id = 'fresh'"),
            (),
        )
        .await
        .unwrap()
        .into_rows_result()
        .unwrap();
    assert_eq!(rows.maybe_first_row::<(String,)>().unwrap(), None);
    let next = mp_server::updates::types::CleanupTask {
        created_at: snapshot.created_at + 1,
        ..snapshot
    };
    restarted.save_task(next).unwrap();
    assert_eq!(
        restarted.get_by_id("legacy").unwrap().unwrap().status,
        TaskStatus::Pending
    );
    restarted.delete_task("legacy").unwrap();
    assert!(restarted.get_by_id("legacy").unwrap().is_none());
    session
        .query_unpaged(format!("DROP KEYSPACE {keyspace}"), ())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "slow: manual timeout diagnosis for real Scylla runtime"]
async fn scylla_runtime_timeout_diagnostic_skips_without_env() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };

    let version = session
        .query_unpaged("SELECT release_version FROM system.local", ())
        .await
        .expect("system.local query should reach Scylla")
        .into_rows_result()
        .expect("system.local rows")
        .maybe_first_row::<(String,)>()
        .expect("system.local first row")
        .map(|(release_version,)| release_version)
        .unwrap_or_else(|| "unknown".to_string());
    eprintln!("scylla diagnostic: system.local release_version={version}");

    let bare_event_id = format!("event-{}", unique_suffix("bare_lwt"));
    let lwt_query = format!(
        "INSERT INTO {keyspace}.event_dedup (event_id, expires_at, created_at) \
         VALUES (?, ?, ?) IF NOT EXISTS"
    );
    let applied = session
        .query_unpaged(
            lwt_query.as_str(),
            (bare_event_id.as_str(), 2_000i64, 1_000i64),
        )
        .await
        .expect("bare event_dedup LWT should return")
        .into_rows_result()
        .expect("bare event_dedup LWT rows")
        .maybe_first_row::<(bool, Option<String>, Option<i64>, Option<i64>)>()
        .expect("bare event_dedup LWT first row")
        .map(|(applied, _, _, _)| applied)
        .unwrap_or(false);
    eprintln!("scylla diagnostic: bare event_dedup LWT applied={applied}");
    assert!(applied, "bare event_dedup LWT first insert must apply");

    let backend = ScyllaUpdatesBackend::new(session, keyspace).expect("create scylla backend");
    let backend_event_id = format!("event-{}", unique_suffix("backend_claim"));
    assert!(
        backend
            .claim_event(&backend_event_id, 2_000)
            .expect("backend claim_event should return"),
        "backend claim_event first insert must apply"
    );
    eprintln!("scylla diagnostic: backend claim_event applied=true");
}

fn scylla_address_translator(nodes: &[&str]) -> Option<HashMap<SocketAddr, SocketAddr>> {
    if let Some(rules) = explicit_scylla_address_translation() {
        return Some(rules);
    }

    let [single_node] = nodes else {
        return None;
    };
    let contact = parse_scylla_socket_addr(single_node)?;
    if !contact.ip().is_loopback() {
        return None;
    }

    // Docker-published Scylla nodes often broadcast container-network RPC
    // addresses that the host-side driver cannot dial. In single-contact-point
    // tests, keep all peer connections on the published local endpoint; that
    // node can still coordinate requests inside the Scylla cluster.
    let mut rules = HashMap::from([(contact, contact)]);
    for last_octet in 1..=254 {
        let private = SocketAddr::from(([172, 16, 0, last_octet], 9042));
        rules.insert(private, contact);
    }
    for last_octet in 1..=254 {
        let private = SocketAddr::from(([172, 17, 0, last_octet], 9042));
        rules.insert(private, contact);
    }
    for last_octet in 1..=254 {
        let private = SocketAddr::from(([172, 18, 0, last_octet], 9042));
        rules.insert(private, contact);
    }
    for last_octet in 1..=254 {
        let private = SocketAddr::from(([172, 19, 0, last_octet], 9042));
        rules.insert(private, contact);
    }
    for last_octet in 1..=254 {
        let private = SocketAddr::from(([172, 20, 0, last_octet], 9042));
        rules.insert(private, contact);
    }
    Some(rules)
}

fn explicit_scylla_address_translation() -> Option<HashMap<SocketAddr, SocketAddr>> {
    let raw = std::env::var("UPDATES_SCYLLA_ADDRESS_TRANSLATION").ok()?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }

    let mut rules = HashMap::new();
    for rule in raw
        .split(',')
        .map(str::trim)
        .filter(|rule| !rule.is_empty())
    {
        let (from, to) = rule
            .split_once('=')
            .unwrap_or_else(|| panic!("invalid UPDATES_SCYLLA_ADDRESS_TRANSLATION rule: {rule}"));
        let from = parse_scylla_socket_addr(from)
            .unwrap_or_else(|| panic!("invalid UPDATES_SCYLLA_ADDRESS_TRANSLATION source: {from}"));
        let to = parse_scylla_socket_addr(to)
            .unwrap_or_else(|| panic!("invalid UPDATES_SCYLLA_ADDRESS_TRANSLATION target: {to}"));
        rules.insert(from, to);
    }

    if rules.is_empty() {
        None
    } else {
        Some(rules)
    }
}

fn parse_scylla_socket_addr(value: &str) -> Option<SocketAddr> {
    if let Ok(addr) = value.parse::<SocketAddr>() {
        return Some(addr);
    }
    let (host, port) = value.rsplit_once(':')?;
    let ip = host.parse::<IpAddr>().ok()?;
    let port = port.parse::<u16>().ok()?;
    Some(SocketAddr::new(ip, port))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_event_dedup_store_claims_event_once_skips_without_env() {
    let Some(backend) = scylla_backend().await else {
        return;
    };
    let event_id = format!("event-{}", unique_suffix("claim"));

    assert!(
        backend.claim_event(&event_id, 2_000).expect("claim first"),
        "first claim must win"
    );
    assert!(
        !backend
            .claim_event(&event_id, 2_000)
            .expect("claim duplicate"),
        "duplicate claim must be rejected by LWT"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_event_dedup_store_gc_removes_expired_records_skips_without_env() {
    let Some(backend) = scylla_backend().await else {
        return;
    };
    let expired_event_id = format!("event-{}", unique_suffix("expired"));
    let active_event_id = format!("event-{}", unique_suffix("active"));

    assert!(
        backend
            .claim_event(&expired_event_id, 100)
            .expect("claim expired event"),
        "expired event first claim must win"
    );
    assert!(
        backend
            .claim_event(&active_event_id, 300)
            .expect("claim active event"),
        "active event first claim must win"
    );

    assert_eq!(
        backend
            .delete_expired_events(200)
            .expect("delete expired events"),
        1,
        "only expired events should be removed"
    );
    assert!(
        backend
            .claim_event(&expired_event_id, 300)
            .expect("claim expired event after gc"),
        "expired event should be claimable after GC"
    );
    assert!(
        !backend
            .claim_event(&active_event_id, 300)
            .expect("claim active event after gc"),
        "active event should remain deduplicated"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_advance_pts_qts_and_push_progress_are_monotonic_skips_without_env() {
    let Some(backend) = scylla_backend().await else {
        return;
    };
    let suffix = unique_i64();
    let user_key = UpdatePartitionKey::User {
        app_id: 91,
        user_id: suffix,
    };
    let device_key = UpdatePartitionKey::Device {
        app_id: 91,
        user_id: suffix,
        device_id: suffix.saturating_add(1),
    };

    assert_eq!(backend.advance_pts(user_key, 3).expect("advance pts"), 3);
    assert_eq!(
        backend.advance_pts(user_key, 2).expect("advance pts again"),
        5
    );
    assert_eq!(backend.advance_qts(device_key, 4).expect("advance qts"), 4);
    assert_eq!(
        backend
            .advance_qts(device_key, 1)
            .expect("advance qts again"),
        5
    );

    assert_eq!(
        backend
            .advance_last_pushed_seq(device_key, 10)
            .expect("advance push progress"),
        10
    );
    assert_eq!(
        backend
            .advance_last_pushed_seq(device_key, 9)
            .expect("stale push progress ack must not regress"),
        10
    );
    assert_eq!(
        backend
            .get_last_pushed_seq(device_key)
            .expect("read push progress"),
        10
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_delivery_msg_id_map_round_trip_skips_without_env() {
    let Some(backend) = scylla_backend().await else {
        return;
    };
    let suffix = unique_i64();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before epoch")
        .as_secs() as i64;
    let active = DeliveryMsgIdMapping {
        app_id: 91,
        user_id: suffix,
        device_id: suffix.saturating_add(1),
        msg_id: suffix.saturating_add(2),
        delivery_seq: 33,
        created_at: now,
        expires_at: now + 300,
    };
    let expired = DeliveryMsgIdMapping {
        msg_id: suffix.saturating_add(3),
        delivery_seq: 34,
        created_at: now - 300,
        expires_at: now - 1,
        ..active
    };

    assert!(
        backend
            .get_mapping(
                active.app_id,
                active.user_id,
                active.device_id,
                active.msg_id
            )
            .expect("get missing mapping")
            .is_none(),
        "mapping should not exist before insert"
    );
    backend.put_mapping(active).expect("put active mapping");
    backend.put_mapping(expired).expect("put expired mapping");

    assert_eq!(
        backend
            .get_mapping(
                active.app_id,
                active.user_id,
                active.device_id,
                active.msg_id
            )
            .expect("get active mapping"),
        Some(active)
    );
    assert!(
        backend
            .delete_expired_mappings(now)
            .expect("delete expired mappings")
            >= 1,
        "expired mapping should be deleted"
    );
    assert!(
        backend
            .get_mapping(
                expired.app_id,
                expired.user_id,
                expired.device_id,
                expired.msg_id
            )
            .expect("get expired mapping")
            .is_none(),
        "expired mapping should not be returned after GC"
    );

    backend
        .delete_mapping(
            active.app_id,
            active.user_id,
            active.device_id,
            active.msg_id,
        )
        .expect("delete active mapping");
    assert!(
        backend
            .get_mapping(
                active.app_id,
                active.user_id,
                active.device_id,
                active.msg_id
            )
            .expect("get deleted mapping")
            .is_none(),
        "deleted mapping should not be returned"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_four_layer_fields_round_trip_skips_without_env() {
    let Some(backend) = scylla_backend().await else {
        return;
    };
    let suffix = unique_i64();
    let app_id = 91;
    let user_id = suffix;
    let device_id = suffix.saturating_add(1);
    let channel_id = suffix.saturating_add(2);
    let user_key = UpdatePartitionKey::User { app_id, user_id };
    let device_key = UpdatePartitionKey::Device {
        app_id,
        user_id,
        device_id,
    };
    let channel_key = UpdatePartitionKey::Channel { app_id, channel_id };
    let suffix_text = unique_suffix("four_layer");

    let pts = runtime_message(
        app_id,
        None,
        user_id,
        0,
        10,
        0,
        101,
        3,
        0,
        None,
        Some(201),
        None,
        &format!("scylla-pts-{suffix_text}"),
    );
    let qts = runtime_message(
        app_id,
        None,
        user_id,
        device_id,
        0,
        12,
        102,
        0,
        4,
        Some(device_id),
        Some(202),
        None,
        &format!("scylla-qts-{suffix_text}"),
    );
    let channel = runtime_message(
        app_id,
        Some(channel_id),
        0,
        device_id,
        20,
        0,
        0,
        2,
        0,
        None,
        None,
        None,
        &format!("scylla-channel-{suffix_text}"),
    );
    let seq = runtime_message(
        app_id,
        None,
        user_id,
        device_id,
        0,
        0,
        999,
        0,
        0,
        Some(device_id),
        None,
        Some(30),
        &format!("scylla-seq-{suffix_text}"),
    );

    backend
        .append_pts_message(user_key, pts.clone())
        .expect("append pts");
    backend
        .append_qts_message(device_key, qts.clone())
        .expect("append qts");
    backend
        .append_channel_message(channel_key, channel.clone())
        .expect("append channel");
    backend
        .enqueue(device_key, seq.clone())
        .expect("enqueue seq");

    let stored_pts = backend
        .list_pts_messages_since(user_key, 0)
        .expect("list pts");
    assert_eq!(stored_pts.len(), 1);
    assert_eq!(stored_pts[0].pts, 10);
    assert_eq!(stored_pts[0].pts_count, 3);
    assert_eq!(stored_pts[0].account_seq, Some(201));
    assert_eq!(stored_pts[0].delivery_seq, None);
    assert_eq!(stored_pts[0].event_id.as_deref(), pts.event_id.as_deref());

    let stored_qts = backend
        .list_qts_messages_since(device_key, 0)
        .expect("list qts");
    assert_eq!(stored_qts.len(), 1);
    assert_eq!(stored_qts[0].qts, 12);
    assert_eq!(stored_qts[0].qts_count, 4);
    assert_eq!(stored_qts[0].target_device_id, Some(device_id));
    assert_eq!(stored_qts[0].account_seq, Some(202));
    assert_eq!(stored_qts[0].event_id.as_deref(), qts.event_id.as_deref());

    let stored_channel = backend
        .list_channel_messages_since(channel_key, 0)
        .expect("list channel");
    assert_eq!(stored_channel.len(), 1);
    assert_eq!(stored_channel[0].channel_id, Some(channel_id));
    assert_eq!(stored_channel[0].pts, 20);
    assert_eq!(stored_channel[0].pts_count, 2);
    assert_eq!(
        stored_channel[0].event_id.as_deref(),
        channel.event_id.as_deref()
    );

    let stored_seq = backend.get_after(device_key, 29, 10).expect("get seq");
    assert_eq!(stored_seq.len(), 1);
    assert_eq!(stored_seq[0].seq, 999);
    assert_eq!(stored_seq[0].target_device_id, Some(device_id));
    assert_eq!(stored_seq[0].delivery_seq, Some(30));
    assert_eq!(stored_seq[0].event_id.as_deref(), seq.event_id.as_deref());

    // The limit applies to live rows after the delivery cursor, even when
    // older retained rows or a legacy clustering position precede the page.
    for position in [25, 26, 31] {
        let mut row = seq.clone();
        row.seq = position;
        row.delivery_seq = Some(position);
        row.event_id = Some(format!("scylla-seq-{suffix_text}-{position}"));
        backend.enqueue(device_key, row).unwrap();
    }
    let page = backend.get_after(device_key, 29, 2).unwrap();
    assert_eq!(
        page.iter().map(|row| row.delivery_seq).collect::<Vec<_>>(),
        [Some(30), Some(31)]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_account_seq_and_delivery_seq_are_independent_counters_skips_without_env() {
    let Some(backend) = scylla_backend().await else {
        return;
    };
    assert_scylla_account_and_delivery_seq_are_independent(&backend);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_account_seq_and_delivery_seq_are_independent_counters_requires_runtime() {
    let backend = scylla_backend()
        .await
        .expect("UPDATES_SCYLLA_CONTACT_POINTS must be set and Scylla reachable for R5 runtime");
    assert_scylla_account_and_delivery_seq_are_independent(&backend);
}

/// Runs the protocol server's real factory inside an isolated current-thread runtime.
#[tokio::test(flavor = "current_thread")]
async fn scylla_updates_factory_keeps_the_driver_running_after_startup() {
    use im_protocol::server::InMemoryServerStorage;
    use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
    use mp_server::messaging::protocol_storage::SharedServerStorage;
    use mp_server::updates::backends::UpdatesStorageRuntime;

    updates_scylla_contact_points().expect("the Scylla factory requires a live test server");
    const CHILD_ENV: &str = "MP_TEST_SCYLLA_UPDATES_FACTORY_CHILD";
    if std::env::var_os(CHILD_ENV).is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "scylla_updates_factory_keeps_the_driver_running_after_startup",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .env("UPDATES_STORAGE_BACKEND", "scylladb")
            .env("UPDATES_EVENT_BUS_BACKEND", "basu")
            .output()
            .expect("start protocol server fixture process");
        assert!(
            result.status.success(),
            "protocol server fixture failed: {}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr),
        );
        return;
    }
    let partition = UpdatePartitionKey::User {
        app_id: 98_002,
        user_id: unique_i64(),
    };
    let open = || async {
        let storage = Arc::new(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        )));
        let server = ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
            .await
            .expect("start the Scylla protocol server");
        let updates = server.updates_manager();
        assert_eq!(
            updates.backend_selection().storage,
            UpdatesStorageRuntime::ScyllaDb
        );
        updates
            .trait_bundle()
            .expect("Scylla factory must expose the persisted Updates backend")
            .account_seq_counter
    };

    let counter = open().await;
    assert_eq!(counter.next_account_seq(partition).unwrap(), 1);
    drop(counter);

    let reopened = open().await;
    assert_eq!(reopened.current_account_seq(partition).unwrap(), 1);
    assert_eq!(reopened.next_account_seq(partition).unwrap(), 2);
    std::thread::spawn(move || {
        assert_eq!(reopened.current_account_seq(partition).unwrap(), 2);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            assert_eq!(reopened.next_account_seq(partition).unwrap(), 3);
            drop(reopened);
        });
    })
    .join()
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_external_push_failure_store_round_trips_requires_runtime() {
    let backend = scylla_backend().await.expect(
        "UPDATES_SCYLLA_CONTACT_POINTS must be set and Scylla reachable for external push failure runtime",
    );
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before epoch")
        .as_secs() as i64;
    let suffix = unique_i64();
    let mut record = ExternalPushFailureRecord::terminal(
        76_001,
        suffix,
        vec![suffix.saturating_add(1)],
        Some(suffix.saturating_add(1)),
        mp_server::updates::types::PushType::Realtime,
        "fcm",
        "initial_provider_error",
        now,
        "initial_failure",
    );
    record.status = ExternalPushFailureStatus::Pending;
    record.next_retry_at = Some(now);
    record.next_retry_at_or_status = format!("pending:{now}");
    let failure_key = record.failure_key();

    backend.save_failure(record).expect("save pending failure");
    assert_eq!(backend.len().expect("count failures"), 1);
    assert_eq!(backend.list_due(now, 10).expect("list due").len(), 1);
    assert!(
        backend
            .claim_retrying(&failure_key, 0, 1, now + 60)
            .expect("claim pending failure"),
        "first LWT claim must win"
    );
    assert!(
        !backend
            .claim_retrying(&failure_key, 0, 1, now + 60)
            .expect("reject stale LWT claim"),
        "stale claim must be rejected"
    );
    assert!(backend
        .list_due(now + 59, 10)
        .expect("retrying failure is not due before its lease expires")
        .is_empty());

    backend
        .reschedule_pending(&failure_key, 1, now + 120, "provider_unavailable")
        .expect("reschedule failure");
    assert!(backend
        .list_due(now + 119, 10)
        .expect("future retry is not due")
        .is_empty());
    assert_eq!(
        backend
            .list_due(now + 120, 10)
            .expect("rescheduled retry is due")
            .len(),
        1
    );

    backend
        .mark_retrying(&failure_key, 2, now + 180)
        .expect("mark retrying failure");
    assert!(backend
        .list_due(now + 179, 10)
        .expect("mark retrying failure is not due before its lease expires")
        .is_empty());

    backend
        .mark_succeeded(&failure_key)
        .expect("mark failure succeeded");
    assert!(backend
        .list_due(now + 120, 10)
        .expect("succeeded failure is not due")
        .is_empty());
    let stored = backend.list_failures(10).expect("list failures");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].status, ExternalPushFailureStatus::Succeeded);
    assert_eq!(stored[0].attempt_count, 2);
    assert_eq!(stored[0].first_failed_at, now);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "slow: requires the task-owned Scylla runner; run with --ignored --exact"]
async fn scylla_external_push_retry_worker_persists_success_after_backend_reopen() {
    // given
    let backend = Arc::new(
        scylla_backend()
            .await
            .expect("UPDATES_SCYLLA_CONTACT_POINTS must be set and Scylla reachable"),
    );
    let suffix = unique_i64();
    let mut record = ExternalPushFailureRecord::terminal(
        76_101,
        suffix,
        vec![suffix.saturating_add(1)],
        Some(suffix.saturating_add(1)),
        mp_server::updates::types::PushType::Realtime,
        "fcm",
        "initial_provider_error",
        1_100,
        "initial_failure",
    );
    record.status = ExternalPushFailureStatus::Pending;
    record.next_retry_at = Some(1_100);
    record.next_retry_at_or_status = "pending:1100".to_string();
    let failure_key = record.failure_key();
    backend.save_failure(record).expect("save pending failure");

    let token_resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
    token_resolver.insert(test_resolved_device_push_token(
        76_101,
        suffix,
        suffix.saturating_add(1),
        DevicePushProvider::Fcm,
        "scylla-worker-token",
    ));
    let provider = Arc::new(RecordingProvider {
        calls: AtomicUsize::new(0),
    });
    let worker = ExternalPushRetryWorker::new(
        backend.clone() as Arc<dyn ExternalPushFailureStore>,
        token_resolver as Arc<dyn ExternalPushTokenResolver>,
        vec![provider.clone() as Arc<dyn ExternalPushProvider>],
        ExternalPushRetryWorkerConfig {
            batch_size: 10,
            max_attempts: 3,
            base_backoff_seconds: 60,
        },
    );

    // when
    let report = worker
        .run_once(1_100)
        .await
        .expect("run Scylla retry worker");

    // then
    assert_eq!(report.due, 1);
    assert_eq!(report.retrying, 1);
    assert_eq!(report.succeeded, 1);
    assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
    drop(worker);
    drop(backend);

    let reopened = scylla_backend()
        .await
        .expect("reopen Scylla updates backend");
    let stored = reopened
        .list_failures(20)
        .expect("list persisted retry result")
        .into_iter()
        .find(|stored| stored.failure_key() == failure_key)
        .expect("retry result should persist after reopen");
    assert_eq!(stored.status, ExternalPushFailureStatus::Succeeded);
    assert!(reopened
        .list_due(2_000, 20)
        .expect("list due after reopen")
        .into_iter()
        .all(|stored| stored.failure_key() != failure_key));
}

fn assert_scylla_account_and_delivery_seq_are_independent(backend: &ScyllaUpdatesBackend) {
    let suffix = unique_i64();
    let user_id = suffix;
    let device_id = suffix.saturating_add(7);
    let app_a = 98_000;
    let app_b = 98_001;
    let account_a = UpdatePartitionKey::User {
        app_id: app_a,
        user_id,
    };
    let account_b = UpdatePartitionKey::User {
        app_id: app_b,
        user_id,
    };
    let device_a = UpdatePartitionKey::Device {
        app_id: app_a,
        user_id,
        device_id,
    };

    assert_eq!(
        backend
            .next_account_seq(account_a)
            .expect("next account seq"),
        1
    );
    assert_eq!(
        backend
            .next_account_seq(account_a)
            .expect("next account seq again"),
        2
    );
    assert_eq!(
        backend
            .next_delivery_seq(device_a)
            .expect("next delivery seq"),
        1
    );
    assert_eq!(
        backend
            .current_seq(device_a)
            .expect("legacy seq must stay independent"),
        0
    );
    assert_eq!(
        backend
            .current_account_seq(account_b)
            .expect("different app_id account seq"),
        0,
        "app_id must isolate account_seq counters"
    );

    backend
        .reset_account_seq(account_a)
        .expect("reset account seq");
    assert_eq!(
        backend
            .current_account_seq(account_a)
            .expect("current account seq after reset"),
        0
    );
    assert_eq!(
        backend
            .current_delivery_seq(device_a)
            .expect("delivery seq survives account reset"),
        1
    );

    backend
        .reset_delivery_seq(device_a)
        .expect("reset delivery seq");
    assert_eq!(
        backend
            .current_delivery_seq(device_a)
            .expect("current delivery seq after reset"),
        0
    );
}
