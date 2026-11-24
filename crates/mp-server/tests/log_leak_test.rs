//! Exercises the production access middleware and classified JSON sink with synthetic credentials.

use actix_web::{test, App, HttpRequest};
use mp_contract::{server::Handle, AuthLoginDev, AuthLoginRequest, AuthLoginResponse};
use mp_observability::layer::{JsonLogLayer, ServiceInfo};
use mp_server::{
    errors::{ErrorCode, JsonApiError},
    middleware::{HttpObservabilityMiddleware, RequestIdMiddleware},
    monitoring::SystemMetrics,
    surfaces::Envelope,
};
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};
use tracing::instrument::WithSubscriber;
use tracing_subscriber::prelude::*;

#[derive(Clone)]
struct RejectLogin;

impl Handle<AuthLoginDev> for RejectLogin {
    type Error = JsonApiError;

    async fn handle(
        &self,
        req: HttpRequest,
        _: Vec<String>,
        body: AuthLoginRequest,
    ) -> Result<AuthLoginResponse, Self::Error> {
        let authorization = req
            .headers()
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap();
        tracing::debug!(password = %body.password, authorization, "login diagnostics");
        Err(JsonApiError::new(ErrorCode::PasswordWrong))
    }
}

struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[actix_web::test]
async fn should_log_catalog_method_and_correlation_without_leaking_credentials() {
    let corpus = std::env::var("MP_LOG_SENTINEL_CORPUS")
        .map(|path| {
            let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            std::fs::read_to_string(workspace.join(path)).expect("CI sentinel corpus")
        })
        .unwrap_or_else(|_| include_str!("../../../tests/leak/sentinel_ok.txt").into());
    let sentinel = corpus
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .find(|word| word.starts_with("MP_SENTINEL_") && word.len() > 12)
        .expect("fixture contains a synthetic credential");
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::registry().with(JsonLogLayer::new(
        ServiceInfo {
            service: "mp-server".into(),
            domain: "platform".into(),
            env: "test".into(),
            region: "local".into(),
            version: "test".into(),
            hash_key: b"log-leak-test".to_vec(),
        },
        Arc::new(Mutex::new(Buffer(bytes.clone()))),
    ));

    let request_id = async {
        let app = test::init_service(
            App::new()
                .wrap(HttpObservabilityMiddleware::new(Arc::new(
                    SystemMetrics::default(),
                )))
                .wrap(RequestIdMiddleware)
                .configure(|cfg| {
                    mp_contract::server::mount::<AuthLoginDev, _, _>(cfg, RejectLogin, Envelope)
                }),
        )
        .await;
        let request = test::TestRequest::post()
            .uri(&format!("/api/v1/dev/auth/login?sign={sentinel}"))
            .insert_header(("authorization", format!("Bearer {sentinel}")))
            .set_json(json!({"username": "synthetic", "password": sentinel}))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status(), ErrorCode::PasswordWrong.http_status());
        response
            .headers()
            .get("x-request-id")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    }
    .with_subscriber(subscriber)
    .await;

    let output = String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
    assert!(!output.contains("MP_SENTINEL_"));
    let lines: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        lines
            .iter()
            .any(|line| line["fields"]["password"] == "[REDACTED]"
                && line["fields"]["authorization"] == "[REDACTED]"),
        "classified log event must be captured"
    );
    let requests: Vec<_> = lines
        .iter()
        .filter(|line| line["op"] == "auth.login")
        .collect();
    assert_eq!(requests.len(), 1, "one access log per request");
    let access = requests[0];
    for key in [
        "ts",
        "level",
        "service",
        "role",
        "module",
        "trace_id",
        "span_id",
        "request_id",
        "surface",
        "tenant_hash",
        "principal_kind",
        "principal_hash",
        "app_id",
        "op",
        "outcome",
        "code",
        "latency_ms",
    ] {
        assert!(access.get(key).is_some(), "missing {key}");
    }
    assert_eq!(access["request_id"], request_id);
    assert_eq!(access["surface"], "dev");
    assert_eq!(access["code"], ErrorCode::PasswordWrong.code());
    assert_eq!(access["outcome"], "denied");
    assert_eq!(access["trace_id"].as_str().unwrap().len(), 32);
}
