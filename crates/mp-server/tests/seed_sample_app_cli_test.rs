//! PostgreSQL contract for the non-production sample app seed command.

#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{
    path::Path,
    process::{Command, Output},
};

use diesel::{
    sql_query,
    sql_types::{BigInt, Binary, Text},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::host_key::derive_sign_key;
use mp_server::security::kms::{KmsEnvelope, LocalKmsEnvelope};
use serde_json::Value;

#[derive(Debug, PartialEq, Eq, QueryableByName)]
struct Inventory {
    #[diesel(sql_type = BigInt)]
    tenants: i64,
    #[diesel(sql_type = BigInt)]
    tenant_keys: i64,
    #[diesel(sql_type = BigInt)]
    hosts: i64,
    #[diesel(sql_type = BigInt)]
    keys: i64,
    #[diesel(sql_type = BigInt)]
    host_audits: i64,
    #[diesel(sql_type = BigInt)]
    orgs: i64,
    #[diesel(sql_type = BigInt)]
    owners: i64,
}

#[derive(QueryableByName)]
struct StoredKeys {
    #[diesel(sql_type = Binary)]
    tenant_key_enc: Vec<u8>,
    #[diesel(sql_type = Binary)]
    sign_key_enc: Vec<u8>,
}

/// Count the durable rows affected by the command in a disposable database.
fn inventory(conn: &mut PgConnection) -> Inventory {
    sql_query(
        "SELECT (SELECT count(*) FROM public.tenants) AS tenants,
                (SELECT count(*) FROM public.tenants WHERE tenant_key_enc IS NOT NULL) AS tenant_keys,
                (SELECT count(*) FROM mp_identity.host_app WHERE user_source = 'host') AS hosts,
                (SELECT count(*) FROM mp_identity.host_app_key
                 WHERE environment = 'production' AND state = 'active') AS keys,
                (SELECT count(*) FROM mp_audit.audit_log
                 WHERE action IN ('host_app.create', 'host_key.create')) AS host_audits,
                (SELECT count(*) FROM mp_developer.developer_org WHERE state = 'active') AS orgs,
                (SELECT count(*) FROM mp_developer.developer_member
                 WHERE state = 'active' AND role = 'owner') AS owners",
    )
    .get_result(conn)
    .unwrap()
}

/// Build a command with only the fixture's local dependencies.
fn seed_command(url: &str, cwd: &Path, mode: Option<&str>, cli_mode: Option<&str>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mp-server"));
    command
        .current_dir(cwd)
        .env_clear()
        .env("DATABASE_URL", url)
        .env("KMS_BACKEND", "local")
        .env("KMS_LOCAL_KEY_FILE", cwd.join("wrapper.key"))
        .env("KMS_HOST_KEY_WRAP_REF", "demo-host")
        .env("KMS_TENANT_KEY_WRAP_REF", "demo-tenant");
    if let Some(mode) = mode {
        command.env("RUN_MODE", mode);
    }
    if let Some(mode) = cli_mode {
        command.args(["--env", mode]);
    }
    command.args(["seed", "sample-app"]);
    command
}

/// Invoke the real binary without enrolling the host for IM.
fn seed(url: &str, cwd: &Path, mode: Option<&str>, cli_mode: Option<&str>) -> Output {
    seed_command(url, cwd, mode, cli_mode).output().unwrap()
}

/// Publishes the package once and rejects a different ZIP for the same seed alias and version.
#[cfg(feature = "miniapp-distribution")]
#[tokio::test]
async fn should_publish_sample_once_and_keep_its_original_zip() {
    use std::io::Write;

    use mp_server::{
        config::LocalStorageConfig,
        storage::{LocalStorageBackend, StorageBackend},
    };
    use sha2::{Digest, Sha256};
    use zip::{write::SimpleFileOptions, ZipWriter};

    #[derive(QueryableByName)]
    struct Published {
        #[diesel(sql_type = Text)]
        storage_key: String,
        #[diesel(sql_type = BigInt)]
        version_code: i64,
    }

    let url = pg_test_db::fresh_database_url("seed_sample_release");
    let cwd = tempfile::tempdir().unwrap();
    let root = cwd.path();
    std::fs::write(root.join("wrapper.key"), [42_u8; 32]).unwrap();
    std::fs::write(root.join("config.json"),
        br#"{"appId":"wxsample1","name":"Dimina sample","path":"pages/index","versionName":"1.0.0"}"#,
    ).unwrap();
    let package = root.join("wxsample1.zip");
    let make_zip = |contents: &[u8]| {
        let mut zip = ZipWriter::new(std::fs::File::create(&package).unwrap());
        zip.start_file("main/app-config.json", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(br#"{"app":{"pages":["pages/index"]}}"#)
            .unwrap();
        zip.start_file("main/logic.js", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(contents).unwrap();
        zip.finish().unwrap();
    };
    let storage_root = root.join("objects");
    let run = || {
        seed_command(&url, root, Some("development"), None)
            .env("STORAGE_BACKEND", "local")
            .env("FS_LOCAL_BASE_PATH", &storage_root)
            .env("PACKAGE_BUCKET", "private")
            .arg("--package")
            .arg(&package)
            .output()
            .unwrap()
    };
    make_zip(b"console.log('first')");
    let bytes = std::fs::read(&package).unwrap();
    let first = receipt(run());
    let second = receipt(run());
    assert!(first["host_key_secret"].is_string());
    assert!(second.get("host_key_secret").is_none());
    assert_eq!(first["release"], second["release"]);
    assert_eq!(first["release"]["app_alias"], "wxsample1");
    assert_eq!(
        first["release"]["sha256"],
        hex::encode(Sha256::digest(&bytes))
    );
    let mut conn = PgConnection::establish(&url).unwrap();
    let [release]: [Published; 1] = sql_query(
        "SELECT artifact.storage_key, release.version_code
         FROM mp_miniapp.miniapp app
         JOIN mp_miniapp.miniapp_version version ON version.miniapp_id = app.id
         JOIN mp_miniapp.package_artifact artifact ON artifact.id = version.package_id
         JOIN mp_release.release release ON release.version_id = version.id
         JOIN mp_release.miniapp_host_binding binding ON binding.miniapp_id = app.id
         WHERE app.app_alias = 'wxsample1' AND app.listing = 'listed'
           AND version.state = 'online' AND release.state = 'active'
           AND release.slot = 'stable' AND release.ratio = 100 AND binding.state = 'approved'",
    )
    .load::<Published>(&mut conn)
    .unwrap()
    .try_into()
    .ok()
    .expect("one published app with its validated package and approved host");
    assert_eq!(first["release"]["version_code"], release.version_code);
    let storage = LocalStorageBackend::new(LocalStorageConfig {
        base_path: storage_root.display().to_string(),
        ..Default::default()
    });
    assert_eq!(
        storage
            .download("private", &release.storage_key)
            .await
            .unwrap(),
        bytes
    );
    make_zip(b"console.log('replacement')");
    let conflict = run();
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("different publication"));
    assert_eq!(
        storage
            .download("private", &release.storage_key)
            .await
            .unwrap(),
        bytes
    );
}

/// The IM option reuses the sample host and returns two durable host account references.
#[cfg(feature = "im")]
#[test]
fn sample_im_enrollment_reuses_host_and_demo_users() {
    use diesel::sql_types::Uuid as SqlUuid;
    use mp_kernel::ids::PublicIdKind;
    use uuid::Uuid;

    #[derive(QueryableByName)]
    struct ImInventory {
        #[diesel(sql_type = BigInt)]
        mappings: i64,
        #[diesel(sql_type = BigInt)]
        users: i64,
        #[diesel(sql_type = BigInt)]
        sessions: i64,
    }

    let url = pg_test_db::fresh_database_url("seed_im");
    let cwd = tempfile::tempdir().unwrap();
    std::fs::write(cwd.path().join("wrapper.key"), [42_u8; 32]).unwrap();
    let base = receipt(seed(&url, cwd.path(), Some("development"), None));
    assert!(base.get("im").is_none());
    let seed_im = || {
        receipt(
            seed_command(&url, cwd.path(), Some("development"), None)
                .arg("--with-im")
                .output()
                .unwrap(),
        )
    };
    let first = seed_im();
    let repeated = seed_im();
    assert!(first.get("host_key_secret").is_none());
    assert!(repeated.get("host_key_secret").is_none());
    assert_eq!(first, repeated);
    assert_eq!(first["host_ref"], base["host_ref"]);
    assert_eq!(first["host_key"], base["host_key"]);
    let im = &first["im"];
    assert!(im["app_id"].as_i64().is_some_and(|id| id > 0));
    let users = im["users"].as_array().expect("missing demo user receipts");
    assert_eq!(users.len(), 2);
    assert_ne!(users[0]["user_ref"], users[1]["user_ref"]);
    assert_ne!(users[0]["host_user_id"], users[1]["host_user_id"]);
    for user in users {
        assert!(PublicIdKind::EndUser
            .decode(user["user_ref"].as_str().unwrap())
            .is_some());
    }
    let host = Uuid::from_u128(
        PublicIdKind::Host
            .decode(first["host_ref"].as_str().unwrap())
            .unwrap(),
    );
    let mut db = PgConnection::establish(&url).unwrap();
    let rows: ImInventory = sql_query(
        "SELECT
           (SELECT count(*) FROM ab_im.tenant_app_id_mappings WHERE ab_app_id = $1) AS mappings,
           (SELECT count(*) FROM mp_auth.mp_user WHERE host_app_id = $1 AND source = 'host') AS users,
           (SELECT count(*) FROM mp_dist.host_session WHERE host_app_id = $1) AS sessions",
    )
    .bind::<SqlUuid, _>(host)
    .get_result(&mut db)
    .unwrap();
    assert_eq!((rows.mappings, rows.users, rows.sessions), (1, 2, 0));
}

/// Require a successful receipt without dumping its one-time secret on failure.
fn receipt(output: Output) -> Value {
    assert!(
        output.status.success(),
        "sample app seed failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("sample app seed did not print a JSON receipt")
}

/// Reject unsafe modes before the database is even needed, including CLI overrides.
#[test]
fn forbidden_run_modes_never_write_seed_rows() {
    let url = pg_test_db::fresh_database_url("seed_mode");
    let mut db = PgConnection::establish(&url).unwrap();
    let before = inventory(&mut db);
    let cwd = tempfile::tempdir().unwrap();
    for (mode, cli_mode) in [
        (Some("production"), None),
        (Some("production"), Some("development")),
        (Some("development"), Some("production")),
        (Some("test"), None),
        (None, None),
    ] {
        for database in [&*url, "invalid://must-not-open"] {
            let output = seed(database, cwd.path(), mode, cli_mode);
            assert!(!output.status.success(), "seed mode unexpectedly accepted");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains("seed sample-app requires RUN_MODE=development or staging"),
                "seed preflight rejected for the wrong reason: {stderr}",
            );
        }
    }
    assert_eq!(inventory(&mut db), before);
}

/// Staging may enter CLI preflight but cannot enable the development-only envelope provider.
#[test]
fn staging_rejects_local_kms_before_writing() {
    let url = pg_test_db::fresh_database_url("seed_staging");
    let mut db = PgConnection::establish(&url).unwrap();
    let before = inventory(&mut db);
    let cwd = tempfile::tempdir().unwrap();
    for (mode, cli_mode) in [
        ("staging", Some("development")),
        ("development", Some("staging")),
    ] {
        let output = seed(&url, cwd.path(), Some(mode), cli_mode);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr)
            .contains("local KMS requires RUN_MODE=development"));
    }
    assert_eq!(inventory(&mut db), before);
}

/// Concurrent first runs produce one fixture, one secret, and identical public receipts.
#[tokio::test]
async fn sample_identity_is_idempotent_and_prints_the_host_secret_once() {
    let url = pg_test_db::fresh_database_url("seed_identity");
    let mut db = PgConnection::establish(&url).unwrap();
    let before = inventory(&mut db);
    let cwd = tempfile::tempdir().unwrap();
    std::fs::write(cwd.path().join("wrapper.key"), [42_u8; 32]).unwrap();
    let (mut first, mut second) = std::thread::scope(|scope| {
        let run = || receipt(seed(&url, cwd.path(), Some("development"), None));
        let first = scope.spawn(run);
        let second = scope.spawn(run);
        (first.join().unwrap(), second.join().unwrap())
    });
    let sources = [&mut first, &mut second]
        .into_iter()
        .filter_map(|value| value.as_object_mut().unwrap().remove("host_key_secret"))
        .collect::<Vec<_>>();
    assert!(sources.len() == 1 && sources[0].as_str().is_some_and(|value| !value.is_empty()));
    for (field, prefix) in [
        ("tenant_ref", "mp_tnt_"),
        ("host_ref", "mp_host_"),
        ("host_key", "hk_"),
        ("developer_org_ref", "mp_org_"),
    ] {
        assert!(
            first[field]
                .as_str()
                .is_some_and(|value| value.starts_with(prefix)),
            "{field}"
        );
    }
    assert_eq!(first, second);
    let repeated = receipt(seed(&url, cwd.path(), Some("development"), None));
    assert!(repeated.get("host_key_secret").is_none());
    assert_eq!(repeated, first);
    assert_eq!(
        inventory(&mut db),
        Inventory {
            tenants: before.tenants + 1,
            tenant_keys: before.tenant_keys + 1,
            hosts: before.hosts + 1,
            keys: before.keys + 1,
            host_audits: before.host_audits + 2,
            orgs: before.orgs + 1,
            owners: before.owners + 1,
        }
    );

    let keys = sql_query(
        "SELECT t.tenant_key_enc, k.sign_key_enc
         FROM public.tenants t
         JOIN mp_identity.host_app h ON h.tenant_id = t.id
         JOIN mp_identity.host_app_key k ON k.host_app_id = h.id
         WHERE t.tenant_ref = $1 AND h.host_ref = $2 AND k.host_key = $3",
    )
    .bind::<Text, _>(first["tenant_ref"].as_str().unwrap())
    .bind::<Text, _>(first["host_ref"].as_str().unwrap())
    .bind::<Text, _>(first["host_key"].as_str().unwrap())
    .get_result::<StoredKeys>(&mut db)
    .unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &cwd.path().join("wrapper.key")).unwrap();
    let tenant_key = kms
        .unwrap("demo-tenant", &keys.tenant_key_enc)
        .await
        .unwrap();
    assert_eq!(tenant_key.len(), 32);
    let stored = kms.unwrap("demo-host", &keys.sign_key_enc).await.unwrap();
    let expected = derive_sign_key(
        first["host_key"].as_str().unwrap(),
        sources[0].as_str().unwrap(),
    );
    assert!(
        stored.as_slice() == expected.as_slice(),
        "receipt secret fails host key derivation"
    );
}
