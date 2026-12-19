//! Contracts for the platform adapter configuration layers.

use std::collections::HashMap;
use std::fs;

use mp_server::{
    config::{adapters, AppConfig, StorageModeConfig},
    roles::RoleSet,
    storage::{CdnSignError, CdnSigner, ObjectKey},
};

/// Loads configuration from the explicit environment of a fixture.
fn load(dir: &std::path::Path, pairs: &[(&str, &str)]) -> AppConfig {
    let env: HashMap<_, _> = pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    AppConfig::load_from(dir, &env).unwrap()
}

/// Invalid blocking thread caps must be rejected before the Actix runtime starts.
#[test]
fn should_reject_zero_http_worker_blocking_threads() {
    let directory = tempfile::tempdir().unwrap();
    let env = HashMap::from([(
        "APP__SERVER__WORKER_MAX_BLOCKING_THREADS".into(),
        "0".into(),
    )]);

    let result = AppConfig::load_from(directory.path(), &env);

    let Err(error) = result else {
        panic!("zero blocking thread cap must fail");
    };
    let message = error.to_string();
    assert!(
        message.contains("server.worker_max_blocking_threads"),
        "{message}"
    );
}

/// File and environment settings share the standard server configuration precedence.
#[test]
fn should_load_http_worker_blocking_thread_cap_from_file_and_environment() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    assert_eq!(load(path, &[]).server.worker_max_blocking_threads, None);

    fs::write(
        path.join("default.toml"),
        "[server]\nworker_max_blocking_threads = 12\n",
    )
    .unwrap();
    assert_eq!(load(path, &[]).server.worker_max_blocking_threads, Some(12));
    assert_eq!(
        load(path, &[("APP__SERVER__WORKER_MAX_BLOCKING_THREADS", "8")])
            .server
            .worker_max_blocking_threads,
        Some(8)
    );
}

/// An incomplete, shared, or short signing key set cannot configure the console.
#[test]
fn should_fail_startup_when_jwt_secret_shorter_than_32_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let dev = "d".repeat(32);
    let tenant = "t".repeat(32);
    let ops = "o".repeat(32);
    let env = |ops: &str| {
        HashMap::from([
            ("JWT_SECRET_DEV".into(), dev.clone()),
            ("JWT_SECRET_TENANT".into(), tenant.clone()),
            ("JWT_SECRET_OPS".into(), ops.into()),
        ])
    };
    for invalid in ["short-ops-key", &dev] {
        let error = AppConfig::load_from(directory.path(), &env(invalid)).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("JWT_SECRET_OPS"), "{message}");
        assert!(!message.contains(invalid), "secret value in error");
    }
    let mut incomplete = env(&ops);
    incomplete.remove("JWT_SECRET_TENANT");
    let error = AppConfig::load_from(directory.path(), &incomplete).unwrap_err();
    assert!(error.to_string().contains("JWT_SECRET_TENANT"));
    let config = AppConfig::load_from(directory.path(), &env(&ops)).unwrap();
    for secret in [dev, tenant, ops] {
        assert!(!format!("{config:?}").contains(&secret));
    }
}

/// A release process can select a remote Vault provider without reading a local key file.
#[test]
fn should_open_vault_kms_in_staging() {
    let directory = tempfile::tempdir().unwrap();
    let config = load(
        directory.path(),
        &[
            ("RUN_MODE", "staging"),
            ("KMS_BACKEND", "vault"),
            ("KMS_VAULT_ADDR", "https://vault.example.invalid"),
            ("KMS_VAULT_TOKEN", "fixture-vault-token"),
            ("KMS_LOCAL_KEY_FILE", "/nonexistent/local.key"),
        ],
    );

    let result = config.kms.open("staging");

    assert!(
        matches!(result, Ok(Some(_))),
        "Vault KMS unavailable: {:?}",
        result.err()
    );
}

/// The configured CDN reference binds both startup configuration and KMS decryption.
#[tokio::test]
async fn should_open_cdn_key_using_the_configured_kms_reference() {
    // given
    let directory = tempfile::tempdir().unwrap();
    let local_key = directory.path().join("kms.key");
    fs::write(&local_key, [0x33_u8; 32]).unwrap();
    let expected_base = "https://cdn.example.test/packages";
    let expected_ref = "local:manifest-sign";
    let envelope_file = directory.path().join("manifest-key.envelope");
    let settings = [
        ("RUN_MODE", "development"),
        ("KMS_BACKEND", "local"),
        ("KMS_LOCAL_KEY_FILE", local_key.to_str().unwrap()),
        ("MANIFEST_CDN_BASE", expected_base),
        ("CDN_SIGN_KEY_REF", expected_ref),
        (
            "CDN_SIGN_KEY_ENVELOPE_FILE",
            envelope_file.to_str().unwrap(),
        ),
        ("PACKAGE_BUCKET", "test-private-packages"),
    ];
    let config = load(directory.path(), &settings);
    assert_eq!(
        config.dist.manifest_cdn_base.as_deref(),
        Some(expected_base)
    );
    assert_eq!(config.dist.cdn_sign_key_ref.as_deref(), Some(expected_ref));
    assert_eq!(
        config.dist.cdn_sign_key_envelope_file.as_deref(),
        Some(envelope_file.as_path())
    );
    assert_eq!(config.dist.package_bucket, "test-private-packages");
    let kms = config.kms.open("development").unwrap().unwrap();
    let envelope = kms.wrap(expected_ref, &[0x81_u8; 32]).await.unwrap();
    let base = config.dist.manifest_cdn_base.as_deref().unwrap();
    let key_ref = config.dist.cdn_sign_key_ref.as_deref().unwrap();

    // when
    let signer = CdnSigner::from_kms(base, kms.as_ref(), key_ref, &envelope)
        .await
        .unwrap();

    // then
    let key = ObjectKey::package(uuid::Uuid::nil(), uuid::Uuid::nil(), uuid::Uuid::nil());
    let url = signer
        .sign(&key, std::time::Duration::from_secs(600))
        .await
        .unwrap();
    assert!(signer.verify(&url.url));

    let mut overridden = settings.to_vec();
    overridden.push(("APP__DIST__CDN_SIGN_KEY_REF", "local:different-reference"));
    let overridden = load(directory.path(), &overridden);
    assert!(matches!(
        CdnSigner::from_kms(
            base,
            kms.as_ref(),
            overridden.dist.cdn_sign_key_ref.as_deref().unwrap(),
            &envelope,
        )
        .await,
        Err(CdnSignError::Kms(_))
    ));
}

/// Keeps each development signing reference independent of the envelope file and rejects release modes.
#[cfg(feature = "diesel-backend")]
#[tokio::test]
async fn should_open_the_configured_local_device_certificate_signing_key() {
    use ed25519_dalek::{Signature, SigningKey};
    use mp_server::security::kms::{DeviceCertificateSigningKey, KmsEnvelopeError};

    let directory = tempfile::tempdir().unwrap();
    let wrapping_path = directory.path().join("wrapping.key");
    let signing_path = directory.path().join("certificate.key");
    let override_path = directory.path().join("next-certificate.key");
    fs::write(&wrapping_path, [0x11; 32]).unwrap();
    fs::write(&signing_path, [0x41; 32]).unwrap();
    fs::write(&override_path, [0x44; 32]).unwrap();
    let reference = format!("local:{}", signing_path.display());
    let overriding = format!("local:{}", override_path.display());
    let settings = [
        ("KMS_BACKEND", "local"),
        ("KMS_LOCAL_KEY_FILE", wrapping_path.to_str().unwrap()),
        ("DEVICE_CERT_SIGNING_KEY_REF", reference.as_str()),
    ];
    let configured = load(directory.path(), &settings);
    let signing = configured
        .kms
        .open_device_certificate_key("development")
        .unwrap()
        .unwrap();
    let expected = SigningKey::from_bytes(&[0x41; 32]).verifying_key();
    assert_eq!(signing.public_key(), expected.to_bytes());
    let input = b"device certificate fixture";
    expected
        .verify_strict(
            input,
            &Signature::from_bytes(&signing.sign(input).await.unwrap()),
        )
        .unwrap();
    assert!(matches!(
        configured.kms.open_device_certificate_key("production"),
        Err(KmsEnvelopeError::LocalForbidden)
    ));
    assert!(load(directory.path(), &[])
        .kms
        .open_device_certificate_key("development")
        .unwrap()
        .is_none());

    let mut explicit = settings.to_vec();
    explicit.push(("APP__KMS__DEVICE_CERT_SIGNING_KEY_REF", &overriding));
    let overridden = load(directory.path(), &explicit);
    let replacement = overridden
        .kms
        .open_device_certificate_key("development")
        .unwrap()
        .unwrap();
    assert_eq!(
        replacement.public_key(),
        SigningKey::from_bytes(&[0x44; 32])
            .verifying_key()
            .to_bytes()
    );
    fs::write(&override_path, [0x44; 31]).unwrap();
    assert!(overridden
        .kms
        .open_device_certificate_key("development")
        .is_err());
}

/// Flat quota settings and app overrides use the same configuration as the API process.
#[test]
fn should_load_manifest_quota_settings_and_proxy_addresses() {
    let directory = tempfile::tempdir().unwrap();
    let defaults = load(directory.path(), &[]).dist;
    assert_eq!(defaults.manifest_rpm_per_token, 60);
    assert_eq!(defaults.manifest_rpm_per_ip, 1200);
    assert_eq!(defaults.manifest_rpm_per_host, 20000);
    assert!(defaults.trusted_proxies.is_empty());

    let selected = load(
        directory.path(),
        &[
            ("DIST_MANIFEST_RPM_PER_TOKEN", "42"),
            ("DIST_MANIFEST_RPM_PER_IP", "300"),
            ("DIST_MANIFEST_RPM_PER_HOST", "1400"),
            ("APP__DIST__MANIFEST_RPM_PER_HOST", "1500"),
            ("TRUSTED_PROXIES", "10.0.0.3,10.0.0.4"),
        ],
    )
    .dist;
    assert_eq!(selected.manifest_rpm_per_token, 42);
    assert_eq!(selected.manifest_rpm_per_ip, 300);
    assert_eq!(selected.manifest_rpm_per_host, 1500);
    assert_eq!(selected.trusted_proxies, "10.0.0.3,10.0.0.4");

    #[cfg(feature = "miniapp-distribution")]
    for invalid in [
        ("DIST_MANIFEST_RPM_PER_HOST", "0"),
        ("TRUSTED_PROXIES", "unlisted.example.test"),
    ] {
        use mp_server::{
            middleware::rate_limit::dist_rate_limit::DistRateLimit, monitoring::SystemMetrics,
        };
        let config = load(directory.path(), &[invalid]);
        assert!(DistRateLimit::from_env(
            &config.dist,
            std::sync::Arc::new(SystemMetrics::default())
        )
        .is_err());
    }
}

/// Distribution lifetimes and device quotas honor the same file and environment layers.
#[test]
fn should_load_distribution_credential_lifetimes_and_launch_quota() {
    let directory = tempfile::tempdir().unwrap();
    let defaults = load(directory.path(), &[]).dist;
    assert_eq!(
        (
            defaults.manifest_token_ttl_days.get(),
            defaults.manifest_token_overlap_days,
            defaults.launch_ticket_ttl_hours.get(),
            defaults.launch_check_rpm_per_device.get(),
        ),
        (30, 7, 24, 30),
    );
    fs::write(
        directory.path().join("default.toml"),
        "[dist]\nmanifest_token_ttl_days = 25\nlaunch_ticket_ttl_hours = 16\n",
    )
    .unwrap();
    let selected = load(
        directory.path(),
        &[
            ("MANIFEST_TOKEN_TTL_DAYS", "22"),
            ("APP__DIST__MANIFEST_TOKEN_TTL_DAYS", "20"),
            ("MANIFEST_TOKEN_OVERLAP_DAYS", "0"),
            ("DIST_LAUNCH_CHECK_RPM_PER_DEVICE", "18"),
        ],
    )
    .dist;
    assert_eq!(
        (
            selected.manifest_token_ttl_days.get(),
            selected.manifest_token_overlap_days,
            selected.launch_ticket_ttl_hours.get(),
            selected.launch_check_rpm_per_device.get(),
        ),
        (20, 0, 16, 18),
    );
    for (alias, value, field) in [
        ("MANIFEST_TOKEN_TTL_DAYS", "0", "manifest_token_ttl_days"),
        (
            "MANIFEST_TOKEN_OVERLAP_DAYS",
            "-1",
            "manifest_token_overlap_days",
        ),
        ("LAUNCH_TICKET_TTL_HOURS", "0", "launch_ticket_ttl_hours"),
        (
            "DIST_LAUNCH_CHECK_RPM_PER_DEVICE",
            "0",
            "launch_check_rpm_per_device",
        ),
    ] {
        let env = HashMap::from([(alias.to_owned(), value.to_owned())]);
        let error = AppConfig::load_from(directory.path(), &env).unwrap_err();
        assert!(error.to_string().contains(field), "{alias}: {error}");
    }
}

/// Flat backend values are visible in one place and in the existing runtime consumers.
#[test]
fn should_parse_all_backend_values_from_env() {
    let dir = tempfile::tempdir().unwrap();
    let config = load(
        dir.path(),
        &[
            ("STORAGE_BACKEND", "direct_s3"),
            ("CACHE_BACKEND", "redis"),
            ("MQ_BACKEND", "nats"),
            ("SEARCH_ENGINE", "typesense"),
            ("ANALYTICS_BACKEND", "duckdb"),
            ("AUDIT_BACKEND", "quickwit"),
        ],
    );
    assert_eq!(config.adapters.storage.backend, "direct_s3");
    assert_eq!(config.adapters.cache.backend, "redis");
    assert_eq!(config.adapters.mq.backend, "nats");
    assert_eq!(config.adapters.search.backend, "typesense");
    assert_eq!(config.adapters.analytics.backend, "duckdb");
    assert_eq!(config.adapters.audit.backend, "quickwit");
    assert_eq!(config.filesystem.storage_mode, StorageModeConfig::DirectS3);
    assert_eq!(config.search.engine, "typesense");
    assert_eq!(config.analytics.backend, "duckdb");
    assert_eq!(config.audit.backend, "quickwit");
}

/// The environment selector enables audit, and an explicit later switch can still disable it.
#[test]
fn should_enable_the_selected_audit_backend_unless_explicitly_disabled() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("default.toml"),
        "[audit]\nenabled = false\nbackend = 'none'",
    )
    .unwrap();
    let enabled = load(dir.path(), &[("AUDIT_BACKEND", "file")]);
    assert!(enabled.audit.is_enabled());
    assert_eq!(enabled.audit.backend, "file");
    let disabled = load(
        dir.path(),
        &[
            ("AUDIT_BACKEND", "quickwit"),
            ("APP__AUDIT__ENABLED", "false"),
        ],
    );
    assert!(!disabled.audit.is_enabled());
    assert_eq!(disabled.audit.backend, "quickwit");
}

/// A higher layer wins regardless of whether it uses the legacy or canonical key.
#[test]
fn should_apply_normal_precedence_to_legacy_and_new_selector_paths() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("default.toml"),
        "[adapters.storage]\nbackend = 'direct_s3'\n[adapters.search]\nbackend = 'typesense'",
    )
    .unwrap();
    fs::write(
        dir.path().join("development.toml"),
        "[filesystem]\nstorage_mode = 'local'\n[search]\nengine = 'meilisearch'",
    )
    .unwrap();
    fs::write(
        dir.path().join("local.toml"),
        "[analytics]\nbackend = 'clickhouse'\n[adapters.analytics]\nbackend = 'duckdb'",
    )
    .unwrap();

    let files = load(dir.path(), &[]);
    assert_eq!(files.adapters.storage.backend, "local");
    assert_eq!(files.adapters.search.backend, "meilisearch");
    assert_eq!(files.adapters.analytics.backend, "duckdb");
    let overridden = load(
        dir.path(),
        &[
            ("STORAGE_BACKEND", "direct_s3"),
            ("SEARCH_ENGINE", "none"),
            ("APP__FILESYSTEM__STORAGE_MODE", "proxy_s3"),
            ("APP__SEARCH__ENGINE", "typesense"),
            ("APP__ADAPTERS__SEARCH__BACKEND", "meilisearch"),
        ],
    );
    assert_eq!(overridden.adapters.storage.backend, "proxy_s3");
    assert_eq!(
        overridden.filesystem.storage_mode,
        StorageModeConfig::ProxyS3
    );
    assert_eq!(overridden.adapters.search.backend, "meilisearch");
    assert_eq!(overridden.search.engine, "meilisearch");
}

/// Compiled adapters pass validation without opening any live service connections.
#[test]
fn should_accept_compiled_adapter_selectors() {
    let dir = tempfile::tempdir().unwrap();
    let config = load(
        dir.path(),
        &[
            (
                "STORAGE_BACKEND",
                if cfg!(feature = "s3-storage") {
                    "direct_s3"
                } else {
                    "local"
                },
            ),
            (
                "CACHE_BACKEND",
                if cfg!(feature = "redis-cache") {
                    "redis"
                } else {
                    "none"
                },
            ),
            (
                "MQ_BACKEND",
                if cfg!(feature = "mq-nats") {
                    "nats"
                } else {
                    "basu"
                },
            ),
            (
                "AUDIT_BACKEND",
                if cfg!(feature = "diesel-backend") {
                    "db"
                } else {
                    "file"
                },
            ),
            ("SEARCH_ENGINE", "none"),
            ("ANALYTICS_BACKEND", "none"),
        ],
    );
    adapters::validate(&config, &RoleSet::parse("all").unwrap()).unwrap();
}

/// Both shipped profiles document the search worker controls with safe defaults.
#[test]
fn should_ship_search_worker_settings_in_both_profiles() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config");
    for profile in ["default", "development"] {
        let text = fs::read_to_string(directory.join(format!("{profile}.toml"))).unwrap();
        let settings: toml::Value = toml::from_str(&text).unwrap();
        for (key, expected) in [
            ("indexer_batch", 500),
            ("max_attempts", 10),
            ("old_index_retention_hours", 24),
        ] {
            assert_eq!(
                settings
                    .get("search")
                    .and_then(|section| section.get(key))
                    .and_then(toml::Value::as_integer),
                Some(expected),
                "{profile}.toml must declare search.{key}"
            );
        }
    }
    let config = load(&directory, &[]);
    assert_eq!(config.search.indexer_batch(), 500);
    assert_eq!(config.search.indexer_max_attempts(), 10);
    assert_eq!(config.search.old_index_retention_hours(), 24);
}

/// Search tuning follows TOML, flat overrides, then explicit APP overrides.
#[test]
fn should_apply_search_worker_setting_overrides() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("default.toml"),
        "[search]\nindexer_batch = 16\nmax_attempts = 4\nold_index_retention_hours = 48",
    )
    .unwrap();
    let config = load(
        directory.path(),
        &[
            ("SEARCH_INDEXER_BATCH", "8"),
            ("APP__SEARCH__INDEXER_BATCH", "2"),
            ("SEARCH_MAX_ATTEMPTS", "3"),
        ],
    );
    assert_eq!(config.search.indexer_batch(), 2);
    assert_eq!(config.search.indexer_max_attempts(), 3);
    assert_eq!(config.search.old_index_retention_hours(), 48);
}

/// An invalid setting identifies the failed startup input.
#[test]
fn should_reject_search_worker_settings_that_violate_limits() {
    let directory = tempfile::tempdir().unwrap();
    for (key, value) in [
        ("SEARCH_INDEXER_BATCH", "0"),
        ("SEARCH_INDEXER_BATCH", "501"),
        ("SEARCH_MAX_ATTEMPTS", "0"),
        ("SEARCH_OLD_INDEX_RETENTION_HOURS", "23"),
    ] {
        let env = HashMap::from([(key.to_owned(), value.to_owned())]);
        let error = AppConfig::load_from(directory.path(), &env).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}

/// Both shipped profiles declare the durable analytics outbox policy.
#[test]
fn should_ship_analytics_outbox_settings_in_both_profiles() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config");
    for profile in ["default", "development"] {
        let file = directory.join(format!("{profile}.toml"));
        let raw: toml::Value = toml::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        for (key, expected) in [("flush_batch", 1_000), ("outbox_retention_days", 7)] {
            assert_eq!(
                raw.get("analytics")
                    .and_then(|section| section.get(key))
                    .and_then(toml::Value::as_integer),
                Some(expected),
                "{profile}.toml must declare analytics.{key}"
            );
        }
    }
    let config = load(&directory, &[]);
    assert_eq!(config.analytics.outbox.flush_batch(), 1_000);
    assert_eq!(config.analytics.outbox.retention_days(), 7);
    assert_eq!(config.analytics.duckdb.directory, "data/analytics");
    assert_eq!(config.analytics.clickhouse.user, "default");
    assert!(config.analytics.clickhouse.cluster.is_none());
}

/// Both outbox inputs follow the standard layer order and remain bounded.
#[test]
fn should_resolve_and_validate_analytics_outbox_settings() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("default.toml"),
        "[analytics]\nflush_batch = 100\noutbox_retention_days = 21",
    )
    .unwrap();
    let config = load(
        directory.path(),
        &[
            ("ANALYTICS_FLUSH_BATCH", "10"),
            ("APP__ANALYTICS__FLUSH_BATCH", "1"),
            ("ANALYTICS_OUTBOX_RETENTION_DAYS", "14"),
            ("ANALYTICS_DUCKDB_DIR", "isolated-analytics"),
            ("CLICKHOUSE_URL", "http://127.0.0.1:28123"),
            ("CLICKHOUSE_DATABASE", "analytics_test"),
            ("CLICKHOUSE_USER", "test_role"),
            ("CLICKHOUSE_PASSWORD", "fixture-only"),
            ("CLICKHOUSE_CLUSTER", "test_cluster"),
        ],
    );
    assert_eq!(config.analytics.outbox.flush_batch(), 1);
    assert_eq!(config.analytics.outbox.retention_days(), 14);
    assert_eq!(config.analytics.duckdb.directory, "isolated-analytics");
    assert_eq!(config.analytics.clickhouse.url, "http://127.0.0.1:28123");
    assert_eq!(config.analytics.clickhouse.database, "analytics_test");
    assert_eq!(config.analytics.clickhouse.user, "test_role");
    assert_eq!(
        config.analytics.clickhouse.password.expose(),
        "fixture-only"
    );
    assert_eq!(
        config.analytics.clickhouse.cluster.as_deref(),
        Some("test_cluster")
    );
    for (key, value) in [
        ("ANALYTICS_FLUSH_BATCH", "0"),
        ("ANALYTICS_FLUSH_BATCH", "1001"),
        ("ANALYTICS_OUTBOX_RETENTION_DAYS", "6"),
    ] {
        let variables = HashMap::from([(key.to_owned(), value.to_owned())]);
        let error = AppConfig::load_from(directory.path(), &variables).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}

/// The Redis namespace uses the same precedence as the other adapter settings.
#[test]
fn should_resolve_the_configured_redis_key_prefix() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("default.toml"),
        "[redis]\nkey_prefix = 'mp:file:'",
    )
    .unwrap();
    fs::write(
        directory.path().join("development.toml"),
        "[redis]\nkey_prefix = 'mp:dev-file:'",
    )
    .unwrap();
    assert_eq!(
        load(directory.path(), &[]).redis.key_prefix.as_deref(),
        Some("mp:dev-file:")
    );
    let flat = load(directory.path(), &[("REDIS_KEY_PREFIX", "mp:flat:")]);
    assert_eq!(flat.redis.key_prefix.as_deref(), Some("mp:flat:"));
    let explicit = load(
        directory.path(),
        &[
            ("REDIS_KEY_PREFIX", "mp:flat:"),
            ("APP__REDIS__KEY_PREFIX", "mp:app:"),
        ],
    );
    assert_eq!(explicit.redis.key_prefix.as_deref(), Some("mp:app:"));

    let env = HashMap::from([("REDIS_KEY_PREFIX".to_owned(), "   ".to_owned())]);
    let error = AppConfig::load_from(directory.path(), &env).unwrap_err();
    assert!(error.to_string().contains("REDIS_KEY_PREFIX"), "{error}");
}

/// Both shipped profiles document optional namespace and CDN settings with safe defaults.
#[test]
fn should_ship_optional_redis_and_cdn_settings_in_both_profiles() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config");
    for profile in ["default", "development"] {
        let text = fs::read_to_string(directory.join(format!("{profile}.toml"))).unwrap();
        for example in [
            "# key_prefix =",
            "# manifest_cdn_base =",
            "# cdn_sign_key_ref =",
        ] {
            assert!(
                text.lines().any(|line| line.starts_with(example)),
                "{profile}: {example}"
            );
        }
    }
    let config = load(&directory, &[]);
    assert!(config.redis.key_prefix.is_none());
    assert!(config.dist.manifest_cdn_base.is_none());
    assert!(config.dist.cdn_sign_key_ref.is_none());
}
