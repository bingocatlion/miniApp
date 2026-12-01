use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use im_protocol::protocol::ApiMethodId;
use im_protocol::protocol::{
    input_channel, uk_update, updates_channel_difference, updates_difference, InputChannel,
    InputChannelCtor, UkUpdate, UpdateDeleteChannelMessagesCtor, UpdateNewMessageCtor,
    UpdatesChannelDifference, UpdatesDifference, UpdatesGetChannelDifferenceRequest,
    UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse,
};
use im_protocol::server::RpcHandler;
use im_protocol::RpcContext;
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::messaging::updates_handlers::UpdatesGetDifferenceHandler;
use mp_server::monitoring::SystemMetrics;
use mp_server::updates::config::{UpdatesConfig, UpdatesStorageBackend};
use mp_server::updates::manager::UpdatesManager;
use mp_server::updates::traits::push_delivery::PushDeliveryBridge;
use mp_server::updates::types::PushNotification;
use prost::Message;

fn difference_request_from_zero() -> UpdatesGetDifferenceRequest {
    UpdatesGetDifferenceRequest {
        pts: 0,
        pts_limit: None,
        pts_total_limit: None,
        date: 0,
        qts: 0,
        qts_limit: None,
        ..Default::default()
    }
}

fn channel_difference_request_from_zero(channel_id: i64) -> UpdatesGetChannelDifferenceRequest {
    UpdatesGetChannelDifferenceRequest {
        force: None,
        channel: Some(InputChannel {
            kind: Some(input_channel::Kind::InputChannel(InputChannelCtor {
                channel_id,
                access_hash: 0,
                app_id: None,
            })),
        }),
        filter: None,
        pts: 0,
        limit: 10,
    }
}

fn pts_update(pts: i32, pts_count: i32) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
            message: None,
            pts,
            pts_count,
        })),
    }
}

fn assert_difference_update_count(difference: UpdatesDifference, expected: usize) {
    let actual = match difference.kind {
        Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
        Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => value.other_updates.len(),
        Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => 0,
        other => panic!("unexpected difference kind: {:?}", other),
    };
    assert_eq!(actual, expected);
}

fn assert_channel_difference_update_count(difference: UpdatesChannelDifference, expected: usize) {
    let actual = match difference.kind {
        Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
            value.other_updates.len()
        }
        Some(updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(_)) => 0,
        Some(updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(_)) => 0,
        other => panic!("unexpected channel difference kind: {:?}", other),
    };
    assert_eq!(actual, expected);
}

fn context(app_id: i64, user_id: i64, device_id: i64) -> RpcContext {
    RpcContext::builder()
        .connection_id("updates-async-difference-test".to_string())
        .session_id(1)
        .device_id(device_id)
        .user_id(Some(user_id))
        .app_id(Some(app_id))
        .request_id(1)
        .method_id(ApiMethodId::ApiUpdatesGetdifference as i32)
        .build()
}

fn decode_handler_difference(bytes: Vec<u8>) -> UpdatesDifference {
    UpdatesGetDifferenceResponse::decode(bytes.as_slice())
        .expect("handler response should decode")
        .result
        .expect("handler response should include difference")
}

fn decode_handler_channel_difference(bytes: Vec<u8>) -> UpdatesChannelDifference {
    im_protocol::protocol::UpdatesGetChannelDifferenceResponse::decode(bytes.as_slice())
        .expect("handler response should decode")
        .result
        .expect("handler response should include channel difference")
}

#[derive(Default)]
struct RecordingPushDeliveryBridge {
    delivered: AtomicUsize,
    notifications: Mutex<Vec<PushNotification>>,
}

impl RecordingPushDeliveryBridge {
    fn delivered_count(&self) -> usize {
        self.delivered.load(Ordering::Relaxed)
    }

    fn notifications(&self) -> Vec<PushNotification> {
        self.notifications
            .lock()
            .expect("notification lock should not be poisoned")
            .clone()
    }
}

impl PushDeliveryBridge for RecordingPushDeliveryBridge {
    fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
        self.delivered.fetch_add(1, Ordering::Relaxed);
        self.notifications
            .lock()
            .expect("notification lock should not be poisoned")
            .push(notification.clone());
        Ok(())
    }
}

#[test]
fn manager_built_consumer_makes_async_pts_visible_to_difference_idempotently() {
    let manager = UpdatesManager::with_config(
        Arc::new(UpdateStateManager::new()),
        UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            async_write_enabled: true,
            ..UpdatesConfig::default()
        },
    );
    let app_id = 9;
    let user_id = 42;
    let device_id = 3;
    let seeded = manager.next_user_state_for_app(app_id, user_id);

    manager.record_user_update_for_app_device(
        app_id,
        user_id,
        device_id,
        seeded.pts,
        seeded.seq,
        pts_update(seeded.pts as i32, 1),
    );

    let before_consume = manager
        .compute_get_difference(app_id, user_id, device_id, &difference_request_from_zero())
        .expect("difference before consume should succeed");
    assert_difference_update_count(before_consume, 1);

    let consumer = manager
        .build_event_consumer()
        .expect("manager should build event consumer from runtime bus");
    assert_eq!(consumer.consume_once(10), 1);

    let after_consume = manager
        .compute_get_difference(app_id, user_id, device_id, &difference_request_from_zero())
        .expect("difference after consume should succeed");
    assert_difference_update_count(after_consume, 1);

    assert_eq!(consumer.consume_once(10), 0);
    let after_duplicate_poll = manager
        .compute_get_difference(app_id, user_id, device_id, &difference_request_from_zero())
        .expect("difference after duplicate poll should succeed");
    assert_difference_update_count(after_duplicate_poll, 1);
}

#[test]
fn get_difference_handler_records_runtime_metrics_visible_in_prometheus_output() {
    let manager = Arc::new(UpdatesManager::with_config(
        Arc::new(UpdateStateManager::new()),
        UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            async_write_enabled: true,
            ..UpdatesConfig::default()
        },
    ));
    let metrics = Arc::new(SystemMetrics::default());
    manager.set_system_metrics(Arc::clone(&metrics));

    let app_id = 0;
    let user_id = 45;
    let device_id = 6;
    let seeded = manager.next_user_state_for_app(app_id, user_id);
    manager.record_user_update_for_app_device(
        app_id,
        user_id,
        device_id,
        seeded.pts,
        seeded.seq,
        pts_update(seeded.pts as i32, 1),
    );

    let handler = UpdatesGetDifferenceHandler::new(Arc::clone(&manager));
    let difference = decode_handler_difference(
        handler
            .handle(
                &context(app_id, user_id, device_id),
                &difference_request_from_zero().encode_to_vec(),
            )
            .expect("handler should return difference"),
    );

    assert_difference_update_count(difference, 1);
    assert_eq!(
        metrics
            .updates
            .sync_get_difference_total
            .load(Ordering::Relaxed),
        1
    );

    let mut output = String::new();
    metrics.updates.append_prometheus_metrics(&mut output, 1.0);
    assert!(output.contains("updates_get_difference_total 1"));
    assert!(output.contains("backend_updates_get_difference_duration_seconds_count 1"));
    assert!(
        output.contains("backend_updates_get_difference_duration_seconds_bucket{le=\"+Inf\"} 1")
    );
    assert!(!output.contains("user_id"));
    assert!(!output.contains("device_id"));
}

#[test]
fn get_channel_difference_handler_records_runtime_metrics_visible_in_prometheus_output() {
    let manager = Arc::new(UpdatesManager::with_config(
        Arc::new(UpdateStateManager::new()),
        UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            async_write_enabled: true,
            ..UpdatesConfig::default()
        },
    ));
    let metrics = Arc::new(SystemMetrics::default());
    manager.set_system_metrics(Arc::clone(&metrics));

    let app_id = 0;
    let user_id = 46;
    let device_id = 7;
    let channel_id = 777;
    let seeded = manager.next_channel_state(channel_id);
    manager.record_channel_update_for_app_device(
        app_id,
        channel_id,
        device_id,
        seeded.pts,
        1,
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                UpdateDeleteChannelMessagesCtor {
                    channel_id,
                    messages: vec![9001],
                    pts: seeded.pts as i32,
                    pts_count: 1,
                },
            )),
        },
    );

    let handler = mp_server::messaging::updates_handlers::UpdatesGetChannelDifferenceHandler::new(
        Arc::clone(&manager),
    )
    .with_authorization(|_| Ok(()));
    let channel_difference = decode_handler_channel_difference(
        handler
            .handle(
                &context(app_id, user_id, device_id),
                &channel_difference_request_from_zero(channel_id).encode_to_vec(),
            )
            .expect("handler should return channel difference"),
    );

    assert_channel_difference_update_count(channel_difference, 1);
    assert_eq!(
        metrics
            .updates
            .sync_get_channel_difference_total
            .load(Ordering::Relaxed),
        1
    );

    let mut output = String::new();
    metrics.updates.append_prometheus_metrics(&mut output, 1.0);
    assert!(output.contains("updates_get_channel_difference_total 1"));
    assert!(output.contains("backend_updates_get_channel_difference_duration_seconds_count 1"));
    assert!(output
        .contains("backend_updates_get_channel_difference_duration_seconds_bucket{le=\"+Inf\"} 1"));
    assert!(!output.contains("user_id"));
    assert!(!output.contains("channel_id"));
}

#[test]
fn get_difference_handler_reads_async_pts_after_manager_built_consumer_applies_event() {
    let manager = Arc::new(UpdatesManager::with_config(
        Arc::new(UpdateStateManager::new()),
        UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            async_write_enabled: true,
            ..UpdatesConfig::default()
        },
    ));
    let app_id = 9;
    let user_id = 43;
    let device_id = 4;
    let seeded = manager.next_user_state_for_app(app_id, user_id);

    manager.record_user_update_for_app_device(
        app_id,
        user_id,
        device_id,
        seeded.pts,
        seeded.seq,
        pts_update(seeded.pts as i32, 1),
    );

    let handler = UpdatesGetDifferenceHandler::new(Arc::clone(&manager));
    let request = difference_request_from_zero();
    let request_bytes = request.encode_to_vec();
    let rpc_context = context(app_id, user_id, device_id);

    let before_consume = decode_handler_difference(
        handler
            .handle(&rpc_context, &request_bytes)
            .expect("handler should return difference before consume"),
    );
    assert_difference_update_count(before_consume, 1);

    let consumer = manager
        .build_event_consumer()
        .expect("manager should build event consumer from runtime bus");
    assert_eq!(consumer.consume_once(10), 1);

    let after_consume = decode_handler_difference(
        handler
            .handle(&rpc_context, &request_bytes)
            .expect("handler should return difference after consume"),
    );
    assert_difference_update_count(after_consume, 1);

    assert_eq!(consumer.consume_once(10), 0);
    let after_duplicate_poll = decode_handler_difference(
        handler
            .handle(&rpc_context, &request_bytes)
            .expect("handler should remain idempotent after duplicate poll"),
    );
    assert_difference_update_count(after_duplicate_poll, 1);
}

#[test]
fn manager_built_consumer_delivers_realtime_push_without_difference_persistence() {
    let manager = Arc::new(UpdatesManager::with_config(
        Arc::new(UpdateStateManager::new()),
        UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            async_write_enabled: true,
            ..UpdatesConfig::default()
        },
    ));
    let metrics = Arc::new(SystemMetrics::default());
    manager.set_system_metrics(Arc::clone(&metrics));

    let app_id = 9;
    let user_id = 44;
    let device_id = 5;
    let before_state = manager.compute_get_state(app_id, user_id, device_id);

    let packet =
        manager.push_realtime_for_app_device(app_id, user_id, device_id, UkUpdate { kind: None });
    assert!(
        packet.kind.is_some(),
        "realtime push should still build a UkUpdates packet"
    );

    let bridge = Arc::new(RecordingPushDeliveryBridge::default());
    let consumer = manager
        .build_event_consumer()
        .expect("manager should build event consumer from runtime bus")
        .with_push_delivery(bridge.clone() as Arc<dyn PushDeliveryBridge>)
        .with_metrics(Arc::clone(&metrics));

    assert_eq!(consumer.consume_once(10), 1);
    assert_eq!(bridge.delivered_count(), 1);

    let notifications = bridge.notifications();
    assert_eq!(notifications.len(), 1);
    let notification = &notifications[0];
    assert_eq!(notification.app_id, app_id);
    assert_eq!(notification.user_id, user_id);
    assert_eq!(notification.device_ids, vec![device_id]);
    assert!(notification.update_message.is_some());

    assert_eq!(
        metrics.updates.push_delivered_total.load(Ordering::Relaxed),
        1
    );
    assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 0);

    let after_state = manager.compute_get_state(app_id, user_id, device_id);
    assert_eq!(after_state.pts, before_state.pts);
    assert_eq!(after_state.qts, before_state.qts);
    assert_eq!(after_state.seq, before_state.seq);

    let handler = UpdatesGetDifferenceHandler::new(Arc::clone(&manager));
    let difference = decode_handler_difference(
        handler
            .handle(
                &context(app_id, user_id, device_id),
                &difference_request_from_zero().encode_to_vec(),
            )
            .expect("handler should return empty difference after realtime push"),
    );
    assert_difference_update_count(difference, 0);

    assert_eq!(consumer.consume_once(10), 0);
}
