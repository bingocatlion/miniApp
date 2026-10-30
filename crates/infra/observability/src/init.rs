//! Process setup: OTel tracer provider + JSON logs (+ OTLP export with the `otlp` feature).

use opentelemetry::trace::TracerProvider as _;
use tracing_subscriber::layer::SubscriberExt;

use crate::layer::{JsonLogLayer, ServiceInfo, Sink};

/// Builds the subscriber: env filter, OTel layer on `tracer`, then the JSON log layer (so logs see the OTel ids).
pub fn subscriber(
    info: ServiceInfo,
    sink: Sink,
    tracer: opentelemetry_sdk::trace::Tracer,
    filter: &str,
) -> Box<dyn tracing::Subscriber + Send + Sync> {
    crate::types::set_person_key(&info.hash_key);
    let filter = tracing_subscriber::EnvFilter::try_new(filter)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    Box::new(
        tracing_subscriber::registry()
            .with(filter)
            .with(tracing_opentelemetry::layer().with_tracer(tracer))
            .with(JsonLogLayer::new(info, sink)),
    )
}

/// Installs the global subscriber writing JSON to stdout; with the `otlp` feature and `OTEL_EXPORTER_OTLP_ENDPOINT`
/// set, spans are exported over OTLP gRPC. Keep the guard alive; dropping it flushes and shuts the provider down.
pub fn init(info: ServiceInfo, filter: &str) -> Guard {
    opentelemetry::global::set_text_map_propagator(
        opentelemetry_sdk::propagation::TraceContextPropagator::new(),
    );
    let builder = opentelemetry_sdk::trace::SdkTracerProvider::builder();
    #[cfg(feature = "otlp")]
    let builder = match std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT") {
        Ok(_) => match opentelemetry_otlp::SpanExporter::builder()
            .with_tonic()
            .build()
        {
            Ok(exporter) => builder.with_batch_exporter(exporter),
            Err(e) => {
                eprintln!("mp-observability: OTLP exporter disabled: {e}");
                builder
            }
        },
        Err(_) => builder,
    };
    let provider = builder
        .with_resource(
            opentelemetry_sdk::Resource::builder()
                .with_service_name(info.service.clone())
                .build(),
        )
        .build();
    let tracer = provider.tracer(info.service.clone());
    let sink: Sink = std::sync::Arc::new(std::sync::Mutex::new(std::io::stdout()));
    if tracing::subscriber::set_global_default(subscriber(info, sink, tracer, filter)).is_err() {
        eprintln!("mp-observability: a global subscriber was already installed");
    }
    Guard(provider)
}

/// Owns the tracer provider.
pub struct Guard(pub opentelemetry_sdk::trace::SdkTracerProvider);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}
