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
