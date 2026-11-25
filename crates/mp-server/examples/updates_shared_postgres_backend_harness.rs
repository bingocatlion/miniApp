//! PostgreSQL shared Updates backend harness.
//!
//! Run with:
//! `UAK_UPDATES_PG_DATABASE_URL=postgres://user@127.0.0.1:5432/db \
//!    cargo run --no-default-features --features diesel-backend,kv-fjall \
//!    --example updates_shared_postgres_backend_harness`

#[cfg(not(feature = "diesel-backend"))]
fn main() {
    eprintln!(
        "Example 'updates_shared_postgres_backend_harness' requires feature 'diesel-backend'."
    );
}

#[cfg(feature = "diesel-backend")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use im_protocol::protocol::{
        updates_difference, ApiMethodId, UkUpdate, UpdatesDifference, UpdatesGetDifferenceRequest,
        UpdatesGetDifferenceResponse,
    };
    use im_protocol::server::RpcHandler;
    use im_protocol::RpcContext;
    use mp_server::messaging::update_state::UpdateStateManager;
    use mp_server::messaging::updates_handlers::UpdatesGetDifferenceHandler;
    use mp_server::updates::backends::create_updates_backend_runtime;
    use mp_server::updates::config::{UpdatesConfig, UpdatesStorageBackend};
    use mp_server::updates::event_bus::consumer::WriteEventConsumer;
    use mp_server::updates::manager::UpdatesManager;
    use mp_server::updates::traits::event_bus::UpdatesEventConsumer;
    use mp_server::updates::types::{UpdateMessage, UpdatePartitionKey, UpdatesEvent};
    use prost::Message as ProstMessage;

    const APP_ID: i64 = 9;
    const USER_ID: i64 = 42;
    const DEVICE_ID: i64 = 3;

    struct VecEventConsumer {
        events: Mutex<Option<Vec<UpdatesEvent>>>,
    }

    impl VecEventConsumer {
        fn new(events: Vec<UpdatesEvent>) -> Self {
            Self {
                events: Mutex::new(Some(events)),
            }
        }
    }

    #[async_trait]
    impl UpdatesEventConsumer for VecEventConsumer {
        fn poll_batch(
            &self,
            _limit: usize,
        ) -> Result<Vec<UpdatesEvent>, mp_server::updates::types::UpdatesStorageError> {
            Ok(self
                .events
                .lock()
                .expect("vec events mutex should not be poisoned")
                .take()
                .unwrap_or_default())
        }
    }

    fn postgres_updates_config() -> UpdatesConfig {
        UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Diesel,
            async_write_enabled: true,
            ..UpdatesConfig::default()
        }
    }

    fn diesel_manager() -> Arc<UpdatesManager> {
        let runtime = create_updates_backend_runtime(postgres_updates_config());
        let backend = runtime
            .build_trait_bundle()
            .expect("Diesel PostgreSQL runtime should build a trait bundle");
        Arc::new(UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            postgres_updates_config(),
            backend,
        ))
    }

    fn diesel_backend_bundle() -> mp_server::updates::backends::UpdatesTraitBundle {
        create_updates_backend_runtime(postgres_updates_config())
            .build_trait_bundle()
            .expect("Diesel PostgreSQL runtime should build a trait bundle")
    }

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

    fn rpc_context() -> RpcContext {
        RpcContext::builder()
            .connection_id("updates-shared-postgres-backend-harness".to_string())
            .session_id(1)
            .device_id(DEVICE_ID)
            .user_id(Some(USER_ID))
            .app_id(Some(APP_ID))
            .request_id(1)
            .method_id(ApiMethodId::ApiUpdatesGetdifference as i32)
            .build()
    }

    fn decode_difference(bytes: Vec<u8>) -> UpdatesDifference {
        UpdatesGetDifferenceResponse::decode(bytes.as_slice())
            .expect("difference response should decode")
            .result
            .expect("difference response should include result")
    }

    fn difference_update_count(difference: UpdatesDifference) -> usize {
        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => 0,
            other => panic!("unexpected difference kind: {other:?}"),
        }
    }

    fn read_difference(handler: &UpdatesGetDifferenceHandler) -> UpdatesDifference {
        decode_difference(
            handler
                .handle(
                    &rpc_context(),
                    &difference_request_from_zero().encode_to_vec(),
                )
                .expect("shared PostgreSQL getDifference should return a result"),
        )
    }

    let database_url = std::env::var("UAK_UPDATES_PG_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .map_err(|_| "set UAK_UPDATES_PG_DATABASE_URL or DATABASE_URL for PostgreSQL harness")?;
    std::env::set_var("DATABASE_URL", &database_url);

    let writer_backend = diesel_backend_bundle();

    let message = UpdateMessage {
        app_id: APP_ID,
        channel_id: None,
        user_id: USER_ID,
        device_id: DEVICE_ID,
        pts: 1,
        qts: 0,
        seq: 1,
        pts_count: 1,
        qts_count: 0,
        target_device_id: None,
        account_seq: None,
        delivery_seq: None,
        event_id: None,
        update: UkUpdate { kind: None },
    };

    let consumer = WriteEventConsumer::with_backend(
        VecEventConsumer::new(vec![
            UpdatesEvent::WritePts(message.clone()),
            UpdatesEvent::WritePts(message),
        ]),
        Arc::new(UpdateStateManager::new()),
        writer_backend.clone(),
        Arc::clone(&writer_backend.qts_counter),
    )
    .with_total_shards(2);
    assert_eq!(consumer.consume_once(10), 2);

    let reader_manager = diesel_manager();
    let handler = UpdatesGetDifferenceHandler::new(reader_manager.clone());
    assert_eq!(difference_update_count(read_difference(&handler)), 1);

    let reader_backend = diesel_backend_bundle();
    let key = UpdatePartitionKey::User {
        app_id: APP_ID,
        user_id: USER_ID,
    };
    assert_eq!(reader_backend.pts_counter.current_pts(key).unwrap(), 1);
    reader_backend.pts_counter.advance_pts_to(key, 25)?;
    assert_eq!(reader_backend.pts_counter.current_pts(key).unwrap(), 25);
    reader_backend.qts_counter.advance_qts_to(key, 11)?;
    assert_eq!(reader_backend.qts_counter.current_qts(key).unwrap(), 11);

    println!(
        "updates_shared_postgres_backend_harness ok: database_url={} difference_count=1 advanced_pts=25 advanced_qts=11",
        redacted_database_url(&database_url)
    );
    Ok(())
}

#[cfg(feature = "diesel-backend")]
fn redacted_database_url(database_url: &str) -> String {
    match database_url.rsplit_once('@') {
        Some((scheme_and_auth, host_and_path)) => match scheme_and_auth.split_once("://") {
            Some((scheme, _)) => format!("{scheme}://***@{host_and_path}"),
            None => format!("***@{host_and_path}"),
        },
        None => database_url.to_string(),
    }
}
