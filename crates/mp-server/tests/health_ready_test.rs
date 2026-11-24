//! f2 task 5.14: readiness — blocking probes decide 503, degraded ones keep 200.

use actix_web::{test as atest, web, App};
use futures_util::future::LocalBoxFuture;
use mp_server::health::{self, FnProbe, HealthProbes, ProbeState, ReadinessProbe};
use mp_server::middleware::{HttpRateLimitConfig, HttpRateLimiter};
use std::sync::Arc;
use std::time::Duration;

#[cfg(all(feature = "diesel-backend", feature = "s3-storage"))]
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

/// A loopback proxy whose shutdown ends every connection to a disposable fixture.
#[cfg(all(feature = "diesel-backend", feature = "s3-storage"))]
struct FixtureProxy {
    address: std::net::SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

#[cfg(all(feature = "diesel-backend", feature = "s3-storage"))]
impl FixtureProxy {
    /// Opens a dedicated address so the test can disconnect one dependency independently.
    async fn start(upstream: std::net::SocketAddr) -> Self {
        use tokio::{
            io::copy_bidirectional,
            net::{TcpListener, TcpStream},
            task::JoinSet,
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut client, _)) = accepted else { break };
                        connections.spawn(async move {
                            if let Ok(mut server) = TcpStream::connect(upstream).await {
                                let _ = copy_bidirectional(&mut client, &mut server).await;
                            }
                        });
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        });
        Self { address, task }
    }

    /// Closes the listener and stops all accepted connections.
    async fn stop(mut self) {
        self.task.abort();
        assert!((&mut self.task).await.unwrap_err().is_cancelled());
    }
}

#[cfg(all(feature = "diesel-backend", feature = "s3-storage"))]
impl Drop for FixtureProxy {
    /// Cleans up the fixture even if an assertion panics.
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn fixed(name: &'static str, state: ProbeState) -> Arc<dyn ReadinessProbe> {
    Arc::new(FnProbe::new(
        name,
        move || -> LocalBoxFuture<'static, ProbeState> {
            let s = state.clone();
            Box::pin(async move { s })
        },
    ))
}

fn healthy_except(name: &'static str, down: Arc<dyn ReadinessProbe>) -> HealthProbes {
    let mut probes: Vec<Arc<dyn ReadinessProbe>> = [
        "db",
        "migrations",
        "audit",
        "storage",
        "redis",
        "search",
        "analytics",
        "im",
    ]
    .into_iter()
    .filter(|n| *n != name)
    .map(|n| fixed(n, ProbeState::Ok))
    .collect();
    probes.push(down);
    HealthProbes(probes)
}

async fn get_ready(probes: HealthProbes) -> (u16, serde_json::Value) {
    let app = atest::init_service(
        App::new()
            .app_data(web::Data::new(probes))
            .configure(health::configure),
    )
    .await;
    let req = atest::TestRequest::get()
        .uri("/api/v1/health/ready")
        .to_request();
    let res = atest::call_service(&app, req).await;
    let status = res.status().as_u16();
    (status, atest::read_body_json(res).await)
}

/// The file backend must report a path that can no longer be opened for append.
#[actix_web::test]
async fn should_fail_readiness_when_audit_path_cannot_be_appended() {
    use mp_server::{audit::AuditLogManager, config::AuditConfig};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("audit.log");
    let mut config = AuditConfig {
        enabled: true,
        backend: "file".into(),
        ..Default::default()
    };
    config.file.path = path.to_str().unwrap().into();
    let manager = Arc::new(
        AuditLogManager::with_config(
            &config,
            #[cfg(feature = "diesel-backend")]
            None,
        )
        .await
        .unwrap(),
    );
    let probe = health::audit_probe(Some(manager));
    let (status, body) = get_ready(healthy_except("audit", probe.clone())).await;
    assert_eq!(status, 200, "{body}");

    std::fs::rename(&path, directory.path().join("previous.log")).unwrap();
    std::fs::create_dir(&path).unwrap();
    let (status, body) = get_ready(healthy_except("audit", probe)).await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["checks"]["audit"]["status"], "down");
    assert_eq!(
        body["checks"]["audit"]["error"],
        "audit backend unavailable"
    );
}

/// Exercises the selected Quickwit client against a local HTTP fixture.
#[actix_web::test]
async fn should_fail_readiness_when_quickwit_reports_unavailable() {
    use actix_web::{HttpResponse, HttpServer};
    use mp_server::{audit::AuditLogManager, config::AuditConfig};
    use std::{
        net::TcpListener,
        sync::atomic::{AtomicBool, Ordering},
    };

    let available = web::Data::new(AtomicBool::new(true));
    let state = available.clone();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = HttpServer::new(move || {
        App::new()
            .app_data(state.clone())
            .route("/api/v1/indexes", web::post().to(HttpResponse::Created))
            .route(
                "/api/v1/cluster",
                web::get().to(|state: web::Data<AtomicBool>| async move {
                    if state.load(Ordering::Relaxed) {
                        HttpResponse::Ok().finish()
                    } else {
                        HttpResponse::ServiceUnavailable().finish()
                    }
                }),
            )
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    let handle = server.handle();
    let task = actix_web::rt::spawn(server);

    let mut config = AuditConfig {
        enabled: true,
        backend: "quickwit".into(),
        ..Default::default()
    };
    config.quickwit.url = format!("http://{address}");
    let build_manager = || {
        AuditLogManager::with_config(
            &config,
            #[cfg(feature = "diesel-backend")]
            None,
        )
    };
    let manager = Arc::new(build_manager().await.unwrap());
    let probe = health::audit_probe(Some(manager));
    let (status, body) = get_ready(healthy_except("audit", probe.clone())).await;
    assert_eq!(status, 200, "{body}");

    available.store(false, Ordering::Relaxed);
    let (status, body) = get_ready(healthy_except("audit", probe)).await;
    let refused_at_startup = build_manager().await.is_err();
    handle.stop(false).await;
    task.await.unwrap().unwrap();

    assert_eq!(status, 503, "{body}");
    assert!(
        refused_at_startup,
        "unavailable Quickwit accepted at startup"
    );
    assert_eq!(body["checks"]["audit"]["status"], "down");
    assert_eq!(
        body["checks"]["audit"]["error"],
        "audit backend unavailable"
    );
}

#[actix_web::test]
async fn should_stay_ready_when_redis_down() {
    let (status, body) = get_ready(healthy_except(
        "redis",
        fixed("redis", ProbeState::Down("connection refused".into())),
    ))
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "degraded");
    assert_eq!(body["checks"]["redis"]["status"], "degraded");
    for key in [
        "db",
        "migrations",
        "audit",
        "storage",
        "search",
        "analytics",
        "im",
    ] {
        assert_eq!(body["checks"][key]["status"], "ok", "{key}");
    }
}

/// Real adapter health failures mark search degraded while readiness stays HTTP 200.
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
#[actix_web::test]
async fn should_stay_ready_when_the_selected_search_engine_is_down() {
    use mp_server::config::AppConfig;
    use mp_server::search::config::SearchBackend;
    use mp_server::startup::search_readiness_probe;

    let directory = tempfile::tempdir().unwrap();
    let settings = include_str!("../config/default.toml")
        .replace("http://localhost:8108", "http://127.0.0.1:1")
        .replace("http://localhost:7700", "http://127.0.0.1:1");
    std::fs::write(directory.path().join("default.toml"), settings).unwrap();
    let config = AppConfig::load_from(directory.path(), &Default::default()).unwrap();
    for (engine, name) in [
        #[cfg(feature = "search-typesense")]
        (SearchBackend::Typesense, "typesense"),
        #[cfg(feature = "search-meilisearch")]
        (SearchBackend::Meilisearch, "meilisearch"),
    ] {
        let client = config
            .search
            .client(engine)
            .await
            .expect("client creation does not require the engine");
        assert_eq!(client.backend_name(), name);
        let (status, body) = get_ready(healthy_except(
            "search",
            search_readiness_probe(Some(Arc::new(client))),
        ))
        .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["status"], "degraded");
        assert_eq!(body["checks"]["search"]["status"], "degraded");
        assert_eq!(
            body["checks"]["search"]["error"],
            "search backend unavailable"
        );
    }
}

/// The none selection uses a disabled probe with no adapter client.
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
#[actix_web::test]
async fn should_report_disabled_without_a_search_client() {
    let (status, body) = get_ready(healthy_except(
        "search",
        mp_server::startup::search_readiness_probe(None),
    ))
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "ready");
    assert_eq!(body["checks"]["search"]["status"], "disabled");
}

#[actix_web::test]
async fn should_return_503_when_db_down() {
    // A real db probe against a pool whose server refuses connections (port 1, loopback).
    let manager = diesel::r2d2::ConnectionManager::<diesel::PgConnection>::new(
        "postgres://mp:x@127.0.0.1:1/mp_platform?sslmode=disable&connect_timeout=1",
    );
    let pool = diesel::r2d2::Pool::builder()
        .connection_timeout(Duration::from_millis(500))
        .build_unchecked(manager);
    let (status, body) = get_ready(healthy_except("db", health::db_probe(pool))).await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["status"], "not_ready");
    assert_eq!(body["checks"]["db"]["status"], "down");
    let error = body["checks"]["db"]["error"].as_str().unwrap();
    assert!(
        !error.contains("mp:x@"),
        "no credentials in the error: {error}"
    );
}

/// Missing objects stay healthy. A stopped MinIO route fails both S3 modes through real HTTP readiness.
#[cfg(all(feature = "diesel-backend", feature = "s3-storage"))]
#[actix_web::test]
async fn should_return_503_when_minio_is_unreachable() {
    use mp_server::{
        config::{
            BucketConfig, BucketPolicy, FileSystemConfig, S3StorageConfig, StorageModeConfig,
        },
        repository::diesel_impl::DieselFileRepository,
        services::FileService,
        storage::create_storage_backend,
    };
    let url = std::env::var("MP_TEST_S3_ENDPOINT").expect("throwaway MinIO");
    let endpoint = reqwest::Url::parse(&url).unwrap();
    assert_eq!(endpoint.host_str(), Some("127.0.0.1"));
    let upstream = ([127, 0, 0, 1], endpoint.port().expect("fixture port")).into();
    let pool = pg_test_db::fresh_pool("storage_ready", 1);
    for mode in [StorageModeConfig::ProxyS3, StorageModeConfig::DirectS3] {
        let proxy = FixtureProxy::start(upstream).await;
        let bucket = format!("readiness-{}", uuid::Uuid::new_v4().simple());
        let secret = std::env::var("MP_TEST_S3_SECRET_KEY")
            .unwrap_or_else(|_| "mp_test_only_password".into());
        let config = FileSystemConfig {
            storage_mode: mode,
            s3: S3StorageConfig {
                endpoint: format!("http://{}", proxy.address),
                access_key: std::env::var("MP_TEST_S3_ACCESS_KEY")
                    .unwrap_or_else(|_| "mp_test_only".into())
                    .into(),
                secret_key: secret.clone().into(),
                buckets: vec![BucketConfig {
                    name: bucket.clone(),
                    policy: BucketPolicy::Private,
                }],
                ..S3StorageConfig::default()
            },
            ..FileSystemConfig::default()
        };
        let backend = create_storage_backend(&config);
        let files = FileService::new(
            backend.clone(),
            config,
            Arc::new(DieselFileRepository::new(pool.clone())),
            None,
        );
        files.init().await.expect("MinIO bucket initialization");
        assert!(!backend.exists(&bucket, ".probe").await.unwrap());
        let probe = health::storage_probe(Arc::new(tokio::sync::RwLock::new(files)));
        let (status, body) = get_ready(healthy_except("storage", probe.clone())).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["checks"]["storage"]["status"], "ok");

        proxy.stop().await;
        assert!(backend.exists(&bucket, ".probe").await.is_err());
        let (status, body) = get_ready(healthy_except("storage", probe)).await;
        assert_eq!(status, 503, "{body}");
        assert_eq!(body["checks"]["storage"]["status"], "down");
        assert!(!body.to_string().contains(&secret));
    }
}

#[actix_web::test]
async fn every_blocking_probe_fails_readiness() {
    for name in health::BLOCKING_PROBES {
        let (status, _) = get_ready(healthy_except(
            name,
            fixed(name, ProbeState::Down("x".into())),
        ))
        .await;
        assert_eq!(status, 503, "{name}");
    }
}

#[actix_web::test]
async fn live_is_200_and_health_skips_rate_limit() {
    let app = atest::init_service(
        App::new()
            .app_data(web::Data::new(HealthProbes::default()))
            .configure(health::configure)
            .wrap(HttpRateLimiter::new(HttpRateLimitConfig {
                window: Duration::from_secs(60),
                max_requests: 1,
            })),
    )
    .await;
    for _ in 0..5 {
        let req = atest::TestRequest::get()
            .uri("/api/v1/health/live")
            .to_request();
        let res = atest::call_service(&app, req).await;
        assert_eq!(res.status().as_u16(), 200);
    }
}
