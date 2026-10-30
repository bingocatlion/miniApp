#![cfg(feature = "otel")]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use actix_web::{test, web, App, HttpResponse};
use im_protocol::error::ProtocolResult;
use im_protocol::protocol::UkUpdate;
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use mp_server::messaging::gateway::audit::GatewayAuditLogger;
use mp_server::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use mp_server::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::monitoring::SystemMetrics;
use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
use mp_server::updates::event_bus::consumer::WriteEventConsumer;
use mp_server::updates::event_bus::InMemoryBasuEventBus;
use mp_server::updates::traits::cleanup::CleanupTaskStore;
use mp_server::updates::traits::counters::QtsCounter;
use mp_server::updates::traits::event_bus::UpdatesEventProducer;
use mp_server::updates::traits::push_delivery::PushDeliveryBridge;
use mp_server::updates::types::{PushNotification, PushType, UpdateMessage, UpdatesEvent};
use opentelemetry::trace::TracerProvider;
use opentelemetry_otlp::{Protocol, SpanExporter, WithExportConfig};
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, KeyValue};
use opentelemetry_sdk::{trace::SdkTracerProvider, Resource};
use prost013::Message;
use tracing_subscriber::{layer::SubscriberExt, EnvFilter};

#[derive(Clone, Default)]
struct CapturedOtlpRequests {
    inner: Arc<Mutex<Vec<ExportTraceServiceRequest>>>,
}

impl CapturedOtlpRequests {
    fn push(&self, request: ExportTraceServiceRequest) {
        self.inner
            .lock()
            .expect("otlp request store should not be poisoned")
            .push(request);
    }

    fn span_snapshots(&self) -> Vec<SpanSnapshot> {
        self.inner
            .lock()
            .expect("otlp request store should not be poisoned")
            .iter()
            .flat_map(resource_spans_to_snapshots)
            .collect()
    }
}

#[derive(Debug, Clone)]
struct SpanSnapshot {
    name: String,
    attributes: HashMap<String, String>,
    resource_attributes: HashMap<String, String>,
}

impl SpanSnapshot {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attributes.get(key).map(String::as_str)
    }

    fn resource_attr(&self, key: &str) -> Option<&str> {
        self.resource_attributes.get(key).map(String::as_str)
    }
}

fn resource_spans_to_snapshots(request: &ExportTraceServiceRequest) -> Vec<SpanSnapshot> {
    request
        .resource_spans
        .iter()
        .flat_map(|resource_span| {
            let resource_attributes = resource_span
                .resource
                .as_ref()
                .map(|resource| key_values_to_map(&resource.attributes))
                .unwrap_or_default();
            resource_span
                .scope_spans
                .iter()
                .flat_map(move |scope_span| {
                    let resource_attributes = resource_attributes.clone();
                    scope_span.spans.iter().map(move |span| SpanSnapshot {
                        name: span.name.clone(),
                        attributes: key_values_to_map(&span.attributes),
                        resource_attributes: resource_attributes.clone(),
                    })
                })
        })
        .collect()
}

fn key_values_to_map(values: &[KeyValue]) -> HashMap<String, String> {
    values
        .iter()
        .filter_map(|kv| Some((kv.key.clone(), any_value_to_string(kv.value.as_ref()?)?)))
        .collect()
}

fn any_value_to_string(value: &AnyValue) -> Option<String> {
    match value.value.as_ref()? {
        any_value::Value::StringValue(v) => Some(v.clone()),
        any_value::Value::BoolValue(v) => Some(v.to_string()),
        any_value::Value::IntValue(v) => Some(v.to_string()),
        any_value::Value::DoubleValue(v) => Some(v.to_string()),
        any_value::Value::BytesValue(v) => Some(format!("{v:?}")),
        any_value::Value::ArrayValue(_) => Some("<array>".to_string()),
        any_value::Value::KvlistValue(_) => Some("<kvlist>".to_string()),
    }
}

async fn otlp_http_ingest(
    body: web::Bytes,
    captured: web::Data<CapturedOtlpRequests>,
) -> HttpResponse {
    let request = ExportTraceServiceRequest::decode(body.as_ref())
        .expect("collector should decode OTLP trace export request");
    captured.push(request);
    HttpResponse::Ok().finish()
}

struct EchoTraceHandler {
    method_id: i32,
}

impl RpcHandler for EchoTraceHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Ok(params.to_vec())
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(1)
    }
}

fn rpc_context(method_id: i32) -> RpcContext {
    RpcContext::builder()
        .connection_id("otel-tempo-acceptance".to_string())
        .session_id(77)
        .device_id(8801)
        .user_id(Some(42))
        .app_id(Some(600))
        .request_id(9_001)
        .method_id(method_id)
        .build()
}

fn init_test_tracing(
    otlp_endpoint: &str,
    service_name: &str,
    lane: &str,
) -> Result<(SdkTracerProvider, impl tracing::Subscriber + Send + Sync), Box<dyn std::error::Error>>
{
    std::env::set_var("OTEL_EXPORTER_OTLP_ENDPOINT", otlp_endpoint);
    std::env::set_var(
        "OTEL_RESOURCE_ATTRIBUTES",
        format!("service.namespace=mp-platform,deployment.environment=acceptance,lane={lane}"),
    );

    let exporter = SpanExporter::builder()
        .with_http()
        .with_protocol(Protocol::HttpBinary)
        .with_endpoint(otlp_endpoint)
        .build()?;
    let provider = SdkTracerProvider::builder()
        .with_batch_exporter(exporter)
        .with_resource(
            Resource::builder()
                .with_service_name(service_name.to_string())
                .build(),
        )
        .build();
    let tracer = provider.tracer("im-backend");

    let subscriber = tracing_subscriber::registry()
        .with(EnvFilter::new("info,backend=info"))
        .with(tracing_subscriber::fmt::layer().with_test_writer())
        .with(tracing_opentelemetry::layer().with_tracer(tracer));

    Ok((provider, subscriber))
}

fn find_span<'a>(spans: &'a [SpanSnapshot], name: &str) -> &'a SpanSnapshot {
    spans
        .iter()
        .find(|span| span.name == name)
        .unwrap_or_else(|| {
            panic!(
                "missing expected span {name:?}; got {:?}",
                span_names(spans)
            )
        })
}

fn span_names(spans: &[SpanSnapshot]) -> Vec<String> {
    spans.iter().map(|span| span.name.clone()).collect()
}

#[derive(Debug)]
struct StaticPushBridge {
    result: Result<(), String>,
}

impl PushDeliveryBridge for StaticPushBridge {
    fn deliver_push(&self, _notification: &PushNotification) -> Result<(), String> {
        self.result.clone()
    }
}

fn push_notification(user_id: i64, device_id: i64, push_type: PushType) -> PushNotification {
    PushNotification {
        app_id: 9,
        user_id,
        device_ids: vec![device_id],
        push_type,
        update_message: Some(UpdateMessage {
            app_id: 9,
            channel_id: None,
            user_id,
            device_id,
            pts: 11,
            qts: 0,
            seq: 12,
            event_id: Some("event-push-observability".to_string()),
            update: UkUpdate { kind: None },
            pts_count: 0,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        }),
        seq: Some(12),
    }
}

fn consumer_with_bridge(
    metrics: Arc<SystemMetrics>,
    bridge: Arc<dyn PushDeliveryBridge>,
) -> (
    Arc<InMemoryBasuEventBus>,
    WriteEventConsumer<Arc<InMemoryBasuEventBus>>,
) {
    let bus = Arc::new(InMemoryBasuEventBus::new());
    let consumer = WriteEventConsumer::new(
        Arc::clone(&bus),
        Arc::new(UpdateStateManager::new()),
        Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
    )
    .with_push_delivery(bridge)
    .with_metrics(metrics);
    (bus, consumer)
}

async fn metrics_text(metrics: Arc<SystemMetrics>) -> String {
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;
    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());
    let body = test::read_body(response).await;
    String::from_utf8(body.to_vec()).expect("metrics endpoint should emit utf8")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_dispatch_span_is_exported_to_configured_otlp_collector() {
    let captured = CapturedOtlpRequests::default();
    let captured_for_server = captured.clone();
    let srv = actix_test::start(move || {
        App::new()
            .app_data(web::Data::new(captured_for_server.clone()))
            .route("/v1/traces", web::post().to(otlp_http_ingest))
    });
    let otlp_endpoint = format!("{}/v1/traces", srv.url(""));

    let (provider, subscriber) = init_test_tracing(
        &otlp_endpoint,
        "mp-server-otel-acceptance",
        "trace-core-chain",
    )
    .expect("tracing should initialize");

    let method_id = 96_001;
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    registry.register(
        MethodMeta {
            method_id,
            name: "acceptance.traceCoreChain".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(EchoTraceHandler { method_id }),
    );

    let response = tracing::subscriber::with_default(subscriber, || {
        registry
            .handle_request(&rpc_context(method_id), method_id, b"trace-core-chain")
            .expect("acceptance RPC should pass through gateway")
    });
    assert_eq!(response, b"trace-core-chain");

    provider
        .shutdown()
        .expect("OpenTelemetry provider should flush spans");

    let spans = captured.span_snapshots();
    let rpc_span = find_span(&spans, "rpc acceptance.traceCoreChain");
    assert_eq!(
        rpc_span.resource_attr("service.name"),
        Some("mp-server-otel-acceptance")
    );
    assert_eq!(
        rpc_span.resource_attr("service.namespace"),
        Some("mp-platform")
    );
    assert_eq!(
        rpc_span.resource_attr("deployment.environment"),
        Some("acceptance")
    );
    assert_eq!(rpc_span.resource_attr("lane"), Some("trace-core-chain"));
    assert_eq!(
        rpc_span.attr("otel.name"),
        Some("rpc acceptance.traceCoreChain")
    );
    assert_eq!(
        rpc_span.attr("rpc.method"),
        Some("acceptance.traceCoreChain")
    );
    assert_eq!(rpc_span.attr("rpc.method_id"), Some("96001"));
    assert_eq!(rpc_span.attr("app.scope"), Some("authenticated"));
    assert_eq!(rpc_span.attr("auth.state"), Some("authenticated"));
    assert_eq!(rpc_span.attr("error.type"), Some("none"));
    assert!(rpc_span.attr("user_id").is_none());
    assert!(rpc_span.attr("device_id").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_enqueue_span_and_metric_are_exported_for_runtime_acceptance() {
    let captured = CapturedOtlpRequests::default();
    let captured_for_server = captured.clone();
    let srv = actix_test::start(move || {
        App::new()
            .app_data(web::Data::new(captured_for_server.clone()))
            .route("/v1/traces", web::post().to(otlp_http_ingest))
    });
    let otlp_endpoint = format!("{}/v1/traces", srv.url(""));

    let (provider, subscriber) = init_test_tracing(
        &otlp_endpoint,
        "mp-server-observability-acceptance",
        "push-runtime",
    )
    .expect("tracing should initialize");

    let metrics = Arc::new(SystemMetrics::default());
    let (bus, consumer) = consumer_with_bridge(
        Arc::clone(&metrics),
        Arc::new(StaticPushBridge { result: Ok(()) }),
    );
    tracing::subscriber::with_default(subscriber, || {
        bus.publish(UpdatesEvent::PushNotification(push_notification(
            42,
            7,
            PushType::Realtime,
        )))
        .expect("publish push notification");

        assert_eq!(consumer.consume_once(10), 1);
    });

    provider
        .shutdown()
        .expect("OpenTelemetry provider should flush spans");

    let spans = captured.span_snapshots();
    let push_span = find_span(&spans, "push.enqueue");
    assert_eq!(
        push_span.resource_attr("service.name"),
        Some("mp-server-observability-acceptance")
    );
    assert_eq!(
        push_span.resource_attr("service.namespace"),
        Some("mp-platform")
    );
    assert_eq!(
        push_span.resource_attr("deployment.environment"),
        Some("acceptance")
    );
    assert_eq!(push_span.resource_attr("lane"), Some("push-runtime"));
    assert_eq!(push_span.attr("delivery.stage"), Some("push_enqueue"));
    assert_eq!(push_span.attr("push.type"), Some("realtime"));
    assert_eq!(push_span.attr("push.channel"), Some("websocket"));
    assert_eq!(push_span.attr("status"), Some("delivered"));
    assert_eq!(push_span.attr("error.type"), Some("none"));
    assert!(push_span.attr("user_id").is_none());
    assert!(push_span.attr("device_id").is_none());

    let text = metrics_text(metrics).await;
    assert!(text.contains("backend_updates_push_delivered_total 1"));
    assert!(text.contains("backend_updates_push_failed_total 0"));
    assert!(text.contains("backend_updates_l0_realtime_sent_total 1"));
    assert!(!text.contains("user_id"));
    assert!(!text.contains("device_id"));
}
