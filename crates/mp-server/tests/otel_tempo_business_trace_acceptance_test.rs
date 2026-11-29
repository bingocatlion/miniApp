#![cfg(feature = "otel")]

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use im_protocol::error::ProtocolResult;
use im_protocol::protocol::{
    peer, uk_message, uk_update, ApiMethodId, MessageZymixCtor, Peer, PeerUserCtor, UkMessage,
    UkUpdate, UpdateNewMessageCtor, UpdatesGetDifferenceRequest,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use mp_server::messaging::gateway::audit::GatewayAuditLogger;
use mp_server::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use mp_server::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::messaging::updates_handlers::UpdatesGetDifferenceHandler;
use mp_server::observability::tracing::{PUSH_ENQUEUE_SPAN, PUSH_TERMINAL_FAILURE_SPAN};
use mp_server::repository::DevicePushProvider;
use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
use mp_server::updates::event_bus::consumer::WriteEventConsumer;
use mp_server::updates::event_bus::InMemoryBasuEventBus;
use mp_server::updates::push::external_push_failure_store::{
    ExternalPushFailureStatus, ExternalPushFailureStore, InMemoryExternalPushFailureStore,
};
use mp_server::updates::push::provider::{ExternalPushProvider, PushPayload, PushResult};
use mp_server::updates::push::{
    test_resolved_device_push_token, InMemoryExternalPushTokenResolver,
};
use mp_server::updates::traits::cleanup::CleanupTaskStore;
use mp_server::updates::traits::counters::QtsCounter;
use mp_server::updates::traits::event_bus::UpdatesEventProducer;
use mp_server::updates::traits::push_delivery::PushDeliveryBridge;
use mp_server::updates::types::{PushNotification, PushType, UpdateMessage, UpdatesEvent};
use mp_server::updates::{config::UpdatesConfig, manager::UpdatesManager};
use opentelemetry::trace::TracerProvider;
use opentelemetry::KeyValue as OtelKeyValue;
use opentelemetry_http::{
    Bytes as OtlpHttpBytes, HttpClient as OtlpHttpClient, HttpError as OtlpHttpError,
    Request as OtlpHttpRequest, Response as OtlpHttpResponse,
};
use opentelemetry_otlp::{Protocol, SpanExporter, WithExportConfig, WithHttpConfig};
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, KeyValue};
use opentelemetry_sdk::{trace::SdkTracerProvider, Resource};
use prost013::Message;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard};
use tracing::instrument::WithSubscriber;
use tracing_subscriber::{layer::SubscriberExt, EnvFilter};

const FILE_API_SOURCE: &str = include_str!("../src/api/file.rs");
const UPDATES_HANDLERS_SOURCE: &str = include_str!("../src/messaging/updates_handlers.rs");
const UPDATES_GET_STATE_SOURCE: &str =
    include_str!("../../mp-im/src/updates/computation/get_state.rs");
const METHOD_REGISTRY_SOURCE: &str = include_str!("../src/messaging/gateway/method_registry.rs");
const OBSERVABILITY_TRACING_SOURCE: &str = include_str!("../src/observability/tracing.rs");
const PUSH_CONSUMER_SOURCE: &str = include_str!("../src/updates/event_bus/consumer.rs");
const PUSH_RETRY_SOURCE: &str = include_str!("../src/updates/push/external_push_retry_worker.rs");

static OTEL_TEST_LOCK: AsyncMutex<()> = AsyncMutex::const_new(());

#[derive(Clone, Default)]
struct CapturedOtlpRequests {
    inner: Arc<Mutex<Vec<ExportTraceServiceRequest>>>,
    decode_errors: Arc<Mutex<Vec<String>>>,
}

impl CapturedOtlpRequests {
    fn push(&self, request: ExportTraceServiceRequest) {
        self.inner
            .lock()
            .expect("otlp request store should not be poisoned")
            .push(request);
    }

    fn push_decode_error(&self, error: String) {
        self.decode_errors
            .lock()
            .expect("otlp decode error store should not be poisoned")
            .push(error);
    }

    fn span_snapshots(&self) -> Vec<SpanSnapshot> {
        self.inner
            .lock()
            .expect("otlp request store should not be poisoned")
            .iter()
            .flat_map(resource_spans_to_snapshots)
            .collect()
    }

    fn decode_errors(&self) -> Vec<String> {
        self.decode_errors
            .lock()
            .expect("otlp decode error store should not be poisoned")
            .clone()
    }
}

#[derive(Debug, Clone)]
struct SpanSnapshot {
    name: String,
    trace_id: Vec<u8>,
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

#[derive(Clone, Default)]
struct CapturingOtlpHttpClient {
    captured: CapturedOtlpRequests,
}

impl fmt::Debug for CapturingOtlpHttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CapturingOtlpHttpClient").finish()
    }
}

#[async_trait]
impl OtlpHttpClient for CapturingOtlpHttpClient {
    async fn send_bytes(
        &self,
        request: OtlpHttpRequest<OtlpHttpBytes>,
    ) -> Result<OtlpHttpResponse<OtlpHttpBytes>, OtlpHttpError> {
        let body = request.into_body();
        let encoded_body = body.to_vec();
        match ExportTraceServiceRequest::decode(encoded_body.as_slice()).or_else(|_| {
            ExportTraceServiceRequest::decode_length_delimited(encoded_body.as_slice())
        }) {
            Ok(request) => self.captured.push(request),
            Err(error) => {
                let prefix = body
                    .iter()
                    .take(16)
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                self.captured.push_decode_error(format!(
                    "failed to decode OTLP trace request: len={}, prefix=[{}], error={}",
                    body.len(),
                    prefix,
                    error
                ));
            }
        }

        Ok(OtlpHttpResponse::builder()
            .status(200)
            .body(OtlpHttpBytes::new())
            .expect("test OTLP HTTP response should build"))
    }
}

#[derive(Debug, Clone, Copy)]
struct BusinessTraceAcceptanceSpec {
    domain: &'static str,
    span_names: &'static [&'static str],
    required_attributes: &'static [&'static str],
    tempo_query: &'static str,
    source_markers: &'static [&'static str],
    tempo_query_terms: &'static [&'static str],
}

const BUSINESS_TRACE_SPECS: &[BusinessTraceAcceptanceSpec] = &[
    BusinessTraceAcceptanceSpec {
        domain: "file",
        span_names: &["file.upload", "file.download"],
        required_attributes: &[
            "otel.name",
            "file.operation",
            "http.route",
            "file.multipart",
            "file.presigned",
        ],
        tempo_query: r#"{ resource.service.namespace="mp-platform" && name="file.upload" }"#,
        source_markers: &[
            "FILE_UPLOAD_TRACE",
            "FILE_DOWNLOAD_TRACE",
            "ErrorCode::General",
            "ErrorCode::FileNotFound",
        ],
        tempo_query_terms: &[
            "resource.service.namespace=\"mp-platform\"",
            "name=\"file.upload\"",
        ],
    },
    BusinessTraceAcceptanceSpec {
        domain: "updates",
        span_names: &["updates.getDifference", "updates.getChannelDifference"],
        required_attributes: &[
            "method",
            "request.slow",
            "request.class",
            "request.duration_ms",
        ],
        tempo_query: r#"{ resource.service.namespace="mp-platform" && name="handle" && span.method="updates.getDifference" }"#,
        source_markers: &[
            "tracing::instrument(",
            "request.slow = tracing::field::Empty",
            "request.class = tracing::field::Empty",
            "request.duration_ms = tracing::field::Empty",
        ],
        tempo_query_terms: &[
            "resource.service.namespace=\"mp-platform\"",
            "name=\"handle\"",
            "span.method=\"updates.getDifference\"",
        ],
    },
    BusinessTraceAcceptanceSpec {
        domain: "push",
        span_names: &["push.enqueue", "push.terminal_failure"],
        required_attributes: &[
            "delivery.stage",
            "push.type",
            "push.channel",
            "status",
            "error.type",
        ],
        tempo_query: r#"{ resource.service.namespace="mp-platform" && name="push.terminal_failure" && span.delivery.stage="push_terminal_failure" }"#,
        source_markers: &[
            "provider_unavailable",
            "no_available_provider",
            "invalid_token",
            "bridge_missing",
        ],
        tempo_query_terms: &[
            "resource.service.namespace=\"mp-platform\"",
            "name=\"push.terminal_failure\"",
            "span.delivery.stage=\"push_terminal_failure\"",
        ],
    },
    BusinessTraceAcceptanceSpec {
        domain: "rpc",
        span_names: &["rpc acceptance.traceCoreChain"],
        required_attributes: &[
            "otel.name",
            "rpc.method",
            "rpc.method_id",
            "app.scope",
            "auth.state",
            "error.type",
        ],
        tempo_query: r#"{ resource.service.namespace="mp-platform" && name="rpc acceptance.traceCoreChain" }"#,
        source_markers: &[
            "rpc_dispatch_span(",
            "rpc.method_id",
            "rpc_span_name(method_name)",
            "rpc_method_id",
        ],
        tempo_query_terms: &[
            "resource.service.namespace=\"mp-platform\"",
            "name=\"rpc acceptance.traceCoreChain\"",
        ],
    },
];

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
                        trace_id: span.trace_id.clone(),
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

fn init_test_tracing(
    otlp_endpoint: &str,
    service_name: &str,
    lane: &str,
    captured: CapturedOtlpRequests,
) -> Result<(SdkTracerProvider, impl tracing::Subscriber + Send + Sync), Box<dyn std::error::Error>>
{
    let exporter = SpanExporter::builder()
        .with_http()
        .with_http_client(CapturingOtlpHttpClient { captured })
        .with_protocol(Protocol::HttpBinary)
        .with_endpoint(otlp_endpoint)
        .build()?;
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter)
        .with_resource(
            Resource::builder()
                .with_service_name(service_name.to_string())
                .with_attributes([
                    OtelKeyValue::new("service.namespace", "mp-platform"),
                    OtelKeyValue::new("deployment.environment", "acceptance"),
                    OtelKeyValue::new("lane", lane.to_string()),
                ])
                .build(),
        )
        .build();
    let tracer = provider.tracer("im-backend-business");

    let subscriber = tracing_subscriber::registry()
        .with(EnvFilter::new("info,backend=info"))
        .with(tracing_subscriber::fmt::layer().with_test_writer())
        .with(tracing_opentelemetry::layer().with_tracer(tracer));

    Ok((provider, subscriber))
}

async fn shutdown_provider(provider: SdkTracerProvider) {
    tokio::task::spawn_blocking(move || {
        provider
            .shutdown()
            .expect("OpenTelemetry provider should flush spans");
    })
    .await
    .expect("OpenTelemetry provider shutdown task should complete");
}

fn find_span<'a>(spans: &'a [SpanSnapshot], name: &str) -> &'a SpanSnapshot {
    find_span_with_decode_errors(spans, name, &[])
}

fn find_span_with_decode_errors<'a>(
    spans: &'a [SpanSnapshot],
    name: &str,
    decode_errors: &[String],
) -> &'a SpanSnapshot {
    spans
        .iter()
        .find(|span| span.name == name)
        .unwrap_or_else(|| {
            panic!(
                "missing expected span {name:?}; got {:?}; decode_errors={:?}",
                span_names(spans),
                decode_errors
            )
        })
}

fn span_names(spans: &[SpanSnapshot]) -> Vec<String> {
    spans.iter().map(|span| span.name.clone()).collect()
}

fn env_or_default(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn init_live_tracing(
    otlp_endpoint: &str,
    service_name: &str,
    lane: &str,
) -> Result<(SdkTracerProvider, impl tracing::Subscriber + Send + Sync), Box<dyn std::error::Error>>
{
    let exporter = SpanExporter::builder()
        .with_tonic()
        .with_endpoint(otlp_endpoint)
        .build()?;
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter)
        .with_resource(
            Resource::builder()
                .with_service_name(service_name.to_string())
                .with_attributes([
                    OtelKeyValue::new("service.namespace", "mp-platform"),
                    OtelKeyValue::new("deployment.environment", "acceptance"),
                    OtelKeyValue::new("lane", lane.to_string()),
                ])
                .build(),
        )
        .build();
    let tracer = provider.tracer("im-backend-business-live");
    let subscriber = tracing_subscriber::registry()
        .with(EnvFilter::new("info,backend=info"))
        .with(tracing_subscriber::fmt::layer().with_test_writer())
        .with(tracing_opentelemetry::layer().with_tracer(tracer));

    Ok((provider, subscriber))
}

fn wait_for_tempo_and_grafana_trace(
    tempo_base_url: String,
    grafana_base_url: String,
    service_name: String,
    query: String,
    started_at_unix_seconds: u64,
    grafana_credentials: (&str, &str),
    validate_detail: impl Fn(&Value, &str) -> Result<(), String>,
) -> Result<String, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let mut last_error = String::new();

    while std::time::Instant::now() < deadline {
        match query_tempo_search(&tempo_base_url, &query, started_at_unix_seconds) {
            Ok(trace_ids) => {
                for trace_id in trace_ids {
                    let Ok(detail) = fetch_trace_detail(&tempo_base_url, &trace_id, None) else {
                        continue;
                    };
                    if let Err(error) = validate_detail(&detail, &service_name) {
                        last_error = error;
                        continue;
                    }
                    match query_grafana_tempo_search(
                        &grafana_base_url,
                        &query,
                        started_at_unix_seconds,
                        grafana_credentials,
                    ) {
                        Ok(proxy_trace_ids) if proxy_trace_ids.contains(&trace_id) => {
                            let proxy_detail = fetch_trace_detail(
                                &format!(
                                    "{}/api/datasources/proxy/uid/tempo",
                                    grafana_base_url.trim_end_matches('/')
                                ),
                                &trace_id,
                                Some(grafana_credentials),
                            )?;
                            validate_detail(&proxy_detail, &service_name)?;
                            return Ok(trace_id);
                        }
                        Ok(_) => {
                            last_error =
                                "Grafana Tempo proxy did not contain the direct Tempo trace"
                                    .to_string()
                        }
                        Err(error) => last_error = error,
                    }
                }
            }
            Err(error) => last_error = error,
        }
        std::thread::sleep(Duration::from_secs(2));
    }

    Err(format!(
        "timed out waiting for live business trace; query={query}; last_error={last_error}"
    ))
}

fn query_tempo_search(
    base_url: &str,
    query: &str,
    started_at_unix_seconds: u64,
) -> Result<Vec<String>, String> {
    query_trace_search(
        &format!("{}/api/search", base_url.trim_end_matches('/')),
        query,
        started_at_unix_seconds,
        None,
    )
}

fn query_grafana_tempo_search(
    base_url: &str,
    query: &str,
    started_at_unix_seconds: u64,
    grafana_credentials: (&str, &str),
) -> Result<Vec<String>, String> {
    query_trace_search(
        &format!(
            "{}/api/datasources/proxy/uid/tempo/api/search",
            base_url.trim_end_matches('/')
        ),
        query,
        started_at_unix_seconds,
        Some(grafana_credentials),
    )
}

fn query_trace_search(
    url: &str,
    query: &str,
    started_at_unix_seconds: u64,
    auth: Option<(&str, &str)>,
) -> Result<Vec<String>, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .build();
    let ended_at_unix_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("system clock should be after unix epoch: {error}"))?
        .as_secs();
    let mut request = agent
        .get(url)
        .query("q", query)
        .query("start", &started_at_unix_seconds.to_string())
        .query("end", &ended_at_unix_seconds.to_string())
        .query("limit", "20");
    if let Some((user, password)) = auth {
        request = request.set(
            "Authorization",
            &format!(
                "Basic {}",
                base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    format!("{user}:{password}")
                )
            ),
        );
    }

    let value = request
        .call()
        .map_err(|error| format!("trace search request failed for {url}: {error}"))?
        .into_string()
        .map_err(|error| format!("trace search response should be readable for {url}: {error}"))
        .and_then(|body| {
            serde_json::from_str::<Value>(&body).map_err(|error| {
                format!("trace search response should be json for {url}: {error}; body={body}")
            })
        })?;

    let trace_ids: Vec<String> = value
        .get("traces")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|trace| trace.get("traceID").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    if trace_ids.is_empty() {
        Err(format!(
            "trace search returned no traces for query {query}: {value}"
        ))
    } else {
        Ok(trace_ids)
    }
}

fn fetch_trace_detail(
    base_url: &str,
    trace_id: &str,
    auth: Option<(&str, &str)>,
) -> Result<Value, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .build();
    let url = format!("{}/api/traces/{trace_id}", base_url.trim_end_matches('/'));
    let mut request = agent.get(&url);
    if let Some((user, password)) = auth {
        request = request.set(
            "Authorization",
            &format!(
                "Basic {}",
                base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    format!("{user}:{password}")
                )
            ),
        );
    }

    request
        .call()
        .map_err(|error| format!("trace detail request failed for {url}: {error}"))?
        .into_string()
        .map_err(|error| format!("trace detail response should be readable for {url}: {error}"))
        .and_then(|body| {
            serde_json::from_str::<Value>(&body).map_err(|error| {
                format!("trace detail response should be json for {url}: {error}; body={body}")
            })
        })
}

fn validate_push_terminal_failure_trace_detail(
    detail: &Value,
    service_name: &str,
) -> Result<(), String> {
    let expected_environment = env_or_default("MP_LIVE_EXPECTED_DEPLOYMENT_ENVIRONMENT", "dev");
    let batches = detail
        .get("batches")
        .and_then(Value::as_array)
        .ok_or_else(|| "Tempo trace detail should contain batches".to_string())?;

    let mut found_span = false;
    for batch in batches {
        let resource_service = batch
            .get("resource")
            .and_then(|resource| resource.get("attributes"))
            .and_then(Value::as_array)
            .and_then(|attributes| json_attribute_value(attributes, "service.name"));
        let resource_attributes = batch
            .get("resource")
            .and_then(|resource| resource.get("attributes"))
            .and_then(Value::as_array)
            .ok_or_else(|| "Tempo trace detail resource should contain attributes".to_string())?;
        let spans = batch.get("scopeSpans").and_then(Value::as_array);
        if resource_service.as_deref() != Some(service_name) {
            continue;
        }
        require_attribute(resource_attributes, "service.namespace", "mp-platform")?;
        require_attribute(
            resource_attributes,
            "deployment.environment",
            &expected_environment,
        )?;
        require_attribute(
            resource_attributes,
            "lane",
            "business-push-terminal-failure-live",
        )?;
        for span in spans
            .into_iter()
            .flatten()
            .flat_map(|scope_span| scope_span.get("spans").and_then(Value::as_array))
            .flatten()
        {
            if span.get("name").and_then(Value::as_str) != Some(PUSH_TERMINAL_FAILURE_SPAN) {
                continue;
            }
            let attributes = span
                .get("attributes")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    "push terminal failure span should contain attributes".to_string()
                })?;
            require_attribute(attributes, "delivery.stage", "push_terminal_failure")?;
            require_attribute(attributes, "push.type", "pts_update")?;
            require_attribute(attributes, "push.channel", "none")?;
            require_attribute(attributes, "status", "error")?;
            require_attribute(attributes, "error.type", "no_available_provider")?;
            reject_attribute(attributes, "user_id")?;
            reject_attribute(attributes, "device_id")?;
            found_span = true;
        }
    }

    if !found_span {
        return Err(format!(
            "Tempo trace detail should contain {PUSH_TERMINAL_FAILURE_SPAN} for service {service_name}"
        ));
    }

    let detail_text = detail.to_string();
    for forbidden in [
        "fcm-terminal-failure-token",
        "hello from terminal push acceptance",
        "event-business-terminal-push-acceptance",
        "\"app_id\"",
        "\"user_id\"",
        "\"device_id\"",
        "\"message_id\"",
        "\"file_id\"",
        "\"filename\"",
        "\"delivery_seq\"",
    ] {
        if detail_text.contains(forbidden) {
            return Err(format!(
                "Tempo trace detail must not contain sensitive or high-cardinality value {forbidden}"
            ));
        }
    }
    Ok(())
}

fn validate_updates_slow_trace_detail(detail: &Value, service_name: &str) -> Result<(), String> {
    let expected_environment = env_or_default("MP_LIVE_EXPECTED_DEPLOYMENT_ENVIRONMENT", "dev");
    let batches = detail
        .get("batches")
        .and_then(Value::as_array)
        .ok_or_else(|| "Tempo trace detail should contain batches".to_string())?;
    let mut found_span = false;

    for batch in batches {
        let resource_attributes = batch
            .get("resource")
            .and_then(|resource| resource.get("attributes"))
            .and_then(Value::as_array)
            .ok_or_else(|| "Tempo trace detail resource should contain attributes".to_string())?;
        if json_attribute_value(resource_attributes, "service.name").as_deref()
            != Some(service_name)
        {
            continue;
        }
        require_attribute(resource_attributes, "service.namespace", "mp-platform")?;
        require_attribute(
            resource_attributes,
            "deployment.environment",
            &expected_environment,
        )?;
        require_attribute(resource_attributes, "lane", "business-updates-slow-live")?;

        for span in batch
            .get("scopeSpans")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|scope_span| scope_span.get("spans").and_then(Value::as_array))
            .flatten()
        {
            if span.get("name").and_then(Value::as_str) != Some("handle") {
                continue;
            }
            let attributes = span
                .get("attributes")
                .and_then(Value::as_array)
                .ok_or_else(|| "Updates slow span should contain attributes".to_string())?;
            require_attribute(attributes, "method", "updates.getDifference")?;
            require_attribute(attributes, "request.slow", "true")?;
            require_attribute(attributes, "request.class", "slow")?;
            let duration_ms = json_attribute_value(attributes, "request.duration_ms")
                .ok_or_else(|| "Updates slow span should contain request.duration_ms".to_string())?
                .parse::<f64>()
                .map_err(|error| format!("request.duration_ms should be numeric: {error}"))?;
            if !duration_ms.is_finite() || duration_ms < 0.0 {
                return Err(format!(
                    "request.duration_ms should be finite and non-negative: {duration_ms}"
                ));
            }
            for forbidden in [
                "app_id",
                "user_id",
                "device_id",
                "request_id",
                "pts",
                "qts",
                "date",
            ] {
                reject_attribute(attributes, forbidden)?;
            }
            found_span = true;
        }
    }

    if !found_span {
        return Err(format!(
            "Tempo trace detail should contain slow Updates handle span for service {service_name}"
        ));
    }
    let detail_text = detail.to_string();
    for forbidden in [
        "\"app_id\"",
        "\"user_id\"",
        "\"device_id\"",
        "\"request_id\"",
        "\"pts\"",
        "\"qts\"",
        "\"date\"",
    ] {
        if detail_text.contains(forbidden) {
            return Err(format!(
                "Updates trace detail must not contain sensitive or high-cardinality key {forbidden}"
            ));
        }
    }
    Ok(())
}

fn require_attribute(attributes: &[Value], key: &str, expected: &str) -> Result<(), String> {
    let actual = json_attribute_value(attributes, key);
    if actual.as_deref() == Some(expected) {
        Ok(())
    } else {
        Err(format!(
            "attribute {key} should be {expected:?}, got {actual:?}"
        ))
    }
}

fn reject_attribute(attributes: &[Value], key: &str) -> Result<(), String> {
    if json_attribute_value(attributes, key).is_none() {
        Ok(())
    } else {
        Err(format!("trace span must not export attribute {key}"))
    }
}

fn json_attribute_value(attributes: &[Value], key: &str) -> Option<String> {
    attributes
        .iter()
        .find(|attribute| attribute.get("key").and_then(Value::as_str) == Some(key))
        .and_then(|attribute| attribute.get("value"))
        .and_then(|value| {
            value
                .get("stringValue")
                .or_else(|| value.get("intValue"))
                .or_else(|| value.get("doubleValue"))
                .or_else(|| value.get("boolValue"))
        })
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| value.to_string())
        })
}

async fn otel_test_lock() -> AsyncMutexGuard<'static, ()> {
    OTEL_TEST_LOCK.lock().await
}

#[derive(Debug)]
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
        .connection_id("otel-tempo-business-acceptance".to_string())
        .session_id(77)
        .device_id(8801)
        .user_id(Some(42))
        .app_id(Some(600))
        .request_id(9_001)
        .method_id(method_id)
        .build()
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

#[derive(Debug)]
struct MismatchedPushProvider;

#[async_trait]
impl ExternalPushProvider for MismatchedPushProvider {
    fn name(&self) -> &str {
        "apns"
    }

    async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
        PushResult::Sent
    }

    fn is_available(&self) -> bool {
        true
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
            event_id: Some("event-business-trace-acceptance".to_string()),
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

fn visible_message_push_notification(user_id: i64, device_id: i64) -> PushNotification {
    PushNotification {
        app_id: 9,
        user_id,
        device_ids: vec![device_id],
        push_type: PushType::PtsUpdate,
        update_message: Some(UpdateMessage {
            app_id: 9,
            channel_id: None,
            user_id,
            device_id,
            pts: 11,
            qts: 0,
            seq: 12,
            event_id: Some("event-business-terminal-push-acceptance".to_string()),
            update: UkUpdate {
                kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                    message: Some(UkMessage {
                        kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                            id: 77,
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 1001,
                                    app_id: Some(9),
                                })),
                            }),
                            peer_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 2002,
                                    app_id: Some(9),
                                })),
                            }),
                            date: 123,
                            payload: "hello from terminal push acceptance".to_string(),
                        })),
                    }),
                    pts: 11,
                    pts_count: 1,
                })),
            },
            pts_count: 1,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        }),
        seq: Some(12),
    }
}

fn consumer_with_bridge() -> (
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
    .with_push_delivery(Arc::new(StaticPushBridge { result: Ok(()) }));
    (bus, consumer)
}

/// Waits for the detached delivery worker to record terminal failure before flushing traces.
async fn run_no_available_provider_terminal_push_failure() -> Arc<InMemoryExternalPushFailureStore>
{
    let failure_store = Arc::new(InMemoryExternalPushFailureStore::new(10));
    let token_resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
    token_resolver.insert(test_resolved_device_push_token(
        9,
        42,
        7,
        DevicePushProvider::Fcm,
        "fcm-terminal-failure-token",
    ));

    let bus = Arc::new(InMemoryBasuEventBus::new());
    let consumer = WriteEventConsumer::new(
        Arc::clone(&bus),
        Arc::new(UpdateStateManager::new()),
        Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
    )
    .with_push_delivery(Arc::new(StaticPushBridge {
        result: Err("BROADCAST_FAILED: offline".to_string()),
    }))
    .with_external_push(
        vec![Arc::new(MismatchedPushProvider) as Arc<dyn ExternalPushProvider>],
        token_resolver,
    )
    .with_external_push_failure_store(failure_store.clone() as Arc<dyn ExternalPushFailureStore>);

    bus.publish(UpdatesEvent::PushNotification(
        visible_message_push_notification(42, 7),
    ))
    .expect("publish push notification");

    assert_eq!(consumer.consume_once(10), 1);
    tokio::time::timeout(Duration::from_secs(3), async {
        while failure_store
            .list_failures(1)
            .expect("read push failure store")
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("push worker should record terminal failure");
    failure_store
}

fn run_updates_slow_difference_request() {
    let manager = Arc::new(UpdatesManager::with_config(
        Arc::new(UpdateStateManager::new()),
        UpdatesConfig::default(),
    ));
    let handler = UpdatesGetDifferenceHandler::with_slow_request_ms(manager, 0);
    let context = RpcContext::builder()
        .connection_id("updates-slow-live-acceptance".to_string())
        .session_id(1)
        .device_id(7)
        .user_id(Some(42))
        .app_id(Some(9))
        .request_id(1)
        .method_id(ApiMethodId::ApiUpdatesGetdifference as i32)
        .build();
    let request = UpdatesGetDifferenceRequest {
        pts: 0,
        pts_limit: None,
        pts_total_limit: None,
        date: 0,
        qts: 0,
        qts_limit: None,
        ..Default::default()
    };

    handler
        .handle(&context, &prost::Message::encode_to_vec(&request))
        .expect("Updates slow acceptance request should succeed");
}

fn assert_no_available_provider_terminal_failure_store(
    failure_store: &InMemoryExternalPushFailureStore,
) {
    let failures = failure_store
        .list_failures(10)
        .expect("failure store should list terminal push failures");
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].status, ExternalPushFailureStatus::Terminal);
    assert_eq!(failures[0].provider, "none");
    assert_eq!(failures[0].provider_error, "no provider for platform=fcm");
    assert_eq!(
        failures[0].next_retry_at_or_status,
        "terminal:no_available_provider"
    );
}

fn assert_tempo_query_contract(spec: BusinessTraceAcceptanceSpec) {
    assert!(
        spec.tempo_query.starts_with('{') && spec.tempo_query.ends_with('}'),
        "{} Tempo query must be a TraceQL selector",
        spec.domain
    );
    assert!(
        spec.tempo_query
            .contains(r#"resource.service.namespace="mp-platform""#),
        "{} Tempo query must scope to backend service namespace",
        spec.domain
    );
    for term in spec.tempo_query_terms {
        assert!(
            spec.tempo_query.contains(term),
            "{} Tempo query must contain {term}",
            spec.domain
        );
    }
    for forbidden in [
        "user_id",
        "device_id",
        "file_id",
        "message_id",
        "key_fingerprint",
    ] {
        assert!(
            !spec.tempo_query.contains(forbidden),
            "{} Tempo query must avoid high-cardinality or sensitive field {forbidden}",
            spec.domain
        );
    }
}

#[test]
fn updates_get_state_span_does_not_export_tenant_or_user_identifiers() {
    assert!(
        !UPDATES_GET_STATE_SOURCE
            .contains("fields(app_id = context.app_id, user_id = context.user_id)"),
        "Updates getState tracing span must not export app_id or user_id"
    );
}

#[test]
fn tempo_business_trace_specs_cover_file_updates_push_and_rpc_entrypoints() {
    let domains = BUSINESS_TRACE_SPECS
        .iter()
        .map(|spec| spec.domain)
        .collect::<Vec<_>>();
    assert_eq!(domains, ["file", "updates", "push", "rpc"]);

    for spec in BUSINESS_TRACE_SPECS {
        assert_tempo_query_contract(*spec);
    }

    let file_spec = BUSINESS_TRACE_SPECS
        .iter()
        .find(|spec| spec.domain == "file")
        .expect("file trace spec should exist");
    for span_name in file_spec.span_names {
        assert!(
            FILE_API_SOURCE.contains(span_name),
            "file trace source should expose span {span_name}"
        );
    }
    for attr in file_spec.required_attributes {
        assert!(
            FILE_API_SOURCE.contains(attr),
            "file trace source should expose {attr}"
        );
    }
    for marker in file_spec.source_markers {
        assert!(
            FILE_API_SOURCE.contains(marker),
            "file trace source should expose failure marker {marker}"
        );
    }

    let updates_spec = BUSINESS_TRACE_SPECS
        .iter()
        .find(|spec| spec.domain == "updates")
        .expect("updates trace spec should exist");
    for span_name in updates_spec.span_names {
        assert!(
            UPDATES_HANDLERS_SOURCE.contains(span_name),
            "updates trace source should expose span {span_name}"
        );
    }
    for attr in updates_spec.required_attributes {
        assert!(
            UPDATES_HANDLERS_SOURCE.contains(attr),
            "updates trace source should expose {attr}"
        );
    }
    for marker in updates_spec.source_markers {
        assert!(
            UPDATES_HANDLERS_SOURCE.contains(marker),
            "updates trace source should expose marker {marker}"
        );
    }
    assert!(UPDATES_HANDLERS_SOURCE.contains("updates.getDifference"));
    assert!(UPDATES_HANDLERS_SOURCE.contains("updates.getChannelDifference"));
    assert!(UPDATES_HANDLERS_SOURCE.contains("method = \"updates.getDifference\""));
    assert!(UPDATES_HANDLERS_SOURCE.contains("method = \"updates.getChannelDifference\""));

    let push_spec = BUSINESS_TRACE_SPECS
        .iter()
        .find(|spec| spec.domain == "push")
        .expect("push trace spec should exist");
    assert_eq!(
        push_spec.span_names,
        [PUSH_ENQUEUE_SPAN, PUSH_TERMINAL_FAILURE_SPAN]
    );
    for attr in push_spec.required_attributes {
        assert!(
            PUSH_CONSUMER_SOURCE.contains(attr),
            "push trace source should expose {attr}"
        );
    }
    for marker in push_spec.source_markers {
        assert!(
            PUSH_CONSUMER_SOURCE.contains(marker),
            "push trace source should expose failure marker {marker}"
        );
    }
    assert!(
        PUSH_RETRY_SOURCE.contains("retry_attempts_exhausted"),
        "push retries must settle a terminal failure when the retry limit is reached"
    );

    let rpc_spec = BUSINESS_TRACE_SPECS
        .iter()
        .find(|spec| spec.domain == "rpc")
        .expect("rpc trace spec should exist");
    for attr in rpc_spec.required_attributes {
        assert!(
            METHOD_REGISTRY_SOURCE.contains(attr) || OBSERVABILITY_TRACING_SOURCE.contains(attr),
            "rpc trace source should expose {attr}"
        );
    }
    for marker in rpc_spec.source_markers {
        assert!(
            METHOD_REGISTRY_SOURCE.contains(marker)
                || OBSERVABILITY_TRACING_SOURCE.contains(marker),
            "rpc trace source should expose marker {marker}"
        );
    }

    assert!(OBSERVABILITY_TRACING_SOURCE.contains("rpc_method_id"));
    assert!(OBSERVABILITY_TRACING_SOURCE.contains("RpcSpanAttributes::new"));
    assert!(OBSERVABILITY_TRACING_SOURCE.contains("normalize_im_status"));
    assert!(METHOD_REGISTRY_SOURCE.contains("rpc_dispatch_span("));
    assert!(METHOD_REGISTRY_SOURCE.contains("rpc_span_name(method_name)"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updates_push_business_span_exports_to_configured_otlp_collector_not_live_tempo_drilldown()
{
    let _guard = otel_test_lock().await;
    let captured = CapturedOtlpRequests::default();
    let otlp_endpoint = "http://127.0.0.1:4318/v1/traces";

    let (provider, subscriber) = init_test_tracing(
        otlp_endpoint,
        "mp-server-business-trace-acceptance",
        "business-updates-push",
        captured.clone(),
    )
    .expect("tracing should initialize");

    let (bus, consumer) = consumer_with_bridge();
    tracing::subscriber::with_default(subscriber, || {
        bus.publish(UpdatesEvent::PushNotification(push_notification(
            42,
            7,
            PushType::Realtime,
        )))
        .expect("publish push notification");

        assert_eq!(consumer.consume_once(10), 1);
    });

    shutdown_provider(provider).await;

    let spans = captured.span_snapshots();
    let push_span = find_span(&spans, PUSH_ENQUEUE_SPAN);
    assert_eq!(
        push_span.resource_attr("service.name"),
        Some("mp-server-business-trace-acceptance")
    );
    assert_eq!(
        push_span.resource_attr("service.namespace"),
        Some("mp-platform")
    );
    assert_eq!(
        push_span.resource_attr("deployment.environment"),
        Some("acceptance")
    );
    assert_eq!(
        push_span.resource_attr("lane"),
        Some("business-updates-push")
    );
    assert_eq!(push_span.attr("delivery.stage"), Some("push_enqueue"));
    assert_eq!(push_span.attr("push.type"), Some("realtime"));
    assert_eq!(push_span.attr("push.channel"), Some("websocket"));
    assert_eq!(push_span.attr("status"), Some("delivered"));
    assert_eq!(push_span.attr("error.type"), Some("none"));
    assert!(push_span.attr("user_id").is_none());
    assert!(push_span.attr("device_id").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updates_push_failure_span_records_terminal_attributes_not_live_tempo_drilldown() {
    let _guard = otel_test_lock().await;
    let captured = CapturedOtlpRequests::default();
    let otlp_endpoint = "http://127.0.0.1:4318/v1/traces";

    let (provider, subscriber) = init_test_tracing(
        otlp_endpoint,
        "mp-server-business-trace-acceptance",
        "business-updates-push-failure",
        captured.clone(),
    )
    .expect("tracing should initialize");

    let (bus, consumer) = {
        let bus = Arc::new(InMemoryBasuEventBus::new());
        let consumer = WriteEventConsumer::new(
            Arc::clone(&bus),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_push_delivery(Arc::new(StaticPushBridge {
            result: Err("offline".to_string()),
        }));
        (bus, consumer)
    };

    tracing::subscriber::with_default(subscriber, || {
        bus.publish(UpdatesEvent::PushNotification(push_notification(
            77,
            99,
            PushType::Realtime,
        )))
        .expect("publish push notification");

        assert_eq!(consumer.consume_once(10), 1);
    });

    shutdown_provider(provider).await;

    let spans = captured.span_snapshots();
    let push_span = find_span(&spans, PUSH_ENQUEUE_SPAN);
    assert_eq!(push_span.attr("delivery.stage"), Some("push_enqueue"));
    assert_eq!(push_span.attr("push.type"), Some("realtime"));
    assert_eq!(push_span.attr("push.channel"), Some("websocket"));
    assert_eq!(push_span.attr("status"), Some("offline"));
    assert_eq!(push_span.attr("error.type"), Some("push_bridge_error"));
    assert!(push_span.attr("user_id").is_none());
    assert!(push_span.attr("device_id").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_terminal_failure_span_exports_no_available_provider_to_configured_otlp_collector_not_live_tempo_drilldown(
) {
    let _guard = otel_test_lock().await;
    let captured = CapturedOtlpRequests::default();
    let otlp_endpoint = "http://127.0.0.1:4318/v1/traces";

    let (provider, subscriber) = init_test_tracing(
        otlp_endpoint,
        "mp-server-business-trace-acceptance",
        "business-push-terminal-failure",
        captured.clone(),
    )
    .expect("tracing should initialize");

    let failure_store = run_no_available_provider_terminal_push_failure()
        .with_subscriber(subscriber)
        .await;
    assert_no_available_provider_terminal_failure_store(&failure_store);

    shutdown_provider(provider).await;

    let spans = captured.span_snapshots();
    let terminal_span = find_span_with_decode_errors(
        &spans,
        PUSH_TERMINAL_FAILURE_SPAN,
        &captured.decode_errors(),
    );
    let enqueue_span = find_span(&spans, PUSH_ENQUEUE_SPAN);
    assert_eq!(terminal_span.trace_id, enqueue_span.trace_id);
    assert_eq!(
        terminal_span.resource_attr("service.name"),
        Some("mp-server-business-trace-acceptance")
    );
    assert_eq!(
        terminal_span.resource_attr("lane"),
        Some("business-push-terminal-failure")
    );
    assert_eq!(
        terminal_span.attr("delivery.stage"),
        Some("push_terminal_failure")
    );
    assert_eq!(terminal_span.attr("push.type"), Some("pts_update"));
    assert_eq!(terminal_span.attr("push.channel"), Some("none"));
    assert_eq!(terminal_span.attr("status"), Some("error"));
    assert_eq!(
        terminal_span.attr("error.type"),
        Some("no_available_provider")
    );
    assert!(terminal_span.attr("user_id").is_none());
    assert!(terminal_span.attr("device_id").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "slow: requires live Collector, Tempo, and Grafana; run explicitly with --ignored --exact"]
async fn push_terminal_failure_span_is_queryable_in_live_tempo_and_grafana_proxy() {
    let _guard = otel_test_lock().await;
    let started_at_unix_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after unix epoch")
        .as_secs()
        .saturating_sub(1);
    let otlp_endpoint = env_or_default("MP_LIVE_OTLP_TRACES_ENDPOINT", "http://127.0.0.1:14319");
    let tempo_base_url = env_or_default("MP_LIVE_TEMPO_URL", "http://127.0.0.1:13202");
    let grafana_base_url = env_or_default("MP_LIVE_GRAFANA_URL", "http://127.0.0.1:13002");
    let grafana_user = env_or_default("MP_LIVE_GRAFANA_USER", "admin");
    let grafana_password = env_or_default("MP_LIVE_GRAFANA_PASSWORD", "admin");
    let service_name = "mp-server-live-push-terminal".to_string();

    let lane = "business-push-terminal-failure-live";
    let (provider, subscriber) = init_live_tracing(&otlp_endpoint, &service_name, lane)
        .expect("live tracing should initialize");

    let failure_store = run_no_available_provider_terminal_push_failure()
        .with_subscriber(subscriber)
        .await;
    assert_no_available_provider_terminal_failure_store(&failure_store);

    shutdown_provider(provider).await;

    let trace_id = wait_for_tempo_and_grafana_trace(
        tempo_base_url,
        grafana_base_url,
        service_name.clone(),
        format!(
            r#"{{ resource.service.name="{service_name}" && resource.lane="{lane}" && name="{PUSH_TERMINAL_FAILURE_SPAN}" && span.delivery.stage="push_terminal_failure" }}"#
        ),
        started_at_unix_seconds,
        (&grafana_user, &grafana_password),
        validate_push_terminal_failure_trace_detail,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    eprintln!("live push terminal failure trace verified: service_name={service_name}, trace_id={trace_id}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "slow: requires live Collector, Tempo, and Grafana; run explicitly with --ignored --exact"]
async fn updates_slow_request_span_is_queryable_in_live_tempo_and_grafana_proxy() {
    let _guard = otel_test_lock().await;
    let started_at_unix_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after unix epoch")
        .as_secs()
        .saturating_sub(1);
    let otlp_endpoint = env_or_default("MP_LIVE_OTLP_TRACES_ENDPOINT", "http://127.0.0.1:14319");
    let tempo_base_url = env_or_default("MP_LIVE_TEMPO_URL", "http://127.0.0.1:13202");
    let grafana_base_url = env_or_default("MP_LIVE_GRAFANA_URL", "http://127.0.0.1:13002");
    let grafana_user = env_or_default("MP_LIVE_GRAFANA_USER", "admin");
    let grafana_password = env_or_default("MP_LIVE_GRAFANA_PASSWORD", "admin");
    let service_name = "mp-server-live-updates-slow".to_string();
    let lane = "business-updates-slow-live";

    let (provider, subscriber) = init_live_tracing(&otlp_endpoint, &service_name, lane)
        .expect("live tracing should initialize");
    tracing::subscriber::with_default(subscriber, run_updates_slow_difference_request);
    shutdown_provider(provider).await;

    let query = format!(
        r#"{{ resource.service.name="{service_name}" && resource.lane="{lane}" && name="handle" && span.method="updates.getDifference" && span.request.slow=true }}"#
    );
    let trace_id = wait_for_tempo_and_grafana_trace(
        tempo_base_url,
        grafana_base_url,
        service_name.clone(),
        query,
        started_at_unix_seconds,
        (&grafana_user, &grafana_password),
        validate_updates_slow_trace_detail,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    eprintln!(
        "live Updates slow request trace verified: service_name={service_name}, trace_id={trace_id}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_dispatch_span_and_low_cardinality_method_label_are_exported_not_live_tempo_drilldown()
{
    let _guard = otel_test_lock().await;
    let captured = CapturedOtlpRequests::default();
    let otlp_endpoint = "http://127.0.0.1:4318/v1/traces";

    let (provider, subscriber) = init_test_tracing(
        otlp_endpoint,
        "mp-server-otel-acceptance",
        "trace-core-chain",
        captured.clone(),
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

    shutdown_provider(provider).await;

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
        rpc_span.attr("rpc.method"),
        Some("acceptance.traceCoreChain")
    );
    assert_eq!(rpc_span.attr("rpc.method_id"), Some("96001"));
    assert_eq!(rpc_span.attr("app.scope"), Some("app_scoped"));
    assert_eq!(rpc_span.attr("auth.state"), Some("authenticated"));
    assert_eq!(rpc_span.attr("error.type"), Some("none"));
    assert!(rpc_span.attr("user_id").is_none());
    assert!(rpc_span.attr("device_id").is_none());
}
