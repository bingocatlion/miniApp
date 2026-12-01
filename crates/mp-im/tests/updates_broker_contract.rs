#![cfg(feature = "server")]

use mp_im::updates::{
    event_bus::broker::{encode_broker_event, publish_best_effort},
    types::{decode_event_msgpack, UpdatePartitionKey, UpdatesEvent, UpdatesStorageError},
};

/// Publishes the same event bytes and key through a caller-injected broker on either runtime path.
#[test]
fn should_preserve_partition_and_publication_result_across_runtime_contexts() {
    let event = UpdatesEvent::DeviceOnline {
        app_id: 9,
        user_id: 42,
        device_id: 3,
    };
    let encoded = encode_broker_event(&event).unwrap();
    let key = std::str::from_utf8(encoded.partition_key.as_deref().unwrap()).unwrap();
    assert_eq!(
        UpdatePartitionKey::from_db_key(key),
        Some(UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42
        })
    );
    assert!(matches!(
        decode_event_msgpack(&encoded.payload).unwrap(),
        UpdatesEvent::DeviceOnline {
            app_id: 9,
            user_id: 42,
            device_id: 3
        }
    ));

    let unavailable = publish_best_effort(async {
        Err(UpdatesStorageError::Unavailable(
            "broker unavailable".into(),
        ))
    });
    assert!(matches!(
        unavailable,
        Err(UpdatesStorageError::Unavailable(reason)) if reason == "broker unavailable"
    ));

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (sent, mut received) = tokio::sync::oneshot::channel();
            publish_best_effort(async move {
                sent.send(encoded.payload).unwrap();
                Ok(())
            })
            .unwrap();
            assert!(matches!(
                received.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ));
            let payload = tokio::time::timeout(std::time::Duration::from_secs(1), received)
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(
                decode_event_msgpack(&payload).unwrap(),
                UpdatesEvent::DeviceOnline {
                    app_id: 9,
                    user_id: 42,
                    device_id: 3
                }
            ));
        });
}
