//! Exercises Redis startup and recovery through the real server's HTTP readiness endpoint.
#![cfg(all(feature = "diesel-backend", feature = "redis-cache"))]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{
    fs,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use diesel::{
    connection::SimpleConnection, sql_query, sql_types::Text, Connection, PgConnection, RunQueryDsl,
};
use tokio::net::{TcpListener, TcpStream};

/// Opens a restricted serving database whose schema and migration receipts agree.
fn serving_database() -> String {
    let url = pg_test_db::fresh_database_url("redis_startup_runtime");
    let mut admin = PgConnection::establish(&url).unwrap();
    admin
        .batch_execute(concat!(
            "DO $$ BEGIN CREATE ROLE mp_redis_probe_contract LOGIN; ",
            "EXCEPTION WHEN duplicate_object THEN NULL; END $$; ",
            "GRANT mp_identity_readonly TO mp_redis_probe_contract; ",
            "CREATE TABLE public.__diesel_schema_migrations (",
            "version varchar(50) PRIMARY KEY, run_on timestamp NOT NULL DEFAULT now()); ",
            "GRANT SELECT ON public.__diesel_schema_migrations TO mp_redis_probe_contract;"
        ))
        .unwrap();
    for (path, _) in mp_migrations::embedded::EMBEDDED_FILES {
        let Some((set, name)) = path
            .strip_suffix("/up.sql")
            .and_then(|name| name.split_once('/'))
        else {
            continue;
        };
        if set == "im" && !cfg!(feature = "im") {
            continue;
        }
        sql_query("INSERT INTO public.__diesel_schema_migrations(version) VALUES ($1)")
            .bind::<Text, _>(name.split_once('_').unwrap().0.replace('-', ""))
            .execute(&mut admin)
            .unwrap();
    }
    let mut runtime = reqwest::Url::parse(&url).unwrap();
    runtime.set_username("mp_redis_probe_contract").unwrap();
    runtime.set_password(None).unwrap();
    runtime.to_string()
}

/// Boots the isolated API process with the selected Redis endpoint.
fn spawn_server(
    directory: &Path,
    database_url: &str,
    redis_url: &str,
    redis_mode: &str,
    port: u16,
) -> tokio::process::Child {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let locales = directory.join("locales");
    fs::create_dir(&locales).unwrap();
    for name in ["zh-CN.toml", "en-US.toml", "ja-JP.toml"] {
        fs::copy(project.join("locales").join(name), locales.join(name)).unwrap();
    }
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_mp-server"));
    command
        .env_clear()
        .current_dir(directory)
        .env("DATABASE_URL", database_url)
        .env("CASBIN_MODEL_PATH", project.join("casbin/model.conf"))
        .env("MP_ROLE", "api")
        .env("AUDIT_BACKEND", "none")
        .env("STORAGE_BACKEND", "local")
        .env("CACHE_BACKEND", "redis")
        .env("REDIS_URL", redis_url)
        .env("REDIS_MODE", redis_mode)
        .args(["--log-level", "debug"])
        .args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
        .stdout(fs::File::create(directory.join("stdout.log")).unwrap())
        .stderr(fs::File::create(directory.join("stderr.log")).unwrap())
        .kill_on_drop(true);
    for name in [
        "DYLD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "LD_LIBRARY_PATH",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.spawn().unwrap()
}

/// A real server stays ready when Redis starts offline, then sees a real Redis PING recover.
#[tokio::test]
async fn should_serve_degraded_and_recover_when_redis_becomes_reachable() {
    // given
    let database_url = serving_database();
    let fixture = std::env::var("MP_TEST_REDIS_URL")
        .or_else(|_| std::env::var("REDIS_URL"))
        .expect("isolated Redis fixture");
    let mode = std::env::var("MP_TEST_REDIS_MODE").unwrap_or_else(|_| "standalone".into());
    let mut redis_url = reqwest::Url::parse(&fixture).unwrap();
    let upstream = redis_url.socket_addrs(|| Some(6379)).unwrap()[0];
    assert!(upstream.ip().is_loopback());
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    redis_url.set_host(Some("127.0.0.1")).unwrap();
    redis_url
        .set_port(Some(listener.local_addr().unwrap().port()))
        .unwrap();
    let reachable = Arc::new(AtomicBool::new(false));
    let proxy = tokio::spawn({
        let reachable = reachable.clone();
        async move {
            while let Ok((mut client, _)) = listener.accept().await {
                if reachable.load(Ordering::Acquire) {
                    tokio::spawn(async move {
                        if let Ok(mut redis) = TcpStream::connect(upstream).await {
                            let _ = tokio::io::copy_bidirectional(&mut client, &mut redis).await;
                        }
                    });
                }
            }
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = spawn_server(dir.path(), &database_url, redis_url.as_str(), &mode, port);
    let endpoint = format!("http://127.0.0.1:{port}/api/v1/health/ready");
    let client = reqwest::Client::new();

    // when / then
    for (redis_online, expected) in [(false, "degraded"), (true, "ok")] {
        reachable.store(redis_online, Ordering::Release);
        let response = tokio::time::timeout(Duration::from_secs(10), async {
            let mut timer = tokio::time::interval(Duration::from_millis(50));
            loop {
                timer.tick().await;
                assert!(
                    server.try_wait().unwrap().is_none(),
                    "{}",
                    fs::read_to_string(dir.path().join("stderr.log")).unwrap()
                );
                if let Ok(response) = client.get(&endpoint).send().await {
                    break response;
                }
            }
        })
        .await
        .expect("the API should be reachable");
        let status = response.status();
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["checks"]["redis"]["status"], expected, "{body}");
        let overall = if redis_online { "ready" } else { "degraded" };
        assert_eq!(body["status"], overall, "{body}");
    }
    let startup_log = fs::read_to_string(dir.path().join("stdout.log")).unwrap();
    assert!(
        startup_log.lines().any(|line| {
            line.contains("configured platform Redis cache") && line.contains(&mode)
        }),
        "the process should select the requested Redis topology {mode}"
    );
    server.kill().await.unwrap();
    proxy.abort();
}
