//! A live listener and leased worker share the production shutdown coordinator.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
#[allow(dead_code)]
mod pg_test_db;

use actix_web::{web, App, HttpResponse, HttpServer};
use async_trait::async_trait;
use diesel::{sql_query, sql_types::Text, RunQueryDsl};
use mp_server::{
    health,
    shutdown::{graceful_shutdown, ShutdownState},
    worker::{self, LeaseConfig, Worker, WorkerCtx, WorkerError},
};
use std::{net::TcpListener, sync::Arc, time::Duration};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const NAME: &str = "graceful_shutdown_contract";

struct IdleWorker(Arc<Notify>);

#[async_trait]
impl Worker for IdleWorker {
    fn name(&self) -> &'static str {
        NAME
    }

    fn interval(&self) -> Duration {
        Duration::from_secs(60)
    }

    async fn tick(&self, _: &WorkerCtx) -> Result<usize, WorkerError> {
        self.0.notify_one();
        Ok(0)
    }
}

#[actix_web::test]
async fn signal_makes_ready_unavailable_while_requests_drain_and_releases_lease() {
    let pool = pg_test_db::fresh_pool("graceful_shutdown", 3);
    let tick = Arc::new(Notify::new());
    let worker_cancel = CancellationToken::new();
    let worker = tokio::spawn(worker::run_with_lease(
        Arc::new(IdleWorker(Arc::clone(&tick))),
        pool.clone(),
        LeaseConfig::for_process(),
        worker_cancel.clone(),
    ));
    tokio::time::timeout(Duration::from_secs(5), tick.notified())
        .await
        .expect("worker acquired lease and ticked");
    assert_eq!(worker::metrics::lease_held(NAME), 1);

    let request_entered = Arc::new(Notify::new());
    let state = ShutdownState::default();
    let app_state = state.clone();
    let entered = Arc::clone(&request_entered);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = HttpServer::new(move || {
        let entered = Arc::clone(&entered);
        App::new()
            .app_data(web::Data::new(app_state.clone()))
            .configure(health::configure)
            .route(
                "/slow",
                web::get().to(move || {
                    let entered = Arc::clone(&entered);
                    async move {
                        entered.notify_one();
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        HttpResponse::Ok().body("completed")
                    }
                }),
            )
    })
    .workers(1)
    .disable_signals()
    .shutdown_timeout(15)
    .listen(listener)
    .unwrap()
    .run();
    let http = server.handle();
    let server_task = actix_web::rt::spawn(server);
    let client = reqwest::Client::new();
    let ready = format!("{base}/api/v1/health/ready");
    assert_eq!(client.get(&ready).send().await.unwrap().status(), 200);

    let slow_url = format!("{base}/slow");
    let slow_client = client.clone();
    let request = actix_web::rt::spawn(async move { slow_client.get(slow_url).send().await });
    tokio::time::timeout(Duration::from_secs(2), request_entered.notified())
        .await
        .expect("in-flight HTTP request started");

    let controller = actix_web::rt::spawn(graceful_shutdown(
        state.clone(),
        Duration::from_millis(250),
        worker_cancel.clone(),
        vec![worker],
        async {},
        http,
    ));
    tokio::time::timeout(Duration::from_secs(1), state.draining())
        .await
        .expect("readiness changes immediately");
    assert_eq!(client.get(&ready).send().await.unwrap().status(), 503);
    assert!(
        !worker_cancel.is_cancelled(),
        "workers continue during readiness drain"
    );

    let response = request.await.unwrap().unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "completed");
    tokio::time::timeout(Duration::from_secs(15), controller)
        .await
        .expect("controller completed")
        .unwrap();
    server_task.await.unwrap().unwrap();
    let rows = sql_query("DELETE FROM mp_platform.worker_lease WHERE name = $1")
        .bind::<Text, _>(NAME)
        .execute(&mut pool.get().unwrap())
        .unwrap();
    assert_eq!(rows, 0, "shutdown released the lease");
}
