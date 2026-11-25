//! PostgreSQL independent-process shared Updates backend harness.
//!
//! Run with:
//! `UAK_UPDATES_PG_DATABASE_URL=postgres://user@127.0.0.1:5432/db \
//!    cargo run --no-default-features --features diesel-backend,kv-fjall \
//!    --example updates_shared_postgres_process_harness`

#[cfg(not(feature = "diesel-backend"))]
fn main() {
    eprintln!(
        "Example 'updates_shared_postgres_process_harness' requires feature 'diesel-backend'."
    );
}

#[cfg(feature = "diesel-backend")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::process::{Command, Stdio};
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

    fn qts_only_difference_request_from_zero() -> UpdatesGetDifferenceRequest {
        UpdatesGetDifferenceRequest {
            pts: 1,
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
            .connection_id("updates-shared-postgres-process-harness".to_string())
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
                .expect("shared PostgreSQL process getDifference should return a result"),
        )
    }

    fn read_qts_difference(handler: &UpdatesGetDifferenceHandler) -> UpdatesDifference {
        decode_difference(
            handler
                .handle(
                    &rpc_context(),
                    &qts_only_difference_request_from_zero().encode_to_vec(),
                )
                .expect("shared PostgreSQL process qts getDifference should return a result"),
        )
    }

    fn key() -> UpdatePartitionKey {
        UpdatePartitionKey::User {
            app_id: APP_ID,
            user_id: USER_ID,
        }
    }

    fn qts_key() -> UpdatePartitionKey {
        UpdatePartitionKey::Device {
            app_id: APP_ID,
            user_id: USER_ID,
            device_id: DEVICE_ID,
        }
    }

    fn run_writer_child() {
        let writer_backend = diesel_backend_bundle();
        let qts_counter = Arc::clone(&writer_backend.qts_counter);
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
            writer_backend,
            qts_counter,
        )
        .with_total_shards(2);
        assert_eq!(consumer.consume_once(10), 2);
        println!("writer ok");
    }

    fn run_qts_writer_child() {
        let writer_backend = diesel_backend_bundle();
        let qts_counter = Arc::clone(&writer_backend.qts_counter);
        let message = UpdateMessage {
            app_id: APP_ID,
            channel_id: None,
            user_id: USER_ID,
            device_id: DEVICE_ID,
            pts: 0,
            qts: 1,
            seq: 2,
            pts_count: 0,
            qts_count: 1,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
            event_id: None,
            update: UkUpdate { kind: None },
        };
        let consumer = WriteEventConsumer::with_backend(
            VecEventConsumer::new(vec![UpdatesEvent::WriteQts(message)]),
            Arc::new(UpdateStateManager::new()),
            writer_backend,
            qts_counter,
        )
        .with_total_shards(2);
        assert_eq!(consumer.consume_once(10), 1);
        println!("qts writer ok");
    }

    fn run_reader_child() {
        let reader_manager = diesel_manager();
        let handler = UpdatesGetDifferenceHandler::new(reader_manager);
        assert_eq!(difference_update_count(read_difference(&handler)), 1);
        let reader_backend = diesel_backend_bundle();
        assert_eq!(reader_backend.pts_counter.current_pts(key()).unwrap(), 1);
        println!("reader ok");
    }

    fn run_qts_reader_child() {
        let reader_manager = diesel_manager();
        let handler = UpdatesGetDifferenceHandler::new(reader_manager);
        assert_eq!(difference_update_count(read_qts_difference(&handler)), 1);
        let reader_backend = diesel_backend_bundle();
        assert_eq!(
            reader_backend.qts_counter.current_qts(qts_key()).unwrap(),
            1
        );
        println!("qts reader ok");
    }

    fn run_advance_child() -> Result<(), Box<dyn std::error::Error>> {
        let backend = diesel_backend_bundle();
        backend.pts_counter.advance_pts_to(key(), 25)?;
        backend.qts_counter.advance_qts_to(key(), 11)?;
        println!("advance ok");
        Ok(())
    }

    fn run_counter_reader_child() {
        let backend = diesel_backend_bundle();
        assert_eq!(backend.pts_counter.current_pts(key()).unwrap(), 25);
        assert_eq!(backend.qts_counter.current_qts(key()).unwrap(), 11);
        println!("counter reader ok");
    }

    fn run_child(mode: &str) -> Result<(), Box<dyn std::error::Error>> {
        match mode {
            "writer" => run_writer_child(),
            "reader" => run_reader_child(),
            "qts-writer" => run_qts_writer_child(),
            "qts-reader" => run_qts_reader_child(),
            "advance" => run_advance_child()?,
            "counter-reader" => run_counter_reader_child(),
            other => return Err(format!("unknown child mode: {other}").into()),
        }
        Ok(())
    }

    fn run_child_process(mode: &str, database_url: &str) -> Result<(), Box<dyn std::error::Error>> {
        let current_exe = std::env::current_exe()?;
        let status = Command::new(current_exe)
            .arg(mode)
            .env("DATABASE_URL", database_url)
            .env("UAK_UPDATES_PG_DATABASE_URL", database_url)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()?;
        if !status.success() {
            return Err(format!("child mode {mode} failed with status {status}").into());
        }
        Ok(())
    }

    let database_url = std::env::var("UAK_UPDATES_PG_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .map_err(|_| "set UAK_UPDATES_PG_DATABASE_URL or DATABASE_URL for PostgreSQL harness")?;
    std::env::set_var("DATABASE_URL", &database_url);

    if let Some(mode) = std::env::args().nth(1) {
        return run_child(&mode);
    }

    run_child_process("writer", &database_url)?;
    run_child_process("reader", &database_url)?;
    run_child_process("qts-writer", &database_url)?;
    run_child_process("qts-reader", &database_url)?;
    run_child_process("advance", &database_url)?;
    run_child_process("counter-reader", &database_url)?;

    println!(
        "updates_shared_postgres_process_harness ok: database_url={} writer_process=ok reader_process=ok difference_count=1 qts_writer_process=ok qts_reader_process=ok qts_difference_count=1 advanced_pts=25 advanced_qts=11",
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
