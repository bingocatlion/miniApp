#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[allow(dead_code)]
#[path = "support/wire2_socket.rs"]
mod wire2_socket;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::{Connection, RunQueryDsl};
use im_protocol::protocol::{
    peer, uk_message, uk_update, MessageZymixCtor, Peer, PeerUserCtor, UkMessage, UkUpdate,
    UpdateNewMessageCtor,
};
use mp_im::updates::event_bus::dead_letter_store::DeadLetterReplayOutcome;
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::repository::DevicePushProvider;
use mp_server::updates::backends::diesel_pg_backend::DieselPgUpdatesBackend;
use mp_server::updates::backends::diesel_unified_backend::{
    DieselCountersFacade, DieselUpdatesBackend,
};
use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
use mp_server::updates::config::UpdatesPoolConfig;
use mp_server::updates::event_bus::dead_letter_store::{
    new_sql_store, DeadLetterRecord, DeadLetterStatus, DeadLetterStore,
};
use mp_server::updates::event_bus::{consumer::WriteEventConsumer, InMemoryBasuEventBus};
use mp_server::updates::push::{
    test_resolved_device_push_token, ExternalPushFailureRecord, ExternalPushFailureStatus,
    ExternalPushFailureStore, ExternalPushProvider, ExternalPushRetryWorker,
    ExternalPushRetryWorkerConfig, ExternalPushTokenResolver, InMemoryExternalPushTokenResolver,
    PushPayload, PushResult,
};
use mp_server::updates::traits::cleanup::CleanupTaskStore;
use mp_server::updates::traits::counters::{PtsCounter, QtsCounter};
use mp_server::updates::traits::delivery_msg_id_map::{
    DeliveryMsgIdMapStore, DeliveryMsgIdMapping,
};
use mp_server::updates::traits::event_bus::UpdatesEventProducer;
use mp_server::updates::traits::event_dedup::EventDedupStore;
use mp_server::updates::traits::message_stores::{
    ChannelMessageStore, PtsMessageStore, QtsMessageStore,
};
use mp_server::updates::traits::push_progress::DevicePushProgress;
use mp_server::updates::traits::seq_queue::SeqQueueStore;
use mp_server::updates::types::{
    CleanupTask, CleanupTaskType, PushNotification, PushType, TaskStatus, UpdateMessage,
    UpdatePartitionKey, UpdatesEvent,
};

/// Protocol apps the cases below write under; IM rows need a tenant-bound app (S4-C02).
const TEST_APPS: [i64; 5] = [90_000, 91_000, 92_000, 93_000, 94_000];

/// Provisions a throwaway core + IM database and binds the runtime fixture's app IDs.
fn fresh_updates_postgres_url(label: &str) -> String {
    let url = pg_test_db::fresh_database_url(label);
    let manager = ConnectionManager::<mp_server::db::DbConnection>::new(url.clone());
    let pool = Pool::builder()
        .max_size(1)
        .build(manager)
        .expect("bind pool");
    pg_test_db::bind_test_apps(&pool, &TEST_APPS);
    url
}

/// Shared runtime fixture for operations that select data by their test ID.
fn updates_postgres_url() -> Option<String> {
    static URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    match std::env::var("UPDATES_POSTGRES_URL") {
        Ok(value) if !value.trim().is_empty() => Some(
            URL.get_or_init(|| fresh_updates_postgres_url("updates_runtime"))
                .clone(),
        ),
        _ => {
            eprintln!("skip real postgres updates runtime test: UPDATES_POSTGRES_URL is not set");
            None
        }
    }
}

/// Verifies ownership and the retry budget with two PostgreSQL connections to the same task.
#[test]
fn postgres_cleanup_owns_one_attempt_and_preserves_state_on_duplicate_enqueue() {
    let url = fresh_updates_postgres_url("updates_cleanup_attempts");
    let primary = open_postgres_backend(&url);
    let secondary = DieselPgUpdatesBackend::from_url(&url).expect("open second adapter");
    let task = CleanupTask {
        id: "cleanup-attempt-contract".into(),
        partition: UpdatePartitionKey::Device {
            app_id: TEST_APPS[0],
            user_id: 13,
            device_id: 17,
        },
        task_type: CleanupTaskType::QtsDeviceLogout,
        status: TaskStatus::Pending,
        shard_id: 3,
        parameters: "{}".into(),
        retry_count: 0,
        created_at: 1_700_000_000,
        scheduled_at: 0,
        started_at: None,
        completed_at: None,
        error_message: None,
    };
    primary.save_task(task.clone()).unwrap();
    let left = primary
        .pending_tasks(task.shard_id, 1)
        .unwrap()
        .pop()
        .unwrap();
    let right = secondary
        .pending_tasks(task.shard_id, 1)
        .unwrap()
        .pop()
        .unwrap();
    let start = std::sync::Barrier::new(2);
    let (claimed_left, claimed_right) = std::thread::scope(|threads| {
        let first = threads.spawn(|| {
            start.wait();
            primary.claim_pending(&left).unwrap()
        });
        let second = threads.spawn(|| {
            start.wait();
            secondary.claim_pending(&right).unwrap()
        });
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_ne!(claimed_left, claimed_right);

    secondary.save_task(task.clone()).unwrap();
    let running = primary.get_by_id(&task.id).unwrap().unwrap();
    assert_eq!(running.status, TaskStatus::Running);
    assert!(running.started_at.is_some());
    assert!(!primary.claim_pending(&task).unwrap());

    primary
        .update_status(&task.id, TaskStatus::Failed, Some("fixture failure".into()))
        .unwrap();
    let failed = secondary
        .get_failed_tasks(task.shard_id, 1)
        .unwrap()
        .pop()
        .unwrap();
    assert!(secondary.requeue_failed(&failed, 1).unwrap());
    assert!(!primary.requeue_failed(&failed, 1).unwrap());
    assert!(!primary.claim_pending(&task).unwrap());
    let retry = primary
        .pending_tasks(task.shard_id, 1)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(retry.retry_count, 1);
    assert_eq!(retry.started_at, None);
    assert_eq!(retry.completed_at, None);
    assert_eq!(retry.error_message, None);
    assert!(secondary.claim_pending(&retry).unwrap());
    secondary
        .update_status(&task.id, TaskStatus::Failed, Some("second failure".into()))
        .unwrap();
    let exhausted = primary
        .get_failed_tasks(task.shard_id, 1)
        .unwrap()
        .pop()
        .unwrap();
    assert!(!primary.requeue_failed(&exhausted, 1).unwrap());
    primary.save_task(task.clone()).unwrap();
    let stored = secondary.get_by_id(&task.id).unwrap().unwrap();
    assert_eq!(stored.status, TaskStatus::Failed);
    assert_eq!(stored.retry_count, 1);
    assert_eq!(stored.error_message.as_deref(), Some("second failure"));
}

/// Refreshes the host gauge after enqueueing a task in a real PostgreSQL store.
#[test]
fn should_publish_pending_cleanup_count_when_postgres_enqueues_retention() {
    use mp_im::updates::backends::storage::UpdatesStorage;
    use mp_server::monitoring::SystemMetrics;
    use mp_server::updates::config::{UpdatesConfig, UpdatesStorageBackend};
    use mp_server::updates::manager::UpdatesManager;

    // given
    let url = fresh_updates_postgres_url("cleanup_queue_metric");
    let postgres = Arc::new(open_postgres_backend(&url));
    let config = UpdatesConfig {
        storage_backend: UpdatesStorageBackend::Memory,
        cluster_total_shards: 1,
        inactive_channel_message_limit: 2,
        ..Default::default()
    };
    let mut bundle = UpdatesStorage::new(config.clone())
        .build_trait_bundle()
        .expect("open unrelated in-memory stores");
    bundle.cleanup_task_store = postgres.clone();
    let manager =
        UpdatesManager::with_shared_backend(Arc::new(UpdateStateManager::new()), config, bundle);
    let metrics = Arc::new(SystemMetrics::default());
    manager.set_system_metrics(Arc::clone(&metrics));

    // when
    manager.enqueue_inactive_channel_retention_cleanup(TEST_APPS[0], 13, 3);

    // then
    assert_eq!(postgres.count_by_status(0, TaskStatus::Pending).unwrap(), 1);
    assert_eq!(
        metrics
            .updates
            .cleanup_pending_tasks
            .load(Ordering::Relaxed),
        1,
        "the gauge must report the PostgreSQL pending queue"
    );
}

/// Exercises the normal host consumer against a restricted PG role and a journal failure.
#[test]
fn should_roll_back_and_replay_postgres_fixed_update_writes() {
    use mp_server::updates::{
        config::{CounterMode, UpdatesConfig, UpdatesStorageBackend},
        manager::UpdatesManager,
    };

    const CHILD_DATABASE: &str = "MP_TEST_FIXED_UPDATE_REPLAY_DATABASE";
    const CASE: &str = "should_roll_back_and_replay_postgres_fixed_update_writes";
    let Ok(owner_url) = std::env::var(CHILD_DATABASE) else {
        let owner_url = fresh_updates_postgres_url("updates_fixed_replay");
        let app_url = format!("{owner_url}&options=-c%20role%3Dab_im_app");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CASE, "--nocapture"])
            .env(CHILD_DATABASE, &owner_url)
            .env("DATABASE_URL", app_url)
            .status()
            .expect("run the host with an isolated database environment");
        assert!(
            status.success(),
            "PostgreSQL host consumer contract: {status}"
        );
        return;
    };

    // given
    let mut setup = mp_server::db::DbConnection::establish(&owner_url).unwrap();
    setup
        .batch_execute(
            "ALTER TABLE ab_im.pts_messages ADD CONSTRAINT test_fixed_pts_block CHECK (pts <> 7);
             ALTER TABLE ab_im.qts_messages ADD CONSTRAINT test_fixed_qts_block CHECK (qts <> 4);
             ALTER TABLE ab_im.channel_pts_messages ADD CONSTRAINT test_fixed_channel_block CHECK (pts <> 9);",
        )
        .unwrap();
    let config = UpdatesConfig {
        storage_backend: UpdatesStorageBackend::Diesel,
        counter_mode: CounterMode::FollowStorage,
        ..Default::default()
    };
    let owner_backend = Arc::new(open_postgres_backend(&owner_url));
    let counters = DieselCountersFacade::new(owner_backend.clone());
    let app_id = TEST_APPS[0];
    let (user_id, device_id, channel_id) = (42, 49, 51);
    let user = UpdatePartitionKey::User { app_id, user_id };
    let device = UpdatePartitionKey::Device {
        app_id,
        user_id,
        device_id,
    };
    let channel = UpdatePartitionKey::Channel { app_id, channel_id };
    let mut pts = UpdateMessage::with_legacy_defaults(
        app_id,
        None,
        user_id,
        device_id,
        7,
        0,
        1,
        UkUpdate::default(),
    );
    pts.event_id = Some("fixed-replay-pts".into());
    let mut qts = pts.clone();
    qts.pts = 0;
    qts.qts = 4;
    qts.event_id = Some("fixed-replay-qts".into());
    let mut channel_pts = pts.clone();
    channel_pts.channel_id = Some(channel_id);
    channel_pts.pts = 9;
    channel_pts.event_id = Some("fixed-replay-channel".into());
    let events = [
        UpdatesEvent::WritePts(pts),
        UpdatesEvent::WriteQts(qts),
        UpdatesEvent::WriteChannel(channel_pts),
    ];

    // when
    let first = UpdatesManager::from_config(config.clone());
    let consumer = first.build_event_consumer().expect("host event consumer");
    assert!(
        first.trait_bundle().is_some(),
        "native PostgreSQL storage must initialize"
    );
    for event in &events {
        first
            .event_bus_producer()
            .unwrap()
            .publish(event.clone())
            .unwrap();
    }
    assert_eq!(consumer.consume_once(3), 3);

    // then
    assert_eq!(
        (
            counters.current_pts(user).unwrap(),
            counters.current_qts(device).unwrap(),
            counters.current_pts(channel).unwrap(),
        ),
        (0, 0, 0),
        "a failed PostgreSQL journal write must roll back the associated watermark",
    );
    assert!(owner_backend.get_pts_range(user, 7, 7).unwrap().is_empty());
    assert!(owner_backend
        .get_qts_range(device, 4, 4)
        .unwrap()
        .is_empty());
    assert!(owner_backend
        .get_channel_range(channel, 9, 9)
        .unwrap()
        .is_empty());

    // Restarting the consumer and redelivering the same event ids must leave one journal row.
    setup
        .batch_execute(
            "ALTER TABLE ab_im.pts_messages DROP CONSTRAINT test_fixed_pts_block;
             ALTER TABLE ab_im.qts_messages DROP CONSTRAINT test_fixed_qts_block;
             ALTER TABLE ab_im.channel_pts_messages DROP CONSTRAINT test_fixed_channel_block;",
        )
        .unwrap();
    drop(consumer);
    drop(first);
    let restarted = UpdatesManager::from_config(config);
    let producer = restarted.event_bus_producer().unwrap();
    for event in events.iter().chain(&events) {
        producer.publish(event.clone()).unwrap();
    }
    for event in &events {
        let mut duplicate = event.clone();
        match &mut duplicate {
            UpdatesEvent::WritePts(message) | UpdatesEvent::WriteChannel(message) => {
                message.pts += 1;
            }
            UpdatesEvent::WriteQts(message) => message.qts += 1,
            _ => unreachable!("fixed journal fixture"),
        }
        producer.publish(duplicate).unwrap();
    }
    assert_eq!(restarted.build_event_consumer().unwrap().consume_once(9), 9);
    assert_eq!(counters.current_pts(user).unwrap(), 7);
    assert_eq!(counters.current_qts(device).unwrap(), 4);
    assert_eq!(counters.current_pts(channel).unwrap(), 9);
    let account_updates = owner_backend.get_pts_range(user, 7, 7).unwrap();
    let device_updates = owner_backend.get_qts_range(device, 4, 4).unwrap();
    let channel_updates = owner_backend.get_channel_range(channel, 9, 9).unwrap();
    assert_eq!(
        (
            account_updates.len(),
            device_updates.len(),
            channel_updates.len()
        ),
        (1, 1, 1)
    );
    assert_eq!(
        account_updates[0].event_id.as_deref(),
        Some("fixed-replay-pts")
    );
    assert_eq!(
        device_updates[0].event_id.as_deref(),
        Some("fixed-replay-qts")
    );
    assert_eq!(
        channel_updates[0].event_id.as_deref(),
        Some("fixed-replay-channel")
    );
}

/// Direct compatibility writers keep positions and journal rows together before publishing.
#[test]
fn should_commit_synchronous_postgres_updates_with_their_positions() {
    use im_protocol::protocol::{
        UpdateDeleteChannelMessagesCtor, UpdateDeleteMessagesCtor, UpdateNewEncryptedMessageCtor,
    };
    use mp_server::updates::{
        config::{CounterMode, UpdatesConfig, UpdatesStorageBackend},
        manager::UpdatesManager,
    };

    const CHILD_DATABASE: &str = "MP_TEST_SYNC_UPDATES_DATABASE";
    const CASE: &str = "should_commit_synchronous_postgres_updates_with_their_positions";
    let Ok(owner_url) = std::env::var(CHILD_DATABASE) else {
        let owner_url = fresh_updates_postgres_url("sync_updates");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CASE, "--nocapture"])
            .env(CHILD_DATABASE, &owner_url)
            .env(
                "DATABASE_URL",
                format!("{owner_url}&options=-c%20role%3Dab_im_app"),
            )
            .status()
            .expect("run the direct writers with an isolated database environment");
        assert!(status.success(), "synchronous PostgreSQL Updates: {status}");
        return;
    };

    // given
    let mut owner = mp_server::db::DbConnection::establish(&owner_url).unwrap();
    owner
        .batch_execute(
            "ALTER TABLE ab_im.pts_messages ADD CONSTRAINT test_sync_pts_block CHECK (pts <> 1);
         ALTER TABLE ab_im.qts_messages ADD CONSTRAINT test_sync_qts_block CHECK (qts <> 1);
         ALTER TABLE ab_im.channel_pts_messages ADD CONSTRAINT test_sync_channel_block CHECK (pts <> 1);",
        )
        .unwrap();
    let config = UpdatesConfig {
        storage_backend: UpdatesStorageBackend::Diesel,
        counter_mode: CounterMode::FollowStorage,
        async_write_enabled: false,
        ..Default::default()
    };
    let manager = UpdatesManager::from_config(config.clone());
    let storage = manager.trait_bundle().expect("native PostgreSQL storage");
    let app_id = TEST_APPS[0];
    let (user_id, device_id, channel_id) = (47, 52, 57);
    let user = UpdatePartitionKey::User { app_id, user_id };
    let device = UpdatePartitionKey::Device {
        app_id,
        user_id,
        device_id,
    };
    let channel = UpdatePartitionKey::Channel { app_id, channel_id };
    let pts_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteMessages(
            UpdateDeleteMessagesCtor {
                messages: vec![85],
                pts: 1,
                pts_count: 1,
                app_id: Some(app_id),
            },
        )),
    };
    let qts_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
            UpdateNewEncryptedMessageCtor {
                message: None,
                qts: 1,
            },
        )),
    };
    let channel_update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
            UpdateDeleteChannelMessagesCtor {
                channel_id,
                messages: vec![86],
                pts: 1,
                pts_count: 1,
            },
        )),
    };
    let write = || {
        let account =
            manager.try_write_pts_update(app_id, user_id, device_id, 0, 0, pts_update.clone());
        manager.record_qts_update_for_app_device(
            app_id,
            user_id,
            device_id,
            1,
            0,
            qts_update.clone(),
        );
        manager.record_channel_update_for_app_device(
            app_id,
            channel_id,
            device_id,
            1,
            0,
            channel_update.clone(),
        );
        account
    };
    let watermarks = || {
        (
            storage.pts_counter.current_pts(user).unwrap(),
            storage
                .account_seq_counter
                .current_account_seq(user)
                .unwrap(),
            storage.qts_counter.current_qts(device).unwrap(),
            storage.pts_counter.current_pts(channel).unwrap(),
        )
    };

    // when / then
    assert!(write().is_err());
    assert_eq!(
        watermarks(),
        (0, 0, 0, 0),
        "failed direct writes must not consume synchronization positions"
    );

    owner
        .batch_execute(
            "ALTER TABLE ab_im.pts_messages DROP CONSTRAINT test_sync_pts_block;
         ALTER TABLE ab_im.qts_messages DROP CONSTRAINT test_sync_qts_block;
         ALTER TABLE ab_im.channel_pts_messages DROP CONSTRAINT test_sync_channel_block;",
        )
        .unwrap();
    let account = write().expect("the restricted role must commit the update");
    assert_eq!((account.pts, account.seq), (1, 1));
    assert_eq!(watermarks(), (1, 1, 1, 1));
    let pts = storage.pts_message_store.get_pts_range(user, 1, 1).unwrap();
    let qts = storage
        .qts_message_store
        .get_qts_range(device, 1, 1)
        .unwrap();
    let channel_pts = storage
        .channel_message_store
        .get_channel_range(channel, 1, 1)
        .unwrap();
    assert_eq!((pts.len(), qts.len(), channel_pts.len()), (1, 1, 1));
    assert_eq!(pts[0].update, pts_update);
    assert_eq!(pts[0].account_seq, Some(1));
    assert_eq!(qts[0].update, qts_update);
    assert_eq!(channel_pts[0].update, channel_update);

    // The adapter-level append operations also use the scoped application connection.
    let url = std::env::var("DATABASE_URL").unwrap();
    let native = open_postgres_backend(&url);
    let compatibility = DieselPgUpdatesBackend::from_url(&url).unwrap();
    for (account_store, device_store, channel_store) in [
        (
            &native as &dyn PtsMessageStore,
            &native as &dyn QtsMessageStore,
            &native as &dyn ChannelMessageStore,
        ),
        (
            &compatibility as &dyn PtsMessageStore,
            &compatibility as &dyn QtsMessageStore,
            &compatibility as &dyn ChannelMessageStore,
        ),
    ] {
        account_store
            .append_pts_message(user, pts[0].clone())
            .unwrap();
        device_store
            .append_qts_message(device, qts[0].clone())
            .unwrap();
        channel_store
            .append_channel_message(channel, channel_pts[0].clone())
            .unwrap();
        let wrong_app = UpdatePartitionKey::User {
            app_id: TEST_APPS[1],
            user_id,
        };
        assert!(account_store
            .append_pts_message(wrong_app, pts[0].clone())
            .is_err());
    }
    assert_eq!(watermarks(), (1, 1, 1, 1));

    // A delete update that requires immediate visibility also commits before its broker replay.
    let async_manager = UpdatesManager::from_config(UpdatesConfig {
        async_write_enabled: true,
        ..config
    });
    owner.batch_execute(
        "ALTER TABLE ab_im.pts_messages ADD CONSTRAINT test_sync_immediate_block CHECK (pts <> 2)",
    ).unwrap();
    let delete = |message| UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteMessages(
            UpdateDeleteMessagesCtor {
                messages: vec![message],
                pts: 2,
                pts_count: 1,
                app_id: Some(app_id),
            },
        )),
    };
    async_manager.record_user_update_for_app_device(app_id, user_id, device_id, 2, 2, delete(87));
    assert_eq!(watermarks(), (1, 1, 1, 1));

    owner
        .batch_execute("ALTER TABLE ab_im.pts_messages DROP CONSTRAINT test_sync_immediate_block")
        .unwrap();
    async_manager.record_user_update_for_app_device(app_id, user_id, device_id, 2, 2, delete(87));
    async_manager.record_user_update_for_app_device(app_id, user_id, device_id, 2, 2, delete(88));
    let immediate = storage.pts_message_store.get_pts_range(user, 2, 2).unwrap();
    assert_eq!(immediate.len(), 1);
    assert_eq!(immediate[0].update, delete(87));
    assert_eq!(watermarks(), (2, 1, 1, 1));
}

/// A native PostgreSQL consumer can retry the same device batch after a partial insert fails.
#[test]
fn should_replay_postgres_device_seq_without_a_gap_after_batch_failure() {
    use mp_server::updates::{
        config::{CounterMode, UpdatesConfig, UpdatesStorageBackend},
        manager::UpdatesManager,
        traits::event_bus::UpdatesEventConsumer,
    };

    const PHASE: &str = "MP_TEST_DEVICE_SEQ_PHASE";
    const OWNER: &str = "MP_TEST_DEVICE_SEQ_OWNER_DATABASE";
    const CASE: &str = "should_replay_postgres_device_seq_without_a_gap_after_batch_failure";
    let Ok(phase) = std::env::var(PHASE) else {
        let owner = fresh_updates_postgres_url("device_seq_replay");
        let url = format!("{owner}&options=-c%20role%3Dab_im_app");
        let mut setup = mp_server::db::DbConnection::establish(&owner).unwrap();
        setup
            .batch_execute(
                "ALTER TABLE ab_im.seq_queue ADD CONSTRAINT test_device_seq_block CHECK (seq <> 2)",
            )
            .unwrap();
        let run = |phase: &str, database: &str| {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CASE, "--nocapture"])
                .env(PHASE, phase)
                .env(OWNER, &owner)
                .env("DATABASE_URL", database)
                .status()
                .expect("run the isolated native Updates host");
            assert!(status.success(), "device sequence {phase}: {status}");
        };
        // The original writer must reach the second insert in the batch.
        run(
            "rollback",
            &format!(
                "{url}%20-c%20ab.tenant_id%3D{}",
                pg_test_db::DEFAULT_TEST_TENANT
            ),
        );
        setup
            .batch_execute("ALTER TABLE ab_im.seq_queue DROP CONSTRAINT test_device_seq_block")
            .unwrap();
        run("replay", &url);
        return;
    };

    // given
    let manager = UpdatesManager::from_config(UpdatesConfig {
        storage_backend: UpdatesStorageBackend::Diesel,
        counter_mode: CounterMode::FollowStorage,
        ..Default::default()
    });
    let app_id = TEST_APPS[0];
    let (user_id, device_id) = (47, 52);
    let key = UpdatePartitionKey::Device {
        app_id,
        user_id,
        device_id,
    };
    let event = UpdatesEvent::WriteDeviceSeqUpdate {
        app_id,
        user_id,
        device_id,
        date: 123,
        event_id: Some("device-native-replay-1".into()),
        updates: vec![UkUpdate::default(), UkUpdate::default()],
    };
    let consumer = manager
        .build_event_consumer()
        .expect("native Updates consumer");
    let bus = manager.basu_event_bus().expect("local event bus");
    let writer_storage = manager.trait_bundle().expect("native shared storage");

    // when
    bus.publish(event.clone()).unwrap();
    if phase == "replay" {
        bus.publish(event).unwrap();
    }
    assert_eq!(
        consumer.consume_once(10),
        if phase == "replay" { 2 } else { 1 }
    );

    // then
    let notifications = bus.poll_batch(10).unwrap();
    let current = writer_storage
        .delivery_seq_counter
        .current_delivery_seq(key)
        .unwrap();
    if phase == "rollback" {
        let owner = open_postgres_backend(&std::env::var(OWNER).unwrap());
        let pending = owner.get_after(key, 0, 10).unwrap();
        assert_eq!(
            (current, pending.len(), notifications.len()),
            (0, 0, 0),
            "a failed second insert must roll back the sequence reservation and first row"
        );
        return;
    }

    assert_eq!(current, 2);
    let rows = writer_storage
        .seq_queue_store
        .get_after(key, 0, 10)
        .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.delivery_seq).collect::<Vec<_>>(),
        [Some(1), Some(2)]
    );
    let [UpdatesEvent::PushNotification(notice)] = notifications.as_slice() else {
        panic!("the replay and duplicate must emit exactly one notification");
    };
    assert_eq!(notice.push_type, PushType::DeviceSeqUpdate);
    assert_eq!(notice.device_ids, vec![device_id]);
    assert_eq!(notice.seq, Some(2));
    assert_eq!(notice.update_message.as_ref().unwrap().seq, 1);
    assert_eq!(
        writer_storage
            .seq_queue_store
            .delete_delivery_range(key, 1..=1)
            .unwrap(),
        1
    );
    assert_eq!(
        writer_storage
            .seq_queue_store
            .get_after(key, 0, 10)
            .unwrap()[0]
            .seq,
        2
    );

    // The direct host entry point uses the same reservation and transactional insert.
    let mut owner = mp_server::db::DbConnection::establish(&std::env::var(OWNER).unwrap()).unwrap();
    owner.batch_execute(
        "ALTER TABLE ab_im.seq_queue ADD CONSTRAINT test_device_seq_direct_block CHECK (seq <> 4)",
    ).unwrap();
    let write_direct = || {
        manager.write_device_seq_update(
            app_id,
            user_id,
            device_id,
            124,
            vec![UkUpdate::default(), UkUpdate::default()],
        )
    };
    assert!(write_direct().is_err());
    assert_eq!(
        writer_storage
            .delivery_seq_counter
            .current_delivery_seq(key)
            .unwrap(),
        2
    );
    assert_eq!(writer_storage.seq_queue_store.count(key).unwrap(), 1);
    assert!(bus.poll_batch(10).unwrap().is_empty());
    owner
        .batch_execute("ALTER TABLE ab_im.seq_queue DROP CONSTRAINT test_device_seq_direct_block")
        .unwrap();
    let direct = write_direct().unwrap();
    assert_eq!((direct.seq_start, direct.seq), (3, 4));
    assert_eq!(direct.enqueued_messages.len(), 2);
    let resumed = manager
        .replay_device_seq_updates(app_id, user_id, device_id, 2)
        .unwrap();
    assert_eq!(
        resumed
            .iter()
            .map(|message| message.delivery_seq)
            .collect::<Vec<_>>(),
        [Some(3), Some(4)],
    );

    // Older rows may predate app/partition validation. A same-tenant mismatch is still invisible.
    let inserted = diesel::sql_query(
        "INSERT INTO ab_im.seq_queue
             (partition_key, seq, app_id, user_id, device_id, message_data, expires_at, created_at, delivery_seq)
         SELECT partition_key, 5, $1, user_id, device_id, message_data, expires_at, created_at, 5
         FROM ab_im.seq_queue WHERE app_id = $2 AND partition_key = $3 AND seq = 2",
    )
    .bind::<diesel::sql_types::BigInt, _>(TEST_APPS[1])
    .bind::<diesel::sql_types::BigInt, _>(app_id)
    .bind::<diesel::sql_types::Text, _>(key.to_db_key())
    .execute(&mut owner).unwrap();
    assert_eq!(inserted, 1);
    assert!(manager
        .replay_device_seq_updates(TEST_APPS[1], user_id, device_id, 0)
        .unwrap()
        .is_empty());
    assert_eq!(writer_storage.seq_queue_store.count(key).unwrap(), 3);
    assert_eq!(
        writer_storage
            .seq_queue_store
            .delete_delivery_range(key, 5..=5)
            .unwrap(),
        0
    );

    let compatibility =
        DieselPgUpdatesBackend::from_url(&std::env::var("DATABASE_URL").unwrap()).unwrap();
    assert_eq!(compatibility.count(key).unwrap(), 3);
    let other_app = UpdatePartitionKey::Device {
        app_id: TEST_APPS[1],
        user_id,
        device_id,
    };
    assert!(compatibility
        .get_after(other_app, 0, 10)
        .unwrap()
        .is_empty());
    assert_eq!(compatibility.delete_delivery_range(key, 2..=3).unwrap(), 2);
    let remaining = compatibility.get_after(key, 0, 10).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].seq, 4);

    #[cfg(feature = "mq-nats")]
    if let Ok(endpoint) = std::env::var("MP_TEST_NATS_URL") {
        let key = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id: device_id + 1,
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(should_recover_device_notice_after_jetstream_rejects(
                &endpoint,
                &std::env::var("DATABASE_URL").unwrap(),
                &writer_storage,
                key,
            ));
    }
}

/// Exercises the actual JetStream writer with a missing stream, then restores it.
#[cfg(feature = "mq-nats")]
async fn should_recover_device_notice_after_jetstream_rejects(
    endpoint: &str,
    database_url: &str,
    storage: &mp_server::updates::backends::UpdatesTraitBundle,
    key: UpdatePartitionKey,
) {
    use mp_im::updates::event_bus::device_seq_notifications::spawn_device_seq_notifications;
    use mp_im::updates::event_bus::write_events::{WriteEventApplier, WriteEventStorage};
    use mp_server::mq::{MqBackend, MqConfig, NatsAdapter, NatsConfig, TopicManager};
    use mp_server::updates::event_bus::mq_adapter::MqEventProducerAdapter;
    use mp_server::updates::traits::event_bus::UpdatesEventConsumer;

    let UpdatePartitionKey::Device {
        app_id,
        user_id,
        device_id,
    } = key
    else {
        unreachable!()
    };
    let topic = format!("device.notify.{}", uuid::Uuid::new_v4().simple());
    let config = MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(endpoint)
        .nats(NatsConfig {
            use_jetstream: true,
            ..Default::default()
        })
        .build()
        .unwrap();
    let adapter = Arc::new(NatsAdapter::new(&config).await.unwrap());
    let broker = MqEventProducerAdapter::new(adapter.clone(), topic.clone());
    let consumer = broker
        .clone()
        .with_consumer_group(Some("confirm-device-notice".into()))
        .build_consumer();
    let producer: Arc<dyn UpdatesEventProducer> = Arc::new(broker);
    let postgres = Arc::new(open_postgres_backend(database_url));
    let updates = [UkUpdate::default(), UkUpdate::default()];
    let source_id = "native-device-notify-without-stream";
    let writes = WriteEventApplier::new(
        WriteEventStorage::Repository(storage),
        Some(&producer),
        &|_| {},
    )
    .with_postgres_fixed_writes(Some(&postgres));
    writes
        .write_device_seq(app_id, user_id, device_id, 125, Some(source_id), &updates)
        .unwrap();
    let dispatcher = spawn_device_seq_notifications(postgres.clone(), producer.clone());
    let mut conn = mp_server::db::DbConnection::establish(database_url).unwrap();

    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let failed = diesel::sql_query(
                "SELECT 1 FROM ab_im.event_dedup WHERE event_id = $1 AND device_seq_next_attempt > created_at",
            )
            .bind::<diesel::sql_types::Text, _>(source_id)
            .execute(&mut conn).unwrap();
            if failed == 1 { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("the real broker must reject before its stream exists");
    dispatcher.shutdown().await;
    adapter.create_topic(&topic, 1, 1).await.unwrap();
    let dispatcher = spawn_device_seq_notifications(postgres, producer);
    let events = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let events = consumer.poll_batch_async(10).await.unwrap();
            if !events.is_empty() {
                break events;
            }
        }
    })
    .await
    .expect("the worker should publish the original range on recovery");
    dispatcher.shutdown().await;
    let [UpdatesEvent::PushNotification(notice)] = events.as_slice() else {
        panic!("unexpected broker events");
    };
    assert_eq!(notice.seq, Some(2));
    assert_eq!(
        notice.update_message.as_ref().unwrap().delivery_seq,
        Some(1)
    );
    assert_eq!(
        storage
            .delivery_seq_counter
            .current_delivery_seq(key)
            .unwrap(),
        2
    );
    assert_eq!(storage.seq_queue_store.count(key).unwrap(), 2);
    assert_eq!(
        diesel::sql_query(
            "SELECT 1 FROM ab_im.event_dedup WHERE event_id = $1 AND device_seq_partition IS NULL",
        )
        .bind::<diesel::sql_types::Text, _>(source_id)
        .execute(&mut conn)
        .unwrap(),
        1
    );
    assert!(consumer.poll_batch_async(10).await.unwrap().is_empty());
}

fn unique_suffix(test_name: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before epoch")
        .as_nanos();
    format!("{test_name}_{nanos}")
}

/// Opens the shared backend for runtime cases enabled by the fixture environment.
fn postgres_backend() -> Option<DieselUpdatesBackend> {
    updates_postgres_url().map(|url| open_postgres_backend(&url))
}

/// Opens a configurable connection pool on a previously provisioned fixture.
fn open_postgres_backend(url: &str) -> DieselUpdatesBackend {
    let pool_config = UpdatesPoolConfig {
        max_size: 2,
        min_idle: None,
        connection_timeout_ms: 10_000,
        idle_timeout_secs: Some(1),
    };
    DieselUpdatesBackend::from_url_with_config(url, Duration::from_secs(300), &pool_config)
        .expect("open PostgreSQL updates backend")
}

/// The shared reader can serve persisted account state and a difference without a host manager.
#[test]
fn shared_updates_reader_reads_postgres_account_positions_and_payloads() {
    use im_protocol::protocol::{updates_difference, UpdatesGetDifferenceRequest};
    use mp_im::updates::{
        backends::{
            diesel_unified_backend::DieselAccountSeqCounterFacade,
            storage::{UpdatesStorage, UpdatesTraitBundle},
        },
        config::{UpdatesConfig, UpdatesStorageBackend},
        read::UpdatesReader,
        traits::counters::AccountSeqCounter,
        types::GetStateContext,
    };

    let url = fresh_updates_postgres_url("shared_updates_reader");
    let postgres = Arc::new(open_postgres_backend(&url));
    let counters = Arc::new(DieselCountersFacade::new(Arc::clone(&postgres)));
    let account_seq = Arc::new(DieselAccountSeqCounterFacade::new(Arc::clone(&postgres)));
    let memory = UpdatesStorage::new(UpdatesConfig {
        storage_backend: UpdatesStorageBackend::Memory,
        ..Default::default()
    })
    .build_trait_bundle()
    .expect("default unrelated stores");
    let scope = GetStateContext {
        app_id: TEST_APPS[0],
        user_id: 77,
        device_id: 31,
    };
    let account = UpdatePartitionKey::User {
        app_id: scope.app_id,
        user_id: scope.user_id,
    };
    let pts = counters.advance_pts(account, 2).unwrap();
    let seq = account_seq.next_account_seq(account).unwrap();
    let mut message = runtime_message(
        scope.app_id,
        None,
        scope.user_id,
        scope.device_id,
        pts,
        0,
        seq,
        2,
        0,
        None,
        Some(seq),
        None,
        "shared-reader-pg",
    );
    message.update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
            pts: pts as i32,
            pts_count: 2,
            ..Default::default()
        })),
    };
    postgres
        .append_pts_message(account, message.clone())
        .unwrap();
    let bundle = UpdatesTraitBundle {
        pts_counter: counters.clone(),
        qts_counter: counters,
        account_seq_counter: account_seq,
        pts_message_store: postgres,
        ..memory
    };
    let legacy = UpdateStateManager::new();
    let reader = UpdatesReader::new(&legacy, Some(&bundle), bundle.qts_counter.as_ref());
    let state = reader.get_state(scope, |_| 3);
    assert_eq!(
        (state.state.pts, state.state.seq, state.unread_count),
        (2, 1, 3)
    );
    let difference = reader
        .get_difference(scope, &UpdatesGetDifferenceRequest::default(), |_| 0)
        .unwrap();
    let Some(updates_difference::Kind::UpdatesDifference(difference)) = difference.kind else {
        panic!("expected one persisted account update");
    };
    assert_eq!(difference.other_updates, vec![message.update]);
}

/// A pooled application role can serve account and device differences for its current host.
#[test]
fn should_read_postgres_account_and_device_differences_as_im_app() {
    use diesel::sql_types::{BigInt, Uuid as SqlUuid};
    use im_protocol::protocol::{
        updates_difference, ApiMethodId, UpdateDeleteMessagesCtor, UpdateNewEncryptedMessageCtor,
        UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse,
    };
    use im_protocol::{rpc_context::RpcContext, server::RpcHandler};
    use mp_im::updates::backends::storage::UpdatesStorage;
    use mp_server::{
        messaging::updates_handlers::UpdatesGetDifferenceHandler,
        updates::{
            config::{UpdatesConfig, UpdatesStorageBackend},
            manager::UpdatesManager,
        },
    };
    use prost::Message;

    // given
    let url = fresh_updates_postgres_url("restricted_updates_read");
    let mut owner_conn = mp_server::db::DbConnection::establish(&url).unwrap();
    let other_tenant = uuid::Uuid::new_v4();
    let home_app = TEST_APPS[0];
    let other_app = 95_000;
    diesel::sql_query(
        "INSERT INTO public.tenants (id, name, domain) VALUES ($1, 'other', 'updates-read-other')",
    )
    .bind::<SqlUuid, _>(other_tenant)
    .execute(&mut owner_conn)
    .unwrap();
    diesel::sql_query(
        "INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, label, ab_app_id, environment)
         VALUES ($1, $2, 'other app', ab_im.legacy_ab_app_id($1, $2), 'sandbox')",
    )
    .bind::<SqlUuid, _>(other_tenant)
    .bind::<BigInt, _>(other_app)
    .execute(&mut owner_conn)
    .unwrap();
    let owner = Arc::new(open_postgres_backend(&url));
    let counters = DieselCountersFacade::new(owner.clone());
    let (user_id, device_id) = (113, 23);
    let mut expected = Vec::new();
    for (app_id, marker) in [(home_app, 17), (other_app, 29)] {
        let user = UpdatePartitionKey::User { app_id, user_id };
        let device = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let pts_update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteMessages(
                UpdateDeleteMessagesCtor {
                    messages: vec![marker],
                    pts: 1,
                    pts_count: 1,
                    app_id: Some(app_id),
                },
            )),
        };
        let qts_update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                UpdateNewEncryptedMessageCtor {
                    message: None,
                    qts: marker,
                },
            )),
        };
        let mut row = UpdateMessage::with_legacy_defaults(
            app_id,
            None,
            user_id,
            device_id,
            1,
            0,
            0,
            pts_update.clone(),
        );
        counters.advance_pts_to(user, 1).unwrap();
        owner.append_pts_message(user, row.clone()).unwrap();
        row.pts = 0;
        row.qts = 1;
        row.qts_count = 1;
        row.update = qts_update.clone();
        counters.advance_qts_to(device, 1).unwrap();
        owner.append_qts_message(device, row).unwrap();
        expected.push((app_id, pts_update, qts_update));
    }
    let app_url = format!("{url}&options=-c%20role%3Dab_im_app");
    let restricted = Arc::new(
        DieselUpdatesBackend::from_url_with_config(
            &app_url,
            Duration::from_secs(300),
            &UpdatesPoolConfig {
                max_size: 1,
                min_idle: Some(1),
                ..UpdatesPoolConfig::default()
            },
        )
        .unwrap(),
    );
    let restricted_counters = Arc::new(DieselCountersFacade::new(restricted.clone()));
    let config = UpdatesConfig {
        storage_backend: UpdatesStorageBackend::Memory,
        ..Default::default()
    };
    let mut bundle = UpdatesStorage::new(config.clone())
        .build_trait_bundle()
        .unwrap();
    bundle.pts_counter = restricted_counters.clone();
    bundle.qts_counter = restricted_counters;
    bundle.pts_message_store = restricted.clone();
    bundle.qts_message_store = restricted.clone();
    let handler = UpdatesGetDifferenceHandler::new(Arc::new(UpdatesManager::with_shared_backend(
        Arc::new(UpdateStateManager::new()),
        config,
        bundle,
    )));

    // when / then: both tenants reuse a single pooled connection.
    for index in [0, 1, 0] {
        let (app_id, pts_update, qts_update) = &expected[index];
        let context = RpcContext::builder()
            .connection_id("pg-restricted-difference".to_owned())
            .session_id(1)
            .device_id(device_id)
            .user_id(Some(user_id))
            .app_id(Some(*app_id))
            .request_id(1)
            .method_id(ApiMethodId::ApiUpdatesGetdifference as i32)
            .build();
        for (pts, expected_update) in [(0, pts_update), (1, qts_update)] {
            let request = UpdatesGetDifferenceRequest {
                pts,
                ..Default::default()
            };
            let payload = handler.handle(&context, &request.encode_to_vec()).unwrap();
            let difference = UpdatesGetDifferenceResponse::decode(payload.as_slice()).unwrap();
            let Some(updates_difference::Kind::UpdatesDifference(page)) =
                difference.result.unwrap().kind
            else {
                panic!("persisted update was unavailable to the restricted IM role");
            };
            assert_eq!(page.other_updates, vec![expected_update.clone()]);
        }
    }

    let user = UpdatePartitionKey::User {
        app_id: home_app,
        user_id,
    };
    let device = UpdatePartitionKey::Device {
        app_id: home_app,
        user_id,
        device_id,
    };
    let compatibility = DieselPgUpdatesBackend::from_url(&app_url).unwrap();
    assert_eq!(
        compatibility.get_pts_range(user, 1, 1).unwrap()[0].update,
        expected[0].1
    );
    assert_eq!(
        compatibility.get_qts_range(device, 1, 1).unwrap()[0].update,
        expected[0].2
    );
    assert_eq!(restricted.count_pts(user).unwrap(), 1);
    assert_eq!(restricted.count_qts(device).unwrap(), 1);
    assert_eq!(compatibility.count_pts(user).unwrap(), 1);
    assert_eq!(compatibility.count_qts(device).unwrap(), 1);
    assert_eq!(restricted.get_pts_range(user, 1, 1).unwrap().len(), 1);
    assert_eq!(restricted.get_qts_range(device, 1, 1).unwrap().len(), 1);

    let pinned = format!(
        "{app_url}%20-c%20ab.tenant_id%3D{}",
        pg_test_db::DEFAULT_TEST_TENANT
    );
    let pinned = DieselUpdatesBackend::from_url(&pinned).unwrap();
    assert_eq!(pinned.get_pts_range(user, 1, 1).unwrap().len(), 1);
    let other = UpdatePartitionKey::User {
        app_id: other_app,
        user_id,
    };
    assert!(
        pinned.get_pts_range(other, 1, 1).is_err(),
        "a pinned tenant cannot be changed by a journal key"
    );
}

/// Dispatches the registered channel-difference RPC through a restricted application role.
#[test]
fn should_read_postgres_channel_difference_only_for_authorized_members() {
    use diesel::sql_types::BigInt;
    use im_protocol::protocol::{
        api_response, input_channel, updates_channel_difference, ApiMethodId, ApiRequest,
        InputChannel, InputChannelCtor, UpdateDeleteChannelMessagesCtor,
        UpdatesGetChannelDifferenceRequest, UpdatesGetChannelDifferenceResponse,
    };
    use im_protocol::{server::InMemoryServerStorage, RpcContext};
    use mp_server::messaging::{
        protocol_server::{ProtocolServer, ProtocolServerConfig},
        protocol_storage::SharedServerStorage,
    };
    use mp_server::repository::DatabaseManager;
    use prost::Message;

    const CHILD_DATABASE: &str = "MP_TEST_CHANNEL_DIFFERENCE_DATABASE";
    const CASE: &str = "should_read_postgres_channel_difference_only_for_authorized_members";
    let Ok(owner_url) = std::env::var(CHILD_DATABASE) else {
        let owner_url = fresh_updates_postgres_url("restricted_channel_difference");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CASE, "--nocapture"])
            .env(CHILD_DATABASE, &owner_url)
            .env(
                "DATABASE_URL",
                format!("{owner_url}&options=-c%20role%3Dab_im_app"),
            )
            .env("UPDATES_STORAGE_BACKEND", "diesel")
            .env("UPDATES_COUNTER_MODE", "follow")
            .env("UPDATES_EVENT_BUS_BACKEND", "basu")
            .status()
            .expect("run the gateway with an isolated database environment");
        assert!(status.success(), "restricted channel difference: {status}");
        return;
    };

    // given
    let app_id = TEST_APPS[0];
    let other_app = TEST_APPS[1];
    let (channel_id, creator, member, banned, outsider) = (35, 61, 62, 63, 64);
    let mut owner = mp_server::db::DbConnection::establish(&owner_url).unwrap();
    diesel::sql_query(
        "INSERT INTO ab_im.channels (id, title, channel_type, creator_id, app_id)
         VALUES ($1, 'channel difference', 'broadcast', $2, $3)",
    )
    .bind::<BigInt, _>(channel_id)
    .bind::<BigInt, _>(creator)
    .bind::<BigInt, _>(app_id)
    .execute(&mut owner)
    .unwrap();
    diesel::sql_query(
        "INSERT INTO ab_im.channel_participants (channel_id, user_id, app_id, role)
         VALUES ($1, $2, $3, 'subscriber'), ($1, $4, $3, 'banned')",
    )
    .bind::<BigInt, _>(channel_id)
    .bind::<BigInt, _>(member)
    .bind::<BigInt, _>(app_id)
    .bind::<BigInt, _>(banned)
    .execute(&mut owner)
    .unwrap();
    let backend = Arc::new(open_postgres_backend(&owner_url));
    let partition = UpdatePartitionKey::Channel { app_id, channel_id };
    let counters = DieselCountersFacade::new(backend.clone());
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
            UpdateDeleteChannelMessagesCtor {
                channel_id,
                messages: vec![76],
                pts: 1,
                pts_count: 1,
            },
        )),
    };
    counters.advance_pts_to(partition, 1).unwrap();
    backend
        .append_channel_message(
            partition,
            UpdateMessage::with_legacy_defaults(
                app_id,
                Some(channel_id),
                creator,
                1,
                1,
                0,
                0,
                update.clone(),
            ),
        )
        .unwrap();

    let app_url = std::env::var("DATABASE_URL").unwrap();
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(&app_url))
        .unwrap();
    let role = diesel::select(diesel::dsl::sql::<diesel::sql_types::Text>("CURRENT_USER"))
        .get_result::<String>(&mut *pool.get().unwrap())
        .unwrap();
    assert_eq!(role, "ab_im_app");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut gateway = ProtocolServer::new_with_storage(
            ProtocolServerConfig::default(),
            Arc::new(SharedServerStorage::new(Arc::new(
                InMemoryServerStorage::new(),
            ))),
        )
        .await
        .unwrap();
        wire2_socket::register_public_gateway(
            &mut gateway,
            Arc::new(DatabaseManager::with_diesel_pool(pool)),
        )
        .await;
        let server = gateway.message_server().read().await;
        let call = |user_id, session_app, requested_app| {
            let method_id = ApiMethodId::ApiUpdatesGetchanneldifference as i32;
            let request = UpdatesGetChannelDifferenceRequest {
                channel: Some(InputChannel {
                    kind: Some(input_channel::Kind::InputChannel(InputChannelCtor {
                        channel_id,
                        app_id: requested_app,
                        ..Default::default()
                    })),
                }),
                limit: 10,
                ..Default::default()
            };
            let context = RpcContext::builder()
                .connection_id("pg-channel-difference".to_owned())
                .session_id(1)
                .device_id(1)
                .user_id(Some(user_id))
                .app_id(Some(session_app))
                .request_id(1)
                .method_id(method_id)
                .build();
            server
                .rpc_server()
                .handle_request_with_context(
                    &ApiRequest {
                        method_id,
                        app_id: session_app,
                        request_id: 1,
                        params: request.encode_to_vec(),
                        ..Default::default()
                    },
                    &context,
                )
                .unwrap()
                .result
                .unwrap()
        };
        let denied = |result| {
            assert!(matches!(result, api_response::Result::Error(error) if error.code == 403))
        };

        // when / then
        for user_id in [outsider, banned] {
            denied(call(user_id, app_id, None));
        }
        denied(call(member, other_app, None));
        denied(call(member, app_id, Some(other_app)));
        for user_id in [member, creator] {
            let api_response::Result::Data(data) = call(user_id, app_id, Some(app_id)) else {
                panic!("an authorized channel actor could not read the persisted update");
            };
            let response = UpdatesGetChannelDifferenceResponse::decode(data.as_slice()).unwrap();
            let Some(updates_channel_difference::Kind::UpdatesChannelDifference(page)) =
                response.result.unwrap().kind
            else {
                panic!("the channel log was not visible to the restricted application role");
            };
            assert_eq!(page.pts, 1);
            assert_eq!(page.other_updates, vec![update.clone()]);
        }
        diesel::sql_query(
            "DELETE FROM ab_im.channel_participants WHERE app_id = $1 AND channel_id = $2 AND user_id = $3",
        )
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(channel_id)
        .bind::<BigInt, _>(member)
        .execute(&mut owner)
        .unwrap();
        denied(call(member, app_id, Some(app_id)));

        diesel::sql_query(
            "UPDATE ab_im.channels SET deleted_at = NOW() WHERE app_id = $1 AND id = $2",
        )
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(channel_id)
        .execute(&mut owner)
        .unwrap();
        denied(call(creator, app_id, Some(app_id)));
    });
    let compatibility = DieselPgUpdatesBackend::from_url(&app_url).unwrap();
    assert_eq!(
        compatibility.get_channel_range(partition, 1, 1).unwrap()[0].update,
        update
    );
}

#[derive(Debug)]
struct RecordingProvider {
    calls: AtomicUsize,
    result: PushResult,
}

#[async_trait]
impl ExternalPushProvider for RecordingProvider {
    fn name(&self) -> &str {
        "fcm"
    }

    async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.result.clone()
    }

    fn is_available(&self) -> bool {
        true
    }
}

fn postgres_dead_letter_store() -> Option<Arc<dyn DeadLetterStore>> {
    let url = updates_postgres_url()?;
    let manager = ConnectionManager::<mp_server::db::DbConnection>::new(url);
    let pool: mp_server::db::DbPool = Pool::builder()
        .max_size(2)
        .connection_timeout(Duration::from_secs(10))
        .build(manager)
        .expect("UPDATES_POSTGRES_URL is set but PostgreSQL DLQ pool failed");
    Some(new_sql_store(pool).expect("create PostgreSQL dead letter store"))
}

// Test fixture builder mirroring every message field; a params struct would only add noise.
#[allow(clippy::too_many_arguments)]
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

fn postgres_dead_letter_record(id: &str, next_retry_at: i64) -> DeadLetterRecord {
    DeadLetterRecord {
        id: id.to_string(),
        event: mp_server::updates::types::UpdatesEvent::WritePts(runtime_message(
            94_000, None, 42, 3, 1, 0, 1, 1, 0, None, None, None, id,
        )),
        retry_count: 0,
        reason: "PTS_STORE_DOWN".to_string(),
        created_at: 1_000,
        status: DeadLetterStatus::Pending,
        attempt_count: 0,
        last_attempt_at: None,
        next_retry_at: Some(next_retry_at),
        resolved_at: None,
        last_error: Some("PTS_STORE_DOWN".to_string()),
        claim_status: Some("claimed".to_string()),
        watermark_may_have_advanced: true,
        delivery_seq_may_have_advanced: false,
        replayed_from_event_id: None,
    }
}

fn external_push_failure_record(suffix: &str, next_retry_at: i64) -> ExternalPushFailureRecord {
    let mut record = ExternalPushFailureRecord::terminal(
        93_000,
        suffix.len() as i64 + 42,
        vec![suffix.len() as i64 + 7],
        Some(suffix.len() as i64 + 7),
        PushType::PtsUpdate,
        "fcm",
        "FCM_DOWN",
        1_800_000_000,
        "provider_unavailable",
    );
    record.event_id_or_msg_id = Some(format!("event-{suffix}"));
    record.status = ExternalPushFailureStatus::Pending;
    record.next_retry_at = Some(next_retry_at);
    record.next_retry_at_or_status = format!("pending:{next_retry_at}");
    record.last_error = Some("FCM_DOWN".to_string());
    record
}

#[test]
fn postgres_event_dedup_store_claims_event_once_skips_without_env() {
    let Some(backend) = postgres_backend() else {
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
        "duplicate claim must be rejected"
    );
}

#[test]
fn postgres_event_dedup_store_gc_removes_expired_records_skips_without_env() {
    let Some(backend) = postgres_backend() else {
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

#[test]
fn postgres_external_push_failure_store_lifecycle_skips_without_env() {
    let Some(backend) = postgres_backend() else {
        return;
    };
    let suffix = unique_suffix("external_push_failure");
    let record = external_push_failure_record(&suffix, 100);
    let failure_key = record.failure_key();
    assert!(backend.supports_retry_worker_claim_cas());

    backend
        .save_failure(record)
        .expect("save external push failure");
    let mut duplicate = external_push_failure_record(&suffix, 120);
    duplicate.first_failed_at = 1_900_000_000;
    duplicate.last_failed_at = 1_900_000_120;
    duplicate.last_error = Some("FCM_STILL_DOWN".to_string());
    backend
        .save_failure(duplicate)
        .expect("upsert duplicate external push failure");

    let due = backend
        .list_due(150, 10)
        .expect("list due external push failures");
    let matching_due: Vec<_> = due
        .iter()
        .filter(|stored| stored.failure_key() == failure_key)
        .collect();
    assert_eq!(
        matching_due.len(),
        1,
        "same failure_key should upsert instead of inserting duplicate failures"
    );
    let stored = matching_due[0];
    assert_eq!(stored.status, ExternalPushFailureStatus::Pending);
    assert_eq!(stored.next_retry_at, Some(120));
    assert_eq!(stored.first_failed_at, 1_800_000_000);
    assert_eq!(stored.last_failed_at, 1_900_000_120);
    assert_eq!(stored.provider, "fcm");
    assert_eq!(stored.last_error.as_deref(), Some("FCM_STILL_DOWN"));

    assert!(
        backend
            .claim_retrying(&failure_key, 0, 1, 250)
            .expect("claim retrying"),
        "first retry worker claim must win"
    );
    assert!(
        !backend
            .claim_retrying(&failure_key, 0, 1, 250)
            .expect("stale retrying claim"),
        "a second worker with the stale pending snapshot must lose the CAS"
    );
    let retrying = backend
        .list_failures(20)
        .expect("list retrying external push failures")
        .into_iter()
        .find(|stored| stored.failure_key() == failure_key)
        .expect("claimed failure should remain queryable");
    assert_eq!(retrying.status, ExternalPushFailureStatus::Retrying);
    assert_eq!(retrying.attempt_count, 1);
    assert_eq!(retrying.next_retry_at, Some(250));
    assert!(
        backend
            .list_due(249, 10)
            .expect("list due after retrying")
            .iter()
            .all(|stored| stored.failure_key() != failure_key),
        "retrying records are not due before their lease expires"
    );

    backend
        .reschedule_pending(&failure_key, 1, 400, "FCM_RETRYABLE")
        .expect("reschedule pending");
    assert!(
        backend
            .list_due(399, 10)
            .expect("list before reschedule deadline")
            .iter()
            .all(|stored| stored.failure_key() != failure_key),
        "rescheduled failures must not be due before their next retry time"
    );
    let rescheduled = backend
        .list_due(400, 10)
        .expect("list at reschedule deadline")
        .into_iter()
        .find(|stored| stored.failure_key() == failure_key)
        .expect("rescheduled failure should become due at its deadline");
    assert_eq!(rescheduled.status, ExternalPushFailureStatus::Pending);
    assert_eq!(rescheduled.attempt_count, 1);
    assert_eq!(rescheduled.next_retry_at, Some(400));
    assert_eq!(rescheduled.first_failed_at, 1_800_000_000);
    assert_eq!(rescheduled.last_error.as_deref(), Some("FCM_RETRYABLE"));

    backend
        .mark_succeeded(&failure_key)
        .expect("mark succeeded");
    let latest = backend
        .list_failures(20)
        .expect("list external push failures");
    let stored = latest
        .iter()
        .find(|stored| stored.failure_key() == failure_key)
        .expect("succeeded failure should remain queryable");
    assert_eq!(stored.status, ExternalPushFailureStatus::Succeeded);
    assert_eq!(stored.next_retry_at, None);
    assert_eq!(stored.next_retry_at_or_status, "succeeded");

    let terminal_suffix = unique_suffix("external_push_failure_terminal");
    let terminal = external_push_failure_record(&terminal_suffix, 100);
    let terminal_key = terminal.failure_key();
    backend
        .save_failure(terminal)
        .expect("save terminal external push failure");
    backend
        .mark_terminal(&terminal_key, "provider_disabled")
        .expect("mark terminal");
    assert!(
        backend
            .list_due(1_000, 10)
            .expect("list due after terminal")
            .iter()
            .all(|stored| stored.failure_key() != terminal_key),
        "terminal records must not be due"
    );
}

#[test]
fn postgres_external_push_failure_store_persists_across_instances_skips_without_env() {
    let Some(backend) = postgres_backend() else {
        return;
    };
    let suffix = unique_suffix("external_push_failure_persist");
    let record = external_push_failure_record(&suffix, 100);
    let failure_key = record.failure_key();

    backend
        .save_failure(record)
        .expect("save external push failure");
    drop(backend);

    let Some(reopened) = postgres_backend() else {
        return;
    };
    let latest = reopened
        .list_failures(50)
        .expect("list external push failures after reopen");
    let stored = latest
        .iter()
        .find(|stored| stored.failure_key() == failure_key)
        .expect("saved failure should persist across backend instances");

    assert_eq!(stored.status, ExternalPushFailureStatus::Pending);
    assert_eq!(stored.next_retry_at, Some(100));
    assert_eq!(
        stored.event_id_or_msg_id.as_deref(),
        Some(format!("event-{suffix}").as_str())
    );
}

#[tokio::test]
#[ignore = "slow: requires the task-owned PostgreSQL runner; run with --ignored --exact"]
async fn postgres_external_push_retry_worker_persists_success_after_backend_reopen() {
    // given
    // The worker claims all due rows. Other tests intentionally leave pending failures.
    let url = fresh_updates_postgres_url("updates_push_retry");
    let backend = Arc::new(open_postgres_backend(&url));
    let suffix = unique_suffix("external_push_retry_worker");
    let record = external_push_failure_record(&suffix, 100);
    let failure_key = record.failure_key();
    let user_id = suffix.len() as i64 + 42;
    let device_id = suffix.len() as i64 + 7;
    backend.save_failure(record).expect("save pending failure");

    let token_resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
    token_resolver.insert(test_resolved_device_push_token(
        93_000,
        user_id,
        device_id,
        DevicePushProvider::Fcm,
        "postgres-worker-token",
    ));
    let provider = Arc::new(RecordingProvider {
        calls: AtomicUsize::new(0),
        result: PushResult::Sent,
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
        .run_once(100)
        .await
        .expect("run PostgreSQL retry worker");

    // then
    assert_eq!(report.due, 1);
    assert_eq!(report.retrying, 1);
    assert_eq!(report.succeeded, 1);
    assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
    drop(worker);
    drop(backend);

    let reopened = open_postgres_backend(&url);
    let stored = reopened
        .list_failures(20)
        .expect("list persisted retry result")
        .into_iter()
        .find(|stored| stored.failure_key() == failure_key)
        .expect("retry result should persist after reopen");
    assert_eq!(stored.status, ExternalPushFailureStatus::Succeeded);
    assert!(reopened
        .list_due(10_000, 20)
        .expect("list due after reopen")
        .into_iter()
        .all(|stored| stored.failure_key() != failure_key));
}

/// Drives an initial 503 through the real consumer and a reopened PostgreSQL retry queue.
#[tokio::test]
async fn postgres_transient_push_queues_three_retries_with_exponential_backoff() {
    let url = fresh_updates_postgres_url("transient_push");
    let app_url = format!("{url}&options=-c%20role%3Dab_im_app");
    let worker_url = format!("{url}&options=-c%20role%3Dab_im_worker");
    let app_pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<mp_server::db::DbConnection>::new(
            app_url,
        ))
        .unwrap();
    let store = Arc::new(DieselUpdatesBackend::new(
        app_pool,
        Duration::from_secs(300),
    ));
    let resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
    resolver.insert(test_resolved_device_push_token(
        93_000,
        42,
        7,
        DevicePushProvider::Fcm,
        "fixture-device",
    ));
    let provider = Arc::new(RecordingProvider {
        calls: AtomicUsize::new(0),
        result: PushResult::Transient("HTTP 503".into()),
    });
    let bus = Arc::new(InMemoryBasuEventBus::new());
    let consumer = WriteEventConsumer::new(
        bus.clone(),
        Arc::new(UpdateStateManager::new()),
        Arc::new(MemoryQtsCounter::default()),
        Arc::new(MemoryCleanupTaskStore::default()),
    )
    .with_external_push(vec![provider.clone()], resolver.clone())
    .with_external_push_failure_store(store.clone());
    let mut update = runtime_message(
        93_000,
        None,
        42,
        7,
        1,
        0,
        1,
        1,
        0,
        None,
        None,
        None,
        "push-503-fixture",
    );
    update.update.kind = Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
        message: Some(UkMessage {
            kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                id: 17,
                date: 1,
                peer_id: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 42,
                        app_id: Some(93_000),
                    })),
                }),
                payload: "fixture message".into(),
                ..Default::default()
            })),
        }),
        pts: 1,
        pts_count: 1,
    }));
    bus.publish(UpdatesEvent::PushNotification(PushNotification {
        app_id: 93_000,
        user_id: 42,
        device_ids: vec![7],
        update_message: Some(update),
        push_type: PushType::PtsUpdate,
        seq: None,
    }))
    .unwrap();
    assert_eq!(consumer.consume_once(10), 1);

    // A different connection role reopens the durable queue and advances its clock explicitly.
    let worker_pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<mp_server::db::DbConnection>::new(
            worker_url,
        ))
        .unwrap();
    let queue = Arc::new(DieselUpdatesBackend::new(
        worker_pool,
        Duration::from_secs(300),
    ));
    let first = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Some(first) = queue.list_due(i64::MAX, 10).unwrap().pop() {
                break first;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first 503 should enqueue a durable retry");
    assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
    assert_eq!(first.attempt_count, 0);
    assert_eq!(
        first.event_id_or_msg_id.as_deref(),
        Some("push-503-fixture")
    );
    let first_due = first.next_retry_at.unwrap();
    assert_eq!(first_due, first.first_failed_at + 60);
    drop(consumer);
    drop(store);

    let worker = ExternalPushRetryWorker::new(
        queue.clone(),
        resolver,
        vec![provider.clone()],
        ExternalPushRetryWorkerConfig::default(),
    );
    for (index, due) in [first_due, first_due + 120, first_due + 360]
        .into_iter()
        .enumerate()
    {
        assert_eq!(worker.run_once(due - 1).await.unwrap().due, 0);
        let report = worker.run_once(due).await.unwrap();
        let final_attempt = index == 2;
        assert_eq!(report.rescheduled, usize::from(!final_attempt));
        assert_eq!(report.terminal, usize::from(final_attempt));
        assert_eq!(provider.calls.load(Ordering::Relaxed), index + 2);
    }
    let records = queue.list_failures(10).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].status, ExternalPushFailureStatus::Terminal);
    assert_eq!(records[0].attempt_count, 3);
    queue.enqueue_retry(first).unwrap();
    assert_eq!(worker.run_once(first_due + 1_000).await.unwrap().due, 0);
    assert_eq!(queue.list_failures(10).unwrap(), records);
}

/// Measures committed retry inserts and verifies every record from a separate worker pool.
#[test]
fn postgres_measures_durable_push_retry_enqueue() {
    const SAMPLES: usize = 100;
    const FAILED_AT: i64 = 1_800_000_000;
    const DUE_AT: i64 = FAILED_AT + 60;
    let url = fresh_updates_postgres_url("push_retry_enqueue_baseline");
    let writer = open_postgres_backend(&format!("{url}&options=-c%20role%3Dab_im_app"));
    let mut keys = Vec::with_capacity(SAMPLES);
    let mut times = Vec::with_capacity(SAMPLES);
    for index in 0..SAMPLES {
        let record = ExternalPushFailureRecord::terminal(
            93_000,
            42,
            vec![7],
            Some(7),
            PushType::PtsUpdate,
            "fcm",
            "fixture HTTP 503",
            FAILED_AT,
            "transient",
        )
        .schedule_retry(format!("push-retry-enqueue-{index}"), DUE_AT);
        keys.push(record.failure_key());
        let started = Instant::now();
        writer.enqueue_retry(record).expect("commit a new retry");
        times.push(started.elapsed());
    }
    drop(writer);

    let reopened = open_postgres_backend(&format!("{url}&options=-c%20role%3Dab_im_worker"));
    assert!(reopened.list_due(DUE_AT - 1, SAMPLES).unwrap().is_empty());
    let rows = reopened.list_due(DUE_AT, SAMPLES + 1).unwrap();
    assert_eq!(rows.len(), SAMPLES);
    assert!(rows.iter().all(|row| {
        row.status == ExternalPushFailureStatus::Pending
            && row.attempt_count == 0
            && row.next_retry_at == Some(DUE_AT)
    }));
    keys.sort_unstable();
    let mut stored_keys: Vec<_> = rows.iter().map(|row| row.failure_key()).collect();
    stored_keys.sort_unstable();
    assert_eq!(keys, stored_keys);

    times.sort_unstable();
    let p95 = times[(95 * SAMPLES).div_ceil(100) - 1].as_secs_f64() * 1000.0;
    assert!(p95 > 0.0);
    let receipt =
        serde_json::json!({"samples": SAMPLES, "verifiedPending": rows.len(), "p95Ms": p95});
    println!("IM_PUSH_RETRY_ENQUEUE_RECEIPT {receipt}");
}

/// Uses the deployed constructor with a PostgreSQL login that has no DDL or inherited worker rights.
#[tokio::test]
async fn postgres_retry_worker_uses_transaction_role_from_restricted_startup() {
    let url = fresh_updates_postgres_url("push_worker_role");
    let role = format!("im_push_{}", uuid::Uuid::new_v4().simple());
    let password = uuid::Uuid::new_v4().simple().to_string();
    let mut admin = mp_server::db::DbConnection::establish(&url).unwrap();
    admin
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN PASSWORD '{password}';
         GRANT ab_im_app TO {role};
         GRANT ab_im_worker TO {role} WITH INHERIT FALSE, SET TRUE;"
        ))
        .unwrap();
    let mut restricted = url::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted.set_password(Some(&password)).unwrap();
    let config = UpdatesPoolConfig {
        max_size: 1,
        min_idle: None,
        ..Default::default()
    };
    let backend = Arc::new(
        DieselUpdatesBackend::from_url_with_config(
            restricted.as_str(),
            Duration::from_secs(300),
            &config,
        )
        .expect("startup should use the existing migrated IM schema"),
    );
    let wrong_path = format!("{restricted}&options=-c%20search_path%3Dpublic");
    let startup_error =
        DieselUpdatesBackend::from_url_with_config(&wrong_path, Duration::from_secs(300), &config)
            .err()
            .expect("the configured search path must resolve the IM tables");
    assert!(startup_error.contains("requires the migrated ab_im tables in search_path"));

    let suffix = unique_suffix("push_worker_role");
    let record = external_push_failure_record(&suffix, 100);
    let device_id = record.device_id.unwrap();
    let user_id = record.user_id;
    backend.enqueue_retry(record.clone()).unwrap();
    assert!(backend.list_failures(10).unwrap().is_empty());

    let resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
    resolver.insert(test_resolved_device_push_token(
        record.app_id,
        user_id,
        device_id,
        DevicePushProvider::Fcm,
        "worker-role-device",
    ));
    let provider = Arc::new(RecordingProvider {
        calls: AtomicUsize::new(0),
        result: PushResult::Sent,
    });
    let worker = ExternalPushRetryWorker::new(
        backend.clone(),
        resolver,
        vec![provider.clone()],
        ExternalPushRetryWorkerConfig::default(),
    );
    assert_eq!(worker.run_once(99).await.unwrap().due, 0);
    let report = worker.run_once(100).await.unwrap();
    assert_eq!(report.retrying, 1);
    assert_eq!(report.succeeded, 1);
    assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
    assert!(backend.list_failures(10).unwrap().is_empty());

    let rows = open_postgres_backend(&url).list_failures(10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].failure_key(), record.failure_key());
    assert_eq!(rows[0].status, ExternalPushFailureStatus::Succeeded);

    admin
        .batch_execute(&format!("REVOKE ab_im_worker FROM {role}"))
        .unwrap();
    let error = worker
        .run_once(101)
        .await
        .expect_err("worker requires an explicit role grant");
    assert!(error.to_string().contains("permission denied to set role"));
    assert!(backend.list_failures(10).unwrap().is_empty());
}

/// Keeps the migrated dead-letter table reachable from a login without schema DDL.
#[test]
fn postgres_dead_letter_store_uses_migrated_table_with_restricted_login() {
    #[derive(diesel::QueryableByName)]
    struct CountRow {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        count: i64,
    }

    let url = fresh_updates_postgres_url("restricted_dead_letter");
    let role = format!("im_dlq_{}", uuid::Uuid::new_v4().simple());
    let password = uuid::Uuid::new_v4().simple().to_string();
    let mut admin = mp_server::db::DbConnection::establish(&url).unwrap();
    admin
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN PASSWORD '{password}';
             GRANT ab_im_app TO {role};
             GRANT ab_im_worker TO {role} WITH INHERIT FALSE, SET TRUE;
             ALTER ROLE {role} SET search_path = public;"
        ))
        .unwrap();
    let mut restricted = url::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted.set_password(Some(&password)).unwrap();
    let mut connection = mp_server::db::DbConnection::establish(restricted.as_str()).unwrap();
    connection
        .batch_execute(
            "DO $$ BEGIN
              IF has_schema_privilege('ab_im', 'CREATE') OR has_schema_privilege('public', 'CREATE') THEN
                RAISE EXCEPTION 'fixture login must have no schema CREATE privilege';
              END IF;
            END $$;",
        )
        .unwrap();
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let store = new_sql_store(pool).expect("startup must reuse the migrated IM table");
    let id = "restricted-dead-letter";
    store.save(postgres_dead_letter_record(id, 100)).unwrap();
    let due = store.list_due(100, 10).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, id);
    store.mark_resolved(id, 105).unwrap();

    let canonical: i64 = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM ab_im.updates_dead_letters
         WHERE id = $1 AND tenant_id IS NOT NULL AND status = 'resolved' AND resolved_at = 105",
    )
    .bind::<diesel::sql_types::Text, _>(id)
    .get_result::<CountRow>(&mut admin)
    .unwrap()
    .count;
    assert_eq!(canonical, 1);
    assert!(store.list(10).unwrap().is_empty());
    assert!(store.take(id).unwrap().is_none());
    admin
        .batch_execute(&format!("REVOKE ab_im_worker FROM {role}"))
        .unwrap();
    let error = store.list_due(110, 10).unwrap_err();
    assert!(error.to_string().contains("permission denied to set role"));
}

/// Two database pools compete for a record, then recover it after the winner stops.
#[test]
fn postgres_dead_letter_replay_recovers_expired_claim_and_rejects_stale_result() {
    let url = fresh_updates_postgres_url("dead_letter_replay_ownership");
    let open = || {
        let pool = Pool::builder()
            .max_size(1)
            .build(ConnectionManager::new(&url))
            .unwrap();
        new_sql_store(pool).unwrap()
    };
    let first = open();
    let second = open();
    let id = "concurrent-dead-letter";
    first.save(postgres_dead_letter_record(id, 100)).unwrap();
    let observed_by_first = first.list_replay_due(100, 10).unwrap().pop().unwrap();
    let observed_by_second = second.list_replay_due(100, 10).unwrap().pop().unwrap();
    let barrier = std::sync::Barrier::new(2);
    let (left, right) = std::thread::scope(|threads| {
        let left = threads.spawn(|| {
            barrier.wait();
            first.claim_replay(&observed_by_first, 100, 220).unwrap()
        });
        let right = threads.spawn(|| {
            barrier.wait();
            second.claim_replay(&observed_by_second, 100, 220).unwrap()
        });
        (left.join().unwrap(), right.join().unwrap())
    });
    assert_ne!(
        left.is_some(),
        right.is_some(),
        "only one database session may own the record"
    );
    let original_lease = left.or(right).unwrap();
    assert_eq!(original_lease.attempt_count, 1);
    assert!(first.list_replay_due(219, 10).unwrap().is_empty());
    assert!(second.list_due(220, 10).unwrap().is_empty());

    let interrupted = second.list_replay_due(220, 10).unwrap().pop().unwrap();
    assert_eq!(interrupted.status, DeadLetterStatus::Retrying);
    let replacement = second
        .claim_replay(&interrupted, 220, 340)
        .unwrap()
        .unwrap();
    assert_eq!(replacement.attempt_count, 2);
    assert!(!first
        .finish_replay(&original_lease, DeadLetterReplayOutcome::Resolved(221))
        .unwrap());
    assert!(second
        .finish_replay(&replacement, DeadLetterReplayOutcome::Resolved(222))
        .unwrap());
    assert!(!second
        .finish_replay(&replacement, DeadLetterReplayOutcome::Terminal("stale"))
        .unwrap());
    let resolved = first.list(10).unwrap().pop().unwrap();
    assert_eq!(resolved.status, DeadLetterStatus::Resolved);
    assert_eq!(resolved.resolved_at, Some(222));
    assert_eq!(resolved.attempt_count, 2);
    assert!(first.list_replay_due(340, 10).unwrap().is_empty());
}

#[test]
fn dead_letter_store_lifecycle_runtime_skips_without_env() {
    let Some(store) = postgres_dead_letter_store() else {
        return;
    };
    let suffix = unique_suffix("dead_letter_lifecycle");
    let due_id = format!("postgres-dlq-due-{suffix}");
    let future_id = format!("postgres-dlq-future-{suffix}");

    store
        .save(postgres_dead_letter_record(&due_id, 100))
        .expect("save due dead letter");
    store
        .save(postgres_dead_letter_record(&future_id, 900))
        .expect("save future dead letter");

    let due = store.list_due(200, 10).expect("list due dead letters");
    let matching_due: Vec<_> = due.iter().filter(|record| record.id == due_id).collect();
    assert_eq!(matching_due.len(), 1);
    assert_eq!(matching_due[0].status, DeadLetterStatus::Pending);
    assert_eq!(matching_due[0].next_retry_at, Some(100));
    assert_eq!(matching_due[0].claim_status.as_deref(), Some("claimed"));
    assert!(matching_due[0].watermark_may_have_advanced);

    store.mark_retrying(&due_id, 1, 300).expect("mark retrying");
    assert!(
        store
            .list_due(400, 10)
            .expect("list retrying")
            .iter()
            .all(|record| record.id != due_id),
        "retrying records must not be due"
    );

    store
        .append_attempt(&due_id, "POSTGRES_STILL_DOWN", Some(450))
        .expect("append attempt");
    let due = store.list_due(500, 10).expect("list rescheduled due");
    let retry_due = due
        .iter()
        .find(|record| record.id == due_id)
        .expect("rescheduled record should be due");
    assert_eq!(retry_due.attempt_count, 2);
    assert_eq!(retry_due.last_error.as_deref(), Some("POSTGRES_STILL_DOWN"));
    assert_eq!(
        retry_due.reason, "PTS_STORE_DOWN",
        "append_attempt must preserve original reason"
    );

    store.mark_resolved(&due_id, 600).expect("mark resolved");
    assert!(
        store
            .list_due(700, 10)
            .expect("list resolved")
            .iter()
            .all(|record| record.id != due_id),
        "resolved records must not be due"
    );

    store
        .mark_terminal(&future_id, "manual_review_required")
        .expect("mark terminal");
    assert!(
        store
            .list_due(1_000, 10)
            .expect("list terminal")
            .iter()
            .all(|record| record.id != future_id),
        "terminal records must not be due"
    );
    let records = store.list(50).expect("list records");
    let terminal = records
        .iter()
        .find(|record| record.id == future_id)
        .expect("terminal record should remain queryable");
    assert_eq!(terminal.status, DeadLetterStatus::Terminal);
    assert_eq!(
        terminal.last_error.as_deref(),
        Some("manual_review_required")
    );
}

#[test]
fn postgres_four_layer_fields_round_trip_skips_without_env() {
    let Some(backend) = postgres_backend() else {
        return;
    };
    let suffix = unique_suffix("four_layer_fields");
    let app_id = 90_000;
    let user_id = suffix.len() as i64 + 42;
    let device_id = suffix.len() as i64 + 7;
    let channel_id = suffix.len() as i64 + 1_001;
    let user_key = UpdatePartitionKey::User { app_id, user_id };
    let device_key = UpdatePartitionKey::Device {
        app_id,
        user_id,
        device_id,
    };
    let channel_key = UpdatePartitionKey::Channel { app_id, channel_id };

    let pts = runtime_message(
        app_id,
        None,
        user_id,
        device_id,
        10,
        0,
        101,
        3,
        0,
        None,
        Some(201),
        None,
        &format!("pts-{suffix}"),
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
        &format!("qts-{suffix}"),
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
        &format!("channel-{suffix}"),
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
        &format!("seq-{suffix}"),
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

    let stored_channel = backend
        .list_channel_messages_since(channel_key, 0)
        .expect("list channel");
    assert_eq!(stored_channel.len(), 1);
    assert_eq!(stored_channel[0].channel_id, Some(channel_id));
    assert_eq!(stored_channel[0].pts, 20);
    assert_eq!(stored_channel[0].pts_count, 2);

    let stored_seq = backend.get_after(device_key, 29, 10).expect("get seq");
    assert_eq!(stored_seq.len(), 1);
    assert_eq!(stored_seq[0].seq, 999);
    assert_eq!(stored_seq[0].target_device_id, Some(device_id));
    assert_eq!(stored_seq[0].delivery_seq, Some(30));
    assert_eq!(stored_seq[0].event_id.as_deref(), seq.event_id.as_deref());
}

#[test]
fn postgres_delivery_msg_id_map_rejects_expired_records_skips_without_env() {
    let Some(backend) = postgres_backend() else {
        return;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before epoch")
        .as_secs() as i64;
    let suffix = unique_suffix("msg_id_map");
    let app_id = 91_000;
    let user_id = suffix.len() as i64 + 42;
    let device_id = suffix.len() as i64 + 7;
    let active_msg_id = now.saturating_mul(10).saturating_add(1);
    let expired_msg_id = now.saturating_mul(10).saturating_add(2);
    let active = DeliveryMsgIdMapping {
        app_id,
        user_id,
        device_id,
        msg_id: active_msg_id,
        delivery_seq: 51,
        created_at: now,
        expires_at: now.saturating_add(60),
    };
    let expired = DeliveryMsgIdMapping {
        app_id,
        user_id,
        device_id,
        msg_id: expired_msg_id,
        delivery_seq: 52,
        created_at: now.saturating_sub(120),
        expires_at: now.saturating_sub(1),
    };

    backend.put_mapping(active).expect("put active mapping");
    backend.put_mapping(expired).expect("put expired mapping");

    assert_eq!(
        backend
            .get_mapping(app_id, user_id, device_id, active_msg_id)
            .expect("get active mapping"),
        Some(active)
    );
    assert_eq!(
        backend
            .get_mapping(app_id, user_id, device_id, expired_msg_id)
            .expect("get expired mapping"),
        None,
        "expired msg_id mapping must not confirm L1 ACK"
    );

    backend
        .put_mapping(expired)
        .expect("re-put expired mapping");
    assert_eq!(
        backend
            .delete_expired_mappings(now)
            .expect("delete expired mappings"),
        1
    );
}

#[test]
fn postgres_advance_pts_qts_count_and_push_progress_are_monotonic_skips_without_env() {
    let Some(backend) = postgres_backend() else {
        return;
    };
    let backend = Arc::new(backend);
    let counters = DieselCountersFacade::new(Arc::clone(&backend));
    let suffix = unique_suffix("count_progress");
    let app_id = 92_000;
    let user_id = suffix.len() as i64 + 42;
    let device_id = suffix.len() as i64 + 7;
    let user_key = UpdatePartitionKey::User { app_id, user_id };
    let device_key = UpdatePartitionKey::Device {
        app_id,
        user_id,
        device_id,
    };

    assert_eq!(counters.advance_pts(user_key, 3).expect("advance pts"), 3);
    assert_eq!(counters.advance_pts(user_key, 2).expect("advance pts"), 5);
    assert_eq!(
        counters.current_pts(user_key).expect("current pts"),
        5,
        "PostgreSQL PTS must advance by count, not only +1"
    );

    assert_eq!(counters.advance_qts(device_key, 4).expect("advance qts"), 4);
    assert_eq!(counters.advance_qts(device_key, 1).expect("advance qts"), 5);
    assert_eq!(
        counters.current_qts(device_key).expect("current qts"),
        5,
        "PostgreSQL QTS must advance by count, not only +1"
    );

    assert_eq!(
        backend
            .advance_last_pushed_seq(device_key, 10)
            .expect("advance last seq high"),
        10
    );
    assert_eq!(
        backend
            .advance_last_pushed_seq(device_key, 9)
            .expect("advance last seq low"),
        10,
        "push progress must not move backwards"
    );
}
