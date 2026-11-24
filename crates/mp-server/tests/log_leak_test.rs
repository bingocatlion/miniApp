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

type LogBuffer = Arc<Mutex<Vec<u8>>>;

fn capture_logs() -> (LogBuffer, impl tracing::Subscriber + Send + Sync) {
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
    (bytes, subscriber)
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
    let (bytes, subscriber) = capture_logs();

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

#[actix_web::test]
async fn manifest_log_hmacs_verified_identity_and_preserves_app_ref_and_trace() {
    use futures_util::future::LocalBoxFuture;
    use mp_contract::{DistManifestGet, DistManifestGetRequest};
    use mp_server::surfaces::credentials::{
        Credential, CredentialKind, CredentialVerifier, WithCredential,
    };
    use uuid::Uuid;

    const SUBJECT: &str = "host-reference-not-a-secret";
    const TENANT: Uuid = Uuid::from_u128(0x0192_f3a4_5b6c_7d8e_9f00_1122_3344_5566);
    const APP: &str = "mp_app_01K7V123ABC";
    const TRACE: &str = "4bf92f3577b34da6a3ce929d0e0e4736";
    struct ManifestVerifier;

    impl CredentialVerifier for ManifestVerifier {
        fn kind(&self) -> CredentialKind {
            CredentialKind::ManifestToken
        }

        fn verify(
            &self,
            _: &HttpRequest,
        ) -> LocalBoxFuture<'static, Result<Credential, ErrorCode>> {
            Box::pin(async {
                Ok(Credential {
                    kind: CredentialKind::ManifestToken,
                    tenant_id: Some(TENANT),
                    subject: SUBJECT.into(),
                    scopes: Default::default(),
                })
            })
        }
    }

    #[derive(Clone)]
    struct Fixture;

    impl Handle<DistManifestGet> for Fixture {
        type Error = JsonApiError;

        async fn handle(
            &self,
            _: HttpRequest,
            path: Vec<String>,
            _: DistManifestGetRequest,
        ) -> Result<Value, Self::Error> {
            assert_eq!(path, [APP]);
            Ok(json!({}))
        }
    }

    let (bytes, subscriber) = capture_logs();
    async {
        let app = test::init_service(
            App::new()
                .wrap(HttpObservabilityMiddleware::new(Arc::new(
                    SystemMetrics::default(),
                )))
                .wrap(RequestIdMiddleware)
                .configure(|cfg| {
                    mp_contract::server::mount::<DistManifestGet, _, _>(
                        cfg,
                        WithCredential::new(Fixture, Arc::new(ManifestVerifier)),
                        Envelope,
                    )
                }),
        )
        .await;
        let req = test::TestRequest::get()
            .uri(&format!("/v1/dist/apps/{APP}/manifest?mt=MP_SENTINEL_DIST"))
            .insert_header(("traceparent", format!("00-{TRACE}-00f067aa0ba902b7-01")))
            .to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 200);
    }
    .with_subscriber(subscriber)
    .await;

    let output = String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
    assert!(!output.contains("MP_SENTINEL_"));
    assert!(!output.contains(&TENANT.to_string()));
    assert!(!output.contains(SUBJECT));
    let access = output
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|line| line["op"] == "dist.manifest.get")
        .expect("manifest access entry");
    let hash = |value: &str| mp_observability::scrub::hmac16(b"log-leak-test", value);
    assert_eq!(access["tenant_hash"], hash(&TENANT.to_string()));
    assert_eq!(access["principal_hash"], hash(SUBJECT));
    assert_eq!(access["principal_kind"], "host_app");
    assert_eq!(access["trace_id"], TRACE);
    assert_eq!(access["app_id"], APP);
}

#[actix_web::test]
async fn framework_error_logs_catalog_operation_before_the_handler_runs() {
    use actix_web::{dev::ServiceResponse, error::ErrorServiceUnavailable};
    use futures_util::future::ready;

    let (bytes, subscriber) = capture_logs();
    async {
        let app = test::init_service(
            App::new()
                .wrap_fn(|_, _| {
                    ready(Err::<ServiceResponse, _>(ErrorServiceUnavailable(
                        "MP_SENTINEL_UNAVAILABLE",
                    )))
                })
                .wrap(HttpObservabilityMiddleware::new(Arc::new(
                    SystemMetrics::default(),
                )))
                .wrap(RequestIdMiddleware),
        )
        .await;
        let req = test::TestRequest::get()
            .uri("/v1/dist/apps/mp_app_01ABC/manifest")
            .to_request();
        let error = test::try_call_service(&app, req)
            .await
            .expect_err("service error");
        assert_eq!(error.as_response_error().status_code(), 503);
    }
    .with_subscriber(subscriber)
    .await;

    let output = String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
    assert!(!output.contains("MP_SENTINEL_"));
    let access = output
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|line| line["op"] == "dist.manifest.get")
        .expect("catalog operation resolved even when matching short-circuits");
    assert_eq!(access["outcome"], "error");
    assert_eq!(access["surface"], "dist");
    assert_eq!(access["code"], ErrorCode::ServiceUnavailable.code());
}
