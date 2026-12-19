//! CT-30 checks Prometheus rules against the documented alert catalog.

use std::{collections::BTreeSet, path::Path};
use yaml_rust::{Yaml, YamlLoader};

fn rules() -> Vec<Yaml> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("config/prometheus/alerts.mp.rules.yml");
    let source = std::fs::read_to_string(path).expect("platform alert rules must exist");
    let documents = YamlLoader::load_from_str(&source).expect("valid alert YAML");
    documents[0]["groups"]
        .as_vec()
        .expect("rule groups")
        .iter()
        .flat_map(|group| group["rules"].as_vec().expect("group rules"))
        .cloned()
        .collect()
}

#[test]
fn alert_rules_cover_every_documented_id_and_runbook() {
    let design = include_str!("../../../docs/detailed-design/ops/observability.md");
    let expected = design
        .lines()
        .filter(|line| line.starts_with("| A-"))
        .map(|line| {
            let fields: Vec<_> = line.split('|').map(str::trim).collect();
            (fields[1], fields[5])
        })
        .collect::<BTreeSet<_>>();
    assert!(!expected.is_empty(), "design alert table is present");
    let rules = rules();
    let actual = rules
        .iter()
        .filter_map(|rule| {
            let id = rule["alert"].as_str()?;
            let runbook = rule["labels"]["runbook"].as_str().expect("runbook label");
            assert!(!rule["expr"].as_str().expect("expression").trim().is_empty());
            assert!(rule["labels"]["severity"].as_str().is_some());
            assert!(rule["annotations"]["summary"].as_str().is_some());
            Some((id, runbook))
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        actual.len(),
        rules
            .iter()
            .filter(|rule| rule["alert"].as_str().is_some())
            .count(),
        "duplicate alert IDs"
    );
    assert_eq!(actual, expected);
}

/// The manifest alert consumes the bounded reasons emitted by the credential boundary.
#[actix_web::test]
async fn manifest_token_alert_observes_rejected_credentials() {
    use actix_web::{test, web, App, HttpRequest};
    use futures_util::future::LocalBoxFuture;
    use mp_contract::{
        server::{mount, Handle},
        DistManifestGet, DistManifestGetRequest,
    };
    use mp_server::{
        errors::{ErrorCode, JsonApiError},
        monitoring::{self, SystemMetrics},
        surfaces::{
            credentials::{Credential, CredentialKind, CredentialVerifier, WithCredential},
            Envelope,
        },
    };
    use std::sync::Arc;

    struct RejectManifest;

    impl CredentialVerifier for RejectManifest {
        /// Identify the credential boundary that owns the metric.
        fn kind(&self) -> CredentialKind {
            CredentialKind::ManifestToken
        }

        /// This fixture only supplies the detailed credential outcome.
        fn verify(
            &self,
            _: &HttpRequest,
        ) -> LocalBoxFuture<'static, Result<Credential, ErrorCode>> {
            Box::pin(async { panic!("the catalog decorator must use the detailed verifier") })
        }

        /// Represent the distinct repository outcomes without depending on a database.
        fn verify_detailed(
            &self,
            request: &HttpRequest,
        ) -> LocalBoxFuture<'static, Result<Credential, JsonApiError>> {
            let error = match request.query_string() {
                "mt=fixture-expired" => JsonApiError::manifest_token_invalid("expired"),
                "mt=fixture-revoked" => JsonApiError::manifest_token_invalid("revoked"),
                "mt=fixture-device-revoked" => {
                    JsonApiError::manifest_token_invalid("device_revoked")
                }
                "mt=fixture-mismatch" => JsonApiError::manifest_token_invalid("host_mismatch"),
                "mt=fixture-suspended" => JsonApiError::new(ErrorCode::HostAppSuspended),
                _ => JsonApiError::new(ErrorCode::ServiceUnavailable),
            };
            Box::pin(async move { Err(error) })
        }
    }

    #[derive(Clone)]
    struct UnreachableManifest;

    impl Handle<DistManifestGet> for UnreachableManifest {
        type Error = JsonApiError;

        /// Never handle a manifest whose credential was rejected.
        async fn handle(
            &self,
            _: HttpRequest,
            _: Vec<String>,
            _: DistManifestGetRequest,
        ) -> Result<serde_json::Value, Self::Error> {
            panic!("rejected manifest reached the manifest handler")
        }
    }

    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(SystemMetrics::default()))
            .configure(|cfg| {
                mount::<DistManifestGet, _, _>(
                    cfg,
                    WithCredential::new(UnreachableManifest, Arc::new(RejectManifest)),
                    Envelope,
                );
                monitoring::configure_with_path(cfg, "/metrics");
            }),
    )
    .await;
    for (query, status) in [
        ("", 401),
        ("?mt=fixture-expired", 401),
        ("?mt=fixture-revoked", 401),
        ("?mt=fixture-device-revoked", 401),
        ("?mt=fixture-mismatch", 401),
        ("?mt=fixture-suspended", 403),
        ("?mt=fixture-outage", 503),
    ] {
        let request = test::TestRequest::get()
            .uri(&format!("/v1/dist/apps/fixture/manifest{query}"))
            .to_request();
        assert_eq!(test::call_service(&app, request).await.status(), status);
    }

    let body =
        test::call_and_read_body(&app, test::TestRequest::get().uri("/metrics").to_request()).await;
    let samples = std::str::from_utf8(&body)
        .unwrap()
        .lines()
        .filter(|line| line.starts_with("mp_manifest_token_failures_total{"))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        samples,
        BTreeSet::from([
            r#"mp_manifest_token_failures_total{reason="expired"} 1"#,
            r#"mp_manifest_token_failures_total{reason="invalid"} 2"#,
            r#"mp_manifest_token_failures_total{reason="revoked"} 2"#,
        ])
    );
}

#[actix_web::test]
async fn redaction_alert_reads_the_actual_scrubber_counter() {
    let app = actix_web::test::init_service(
        actix_web::App::new()
            .app_data(actix_web::web::Data::new(
                mp_server::monitoring::SystemMetrics::default(),
            ))
            .configure(|cfg| mp_server::monitoring::configure_with_path(cfg, "/metrics")),
    )
    .await;
    let counter = "mp_obs_scrubber_pattern_hits_total";
    let alert = rules()
        .into_iter()
        .find(|rule| rule["alert"].as_str() == Some("A-SCRUBBER-HIT"))
        .expect("scrubber alert");
    assert!(alert["expr"].as_str().unwrap().contains(counter));

    let scrape = || async {
        let req = actix_web::test::TestRequest::get()
            .uri("/metrics")
            .to_request();
        let body = actix_web::test::call_and_read_body(&app, req).await;
        std::str::from_utf8(&body)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{counter} ")))
            .expect("scrubber metric has a live sample")
            .parse::<u64>()
            .unwrap()
    };
    let before = scrape().await;
    assert_eq!(
        mp_observability::scrub::scan("MP_SENTINEL_ALERT_CONTRACT").1,
        1
    );
    assert_eq!(scrape().await, before + 1);
}

/// Token authentication failures for both form handlers use only bounded grant labels.
#[cfg(feature = "miniapp-sdk-oauth")]
#[actix_web::test]
async fn oauth_failure_alert_observes_invalid_client_grants() {
    use actix_web::{http::header, test, web, App};
    use mp_contract::Surface;
    use mp_kernel::ids::{OpaqueToken, TokenPrefix};
    use mp_server::{
        middleware::observability::HttpObservabilityMiddleware,
        monitoring::{self, SystemMetrics},
        surfaces,
    };
    use std::sync::Arc;

    let metrics = Arc::new(SystemMetrics::default());
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(metrics.clone()))
            .wrap(HttpObservabilityMiddleware::new(metrics))
            .service(web::scope("/oauth2").configure(|cfg| {
                surfaces::mount_all(Surface::Oauth, "/oauth2", cfg);
            }))
            .configure(|cfg| monitoring::configure_with_path(cfg, "/metrics")),
    )
    .await;
    let token = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let device = format!("Device {}", token.expose());
    for (grant_type, authorization) in [
        ("authorization_code", "Basic invalid"),
        ("refresh_token", device.as_str()),
        ("unknown-grant-fixture", "Basic invalid"),
    ] {
        let request = test::TestRequest::post()
            .uri("/oauth2/token")
            .insert_header((header::CONTENT_TYPE, "application/x-www-form-urlencoded"))
            .insert_header((header::AUTHORIZATION, authorization))
            .set_payload(format!("grant_type={grant_type}&client_id=fixture"))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status(), 401);
        let body: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(body["code"], 3410);
    }

    let body =
        test::call_and_read_body(&app, test::TestRequest::get().uri("/metrics").to_request()).await;
    let body = std::str::from_utf8(&body).unwrap();
    for grant in ["authorization_code", "refresh_token", "other"] {
        let expected = format!(
            "mp_oauth_token_failures_total{{grant_type=\"{grant}\",error=\"invalid_client\"}} 1"
        );
        assert!(
            body.lines().any(|line| line == expected),
            "missing {expected}"
        );
    }
    assert!(body.lines().any(|line| {
        line.starts_with("mp_http_requests_total{")
            && line.contains("surface=\"oauth\"")
            && line.contains("route=\"/oauth2/token\"")
            && line.contains("method=\"POST\"")
            && line.ends_with(" 3")
    }));
    assert!(!body.contains("unknown-grant-fixture"));
}

#[actix_web::test]
async fn latency_and_readiness_alerts_read_request_and_probe_samples() {
    use actix_web::{test, web, App, HttpResponse};
    use mp_server::{
        health::{self, FnProbe, HealthProbes, ProbeState},
        middleware::HttpObservabilityMiddleware,
        monitoring::{self, SystemMetrics},
    };
    use std::sync::Arc;

    let metrics = Arc::new(SystemMetrics::default());
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(metrics.clone()))
            .app_data(web::Data::new(HealthProbes(vec![Arc::new(FnProbe::new(
                "redis",
                || Box::pin(async { ProbeState::Down("fixture".into()) }),
            ))])))
            .wrap(HttpObservabilityMiddleware::new(metrics))
            .configure(health::configure)
            .configure(|cfg| monitoring::configure_with_path(cfg, "/metrics"))
            .route("/v1/dist/launch:check", web::post().to(HttpResponse::Ok)),
    )
    .await;

    for request in [
        test::TestRequest::get()
            .uri("/api/v1/health/ready")
            .to_request(),
        test::TestRequest::post()
            .uri("/v1/dist/launch:check")
            .to_request(),
    ] {
        assert_eq!(test::call_service(&app, request).await.status(), 200);
    }
    let body =
        test::call_and_read_body(&app, test::TestRequest::get().uri("/metrics").to_request()).await;
    let scrape = std::str::from_utf8(&body).unwrap();
    let required = [
        r#"mp_http_request_duration_seconds_count{surface="dist",route="/v1/dist/launch:check",method="POST"} 1"#,
        "mp_readiness_degraded 1",
    ];
    let missing: Vec<_> = required
        .into_iter()
        .filter(|sample| !scrape.lines().any(|line| line == *sample))
        .collect();
    assert!(missing.is_empty(), "missing alert inputs: {missing:?}");
}
