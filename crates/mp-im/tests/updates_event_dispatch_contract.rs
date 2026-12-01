#![cfg(feature = "server")]

use mp_im::routing::update_state::UpdateStateManager;
use mp_im::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
use mp_im::updates::event_bus::authorization_policy::AuthorizationPolicyVersions;
use mp_im::updates::event_bus::batch::{process_pending_batch, PendingUpdatesBatch};
use mp_im::updates::event_bus::device_lifecycle::DeviceLifecycle;
use mp_im::updates::event_bus::dispatch::{UpdatesEventDispatcher, UpdatesEventHost};
use mp_im::updates::event_bus::write_events::{WriteEventApplier, WriteEventStorage};
use mp_im::updates::traits::{cleanup::CleanupTaskStore, counters::QtsCounter};
use mp_im::updates::types::{CleanupTaskType, PushNotification, UpdatePartitionKey, UpdatesEvent};

struct NoHostEffects;

impl UpdatesEventHost for NoHostEffects {
    /// QTS confirmation alone must not deliver a notification.
    fn deliver(&self, _: &PushNotification, _: Option<&str>) -> Result<(), String> {
        panic!("unexpected notification")
    }

    /// QTS confirmation must be handled by the IM dispatcher.
    fn handle_platform_event(&self, _: &UpdatesEvent) -> Result<(), String> {
        panic!("unexpected platform event")
    }
}

/// A host can consume a decoded device acknowledgement using independent IM stores.
#[test]
fn should_schedule_scoped_qts_cleanup_when_consuming_an_acknowledgement() {
    // given
    let state = UpdateStateManager::with_default_app_id(|| 9);
    let counter = MemoryQtsCounter::default();
    let cleanup = MemoryCleanupTaskStore::default();
    let policies = AuthorizationPolicyVersions::default();
    let dispatcher = UpdatesEventDispatcher {
        writes: WriteEventApplier::new(WriteEventStorage::Legacy(&state), None, &|_| {}),
        devices: DeviceLifecycle::new(None, &cleanup, 4),
        qts_counter: &counter,
        policy_versions: &policies,
        policy_invalidator: None,
    };
    let partition = UpdatePartitionKey::Device {
        app_id: 9,
        user_id: 42,
        device_id: 3,
    };
    let batch = PendingUpdatesBatch::from_events(vec![UpdatesEvent::QtsConfirmed {
        app_id: 9,
        user_id: 42,
        device_id: 3,
        confirmed_qts: 12,
    }]);

    // when
    let processed = process_pending_batch(
        batch,
        0,
        |event| dispatcher.dispatch(event, &NoHostEffects, None::<fn(usize, Option<u64>)>),
        |_| panic!("unexpected dead letter"),
    )
    .acknowledge_blocking();

    // then
    assert_eq!(processed, 1);
    assert_eq!(counter.get_confirmed_qts(partition).unwrap(), 12);
    let task = cleanup
        .get_by_id("qts-confirmed:9:42:3:12")
        .unwrap()
        .unwrap();
    assert_eq!(task.partition, partition);
    assert_eq!(task.shard_id, partition.shard_id(4) as i32);
    assert_eq!(task.task_type, CleanupTaskType::QtsConfirmedCleanup);
}
