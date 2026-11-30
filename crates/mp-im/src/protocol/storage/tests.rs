use super::*;
use std::io::{self, Write};
use std::sync::{Mutex, OnceLock};

use tracing_subscriber::fmt::MakeWriter;

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[derive(Clone, Default)]
struct CapturedLogs {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl CapturedLogs {
    fn text(&self) -> String {
        let bytes = self.bytes.lock().expect("captured logs mutex poisoned");
        String::from_utf8(bytes.clone()).expect("captured logs should be utf-8")
    }
}

struct CapturedLogWriter {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl Write for CapturedLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes
            .lock()
            .expect("captured logs mutex poisoned")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for CapturedLogs {
    type Writer = CapturedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        CapturedLogWriter {
            bytes: Arc::clone(&self.bytes),
        }
    }
}

struct EnvVarGuard {
    key: &'static str,
    original: Option<String>,
}

impl EnvVarGuard {
    fn set(key: &'static str, value: Option<&str>) -> Self {
        let original = std::env::var(key).ok();
        match value {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        Self { key, original }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        if let Some(value) = &self.original {
            std::env::set_var(self.key, value);
        } else {
            std::env::remove_var(self.key);
        }
    }
}

fn build_memory_storage_for_test() -> SharedServerStorage {
    build_protocol_storage(&ProtocolStorageConfig {
        backend: ProtocolStorageBackend::Memory,
        postgres_url: None,
    })
    .expect("build memory storage")
}

fn build_unique_suffix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .try_into()
        .unwrap_or(i64::MAX)
}

async fn assert_device_and_random_roundtrip_for_storage(
    storage: &(dyn ServerStorage + Send + Sync),
    backend_label: &str,
) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let suffix = build_unique_suffix().abs();
    let base_device_id = now
        .saturating_mul(10_000)
        .saturating_add((suffix % 9_000) + 1000);
    let device_record = DeviceRecord {
        device_id: base_device_id,
        symmetric_key: vec![1, 2, 3, 4],
        device_info: Some(format!("{}-test-device", backend_label)),
        user_id: Some(42),
        created_at: now,
        expires_at: now + 3600,
    };
    let random_key = format!("protocol-{}-test-random-{}", backend_label, base_device_id);
    let random_record = RandomRecord {
        value: vec![7, 8, 9],
        device_id: Some(base_device_id),
        created_at: now,
        expires_at: now + 3600,
    };

    storage
        .store_device_id(base_device_id)
        .await
        .expect("store id");
    assert!(storage
        .device_id_exists(base_device_id)
        .await
        .expect("device exists"));

    storage
        .store_device_record(device_record.clone())
        .await
        .expect("store device record");
    let loaded = storage
        .get_device_record(base_device_id)
        .await
        .expect("load device record")
        .expect("device record should exist");
    assert_eq!(loaded.device_id, device_record.device_id);
    assert_eq!(loaded.symmetric_key, device_record.symmetric_key);
    assert_eq!(loaded.device_info, device_record.device_info);
    assert_eq!(loaded.user_id, device_record.user_id);

    assert!(storage
        .update_device_user_id(base_device_id, 99)
        .await
        .expect("update user id"));
    let updated = storage
        .get_device_record(base_device_id)
        .await
        .expect("load updated device")
        .expect("updated device should exist");
    assert_eq!(updated.user_id, Some(99));

    storage
        .store_random(&random_key, random_record.clone())
        .await
        .expect("store random");
    let loaded_random = storage
        .get_random(&random_key)
        .await
        .expect("load random")
        .expect("random should exist");
    assert_eq!(loaded_random.value, random_record.value);
    assert_eq!(loaded_random.device_id, random_record.device_id);

    let stats = storage.get_stats().await.expect("stats");
    assert!(stats.device_count >= 1);
    assert!(stats.random_count >= 1);

    storage
        .delete_random(&random_key)
        .await
        .expect("delete random");
    storage
        .delete_device_record(base_device_id)
        .await
        .expect("delete device record");
}

async fn assert_cleanup_expired_for_storage(
    storage: &(dyn ServerStorage + Send + Sync),
    backend_label: &str,
) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let suffix = build_unique_suffix().abs();
    let expired_device_id = now
        .saturating_mul(10_000)
        .saturating_add((suffix % 9_000) + 2000);
    let expired_key = format!(
        "protocol-{}-expired-random-{}",
        backend_label, expired_device_id
    );

    storage
        .store_device_record(DeviceRecord {
            device_id: expired_device_id,
            symmetric_key: vec![3, 1, 4],
            device_info: Some(format!("{}-expired-device", backend_label)),
            user_id: Some(1),
            created_at: now - 3600,
            expires_at: now - 1,
        })
        .await
        .expect("store expired device");

    storage
        .store_random(
            &expired_key,
            RandomRecord {
                value: vec![5, 6, 7],
                device_id: Some(expired_device_id),
                created_at: now - 3600,
                expires_at: now - 1,
            },
        )
        .await
        .expect("store expired random");

    let _ = storage.cleanup_expired().await.expect("cleanup expired");

    let device = storage
        .get_device_record(expired_device_id)
        .await
        .expect("load device after cleanup");
    let random = storage
        .get_random(&expired_key)
        .await
        .expect("load random after cleanup");
    assert!(device.is_none());
    assert!(random.is_none());

    storage
        .delete_random(&expired_key)
        .await
        .expect("cleanup leftover random");
    storage
        .delete_device_record(expired_device_id)
        .await
        .expect("cleanup leftover device");
}

#[test]
fn protocol_storage_backend_unknown_falls_back_to_postgres() {
    let _lock = env_lock().lock().expect("env lock poisoned");
    let _guard = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("unknown-backend"));
    assert_eq!(
        ProtocolStorageBackend::from_env(),
        ProtocolStorageBackend::Postgres
    );
}

#[test]
fn protocol_storage_backend_defaults_to_postgres_when_unset() {
    let _lock = env_lock().lock().expect("env lock poisoned");
    let _guard = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", None);
    assert_eq!(
        ProtocolStorageBackend::from_env(),
        ProtocolStorageBackend::Postgres
    );
}

#[test]
fn protocol_storage_backend_redb_is_no_longer_supported() {
    // Migration S2 (Q8): embedded redb server storage removed; PostgreSQL is authoritative.
    let _lock = env_lock().lock().expect("env lock poisoned");
    let _guard = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("redb"));
    assert_eq!(
        ProtocolStorageBackend::from_env(),
        ProtocolStorageBackend::Postgres
    );
}

#[test]
fn protocol_storage_slow_query_threshold_defaults_and_can_be_disabled() {
    assert_eq!(
        protocol_storage_slow_query_threshold_from_env_value(None),
        Some(Duration::from_millis(
            DEFAULT_PROTOCOL_STORAGE_SLOW_QUERY_MS
        ))
    );
    assert_eq!(
        protocol_storage_slow_query_threshold_from_env_value(Some("250")),
        Some(Duration::from_millis(250))
    );
    assert_eq!(
        protocol_storage_slow_query_threshold_from_env_value(Some("0")),
        None
    );
    assert_eq!(
        protocol_storage_slow_query_threshold_from_env_value(Some("not-a-number")),
        Some(Duration::from_millis(
            DEFAULT_PROTOCOL_STORAGE_SLOW_QUERY_MS
        ))
    );
}

#[test]
fn protocol_storage_slow_query_detection_uses_threshold_inclusively() {
    let threshold = Some(Duration::from_millis(100));
    assert!(!protocol_storage_operation_is_slow(
        Duration::from_millis(99),
        threshold
    ));
    assert!(protocol_storage_operation_is_slow(
        Duration::from_millis(100),
        threshold
    ));
    assert!(!protocol_storage_operation_is_slow(
        Duration::from_millis(10_000),
        None
    ));
}

#[test]
fn protocol_storage_slow_query_log_is_filterable_and_sanitized_json() {
    let captured = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(captured.clone())
        .finish();

    tracing::subscriber::with_default(subscriber, || {
        log_protocol_storage_slow_operation(
            "postgres",
            "protocol_storage.postgres.get_device_record",
            Duration::from_millis(5),
            Some(Duration::from_millis(1)),
        );
    });

    let output = captured.text();
    assert!(
        output.contains("\"target\":\"repository_slow_query\""),
        "protocol storage slow-query logs must use the shared route target: {output}"
    );
    assert!(output.contains("\"message\":\"protocol storage slow query\""));
    assert!(output.contains("\"backend\":\"postgres\""));
    assert!(output.contains("\"repository\":\"protocol_storage\""));
    assert!(output.contains("\"op_name\":\"protocol_storage.postgres.get_device_record\""));
    assert!(output.contains("\"elapsed_ms\":5"));
    assert!(output.contains("\"threshold_ms\":1"));
    assert!(
        !output.contains("select ")
            && !output.contains("insert ")
            && !output.contains("update ")
            && !output.contains("delete ")
            && !output.contains("symmetric_key")
            && !output.contains("random_value"),
        "protocol storage slow-query logs must not include raw SQL or protocol payloads: {output}"
    );
}

#[test]
fn protocol_storage_slow_query_logs_disable_when_threshold_is_zero() {
    let captured = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(captured.clone())
        .finish();

    tracing::subscriber::with_default(subscriber, || {
        log_protocol_storage_slow_operation(
            "postgres",
            "protocol_storage.postgres.get_device_record",
            Duration::from_millis(100),
            None,
        );
    });

    assert!(
        captured.text().trim().is_empty(),
        "disabled protocol storage slow-query thresholds must not emit logs"
    );
}

#[tokio::test]
async fn memory_backend_device_and_random_roundtrip() {
    let storage = build_memory_storage_for_test();
    assert_device_and_random_roundtrip_for_storage(storage.inner().as_ref(), "memory").await;
}

#[tokio::test]
async fn memory_backend_cleanup_expired_records() {
    let storage = build_memory_storage_for_test();
    assert_cleanup_expired_for_storage(storage.inner().as_ref(), "memory").await;
}

#[cfg(feature = "postgres")]
#[test]
fn protocol_storage_backend_postgres_enabled() {
    let _lock = env_lock().lock().expect("env lock poisoned");
    let _guard = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("postgres"));
    assert_eq!(
        ProtocolStorageBackend::from_env(),
        ProtocolStorageBackend::Postgres
    );
}

#[cfg(feature = "postgres")]
#[test]
fn postgres_backend_requires_url() {
    let _lock = env_lock().lock().expect("env lock poisoned");
    let _guard_backend = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("postgres"));
    let _guard_url = EnvVarGuard::set("PROTOCOL_STORAGE_POSTGRES_URL", None);
    let _guard_db_url = EnvVarGuard::set("DATABASE_URL", None);

    let result = build_protocol_storage(&ProtocolStorageConfig::from_env());
    assert!(result.is_err());
}

#[cfg(feature = "postgres")]
fn try_postgres_storage_for_test() -> Option<PostgresServerStorageAdapter> {
    let _lock = env_lock().lock().ok()?;
    let database_url = std::env::var("PROTOCOL_STORAGE_POSTGRES_URL")
        .ok()
        .or_else(|| std::env::var("DATABASE_URL").ok());

    let Some(database_url) = database_url else {
        println!(
            "⚠️ Skipping protocol postgres storage tests: PROTOCOL_STORAGE_POSTGRES_URL/DATABASE_URL not set"
        );
        return None;
    };

    match PostgresServerStorageAdapter::new(&database_url) {
        Ok(storage) => Some(storage),
        Err(error) => {
            println!(
                "⚠️ Skipping protocol postgres storage tests: initialization failed: {}",
                error
            );
            None
        }
    }
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_backend_device_and_random_roundtrip() {
    let Some(storage) = try_postgres_storage_for_test() else {
        return;
    };
    assert_device_and_random_roundtrip_for_storage(&storage, "postgres").await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_backend_cleanup_expired_records() {
    let Some(storage) = try_postgres_storage_for_test() else {
        return;
    };
    assert_cleanup_expired_for_storage(&storage, "postgres").await;
}
