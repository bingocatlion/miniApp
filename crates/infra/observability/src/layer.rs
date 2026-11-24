//! JSON log Layer (observability.md §2): one line per event, scrubbed fields, OTel trace/span ids.

use std::io::Write;
use std::sync::{Arc, Mutex};

use opentelemetry::trace::TraceContextExt;
use serde_json::{Map, Value};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::Subscriber;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::Layer;

use crate::class::{class_of, LogClass};
use crate::scrub::{hmac16, scan, scrub_field};

/// Static attributes of the process.
#[derive(Clone)]
pub struct ServiceInfo {
    pub service: String,
    pub domain: String,
    pub env: String,
    pub region: String,
    pub version: String,
    /// Per-environment HMAC key for class B (from KMS in production).
    pub hash_key: Vec<u8>,
}

/// Where JSON lines go.
pub type Sink = Arc<Mutex<dyn Write + Send>>;

/// The Layer.
pub struct JsonLogLayer {
    info: ServiceInfo,
    sinks: Vec<Sink>,
}

impl JsonLogLayer {
    /// Layer writing to `sink`.
    pub fn new(info: ServiceInfo, sink: Sink) -> JsonLogLayer {
        Self::with_sinks(info, vec![sink])
    }

    /// Writes each scrubbed JSON record to all configured sinks.
    pub fn with_sinks(info: ServiceInfo, sinks: Vec<Sink>) -> Self {
        Self { info, sinks }
    }
}

/// Raw field values of a span or event (scrubbed only when written).
#[derive(Default, Clone)]
struct Fields(Map<String, Value>);

impl Visit for Fields {
    fn record_str(&mut self, f: &Field, v: &str) {
        self.0.insert(f.name().into(), Value::String(v.into()));
    }
    fn record_i64(&mut self, f: &Field, v: i64) {
        self.0.insert(f.name().into(), Value::from(v));
    }
    fn record_u64(&mut self, f: &Field, v: u64) {
        self.0.insert(f.name().into(), Value::from(v));
    }
    fn record_f64(&mut self, f: &Field, v: f64) {
        self.0.insert(f.name().into(), Value::from(v));
    }
    fn record_bool(&mut self, f: &Field, v: bool) {
        self.0.insert(f.name().into(), Value::from(v));
    }
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        self.0
            .insert(f.name().into(), Value::String(format!("{v:?}")));
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for JsonLogLayer {
    fn on_new_span(
        &self,
        attrs: &Attributes<'_>,
        id: &Id,
        ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = Fields::default();
        attrs.record(&mut fields);
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().insert(fields);
        }
    }

    fn on_event(&self, event: &tracing::Event<'_>, ctx: tracing_subscriber::layer::Context<'_, S>) {
        // span fields from the root down, then the event's own fields (event wins)
        let mut raw = Map::new();
        let (mut trace_id, mut span_id) = (String::new(), String::new());
        if let Some(scope) = ctx.event_scope(event) {
            let spans: Vec<_> = scope.from_root().collect();
            for span in &spans {
                if let Some(f) = span.extensions().get::<Fields>() {
                    raw.extend(f.0.clone());
                }
            }
            if let Some(leaf) = spans.last() {
                if let Some(otel) = leaf.extensions().get::<tracing_opentelemetry::OtelData>() {
                    // Same rule as the SDK when it builds the span: a valid parent (local or remote, set after creation by
                    // `set_parent`) owns the trace id; otherwise the id pre-assigned on the builder.
                    let parent = otel.parent_cx.span().span_context().clone();
                    let tid = if parent.is_valid() {
                        parent.trace_id()
                    } else {
                        otel.builder.trace_id.unwrap_or_else(|| parent.trace_id())
                    };
                    trace_id = tid.to_string();
                    span_id = otel
                        .builder
                        .span_id
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                }
            }
        }
        let mut ev = Fields::default();
        event.record(&mut ev);
        raw.extend(ev.0);
        let micros = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_micros() as i64)
            .unwrap_or(0);
        let mut line = Map::new();
        line.insert("ts".into(), Value::String(rfc3339_micros(micros)));
        line.insert(
            "level".into(),
            Value::String(event.metadata().level().to_string()),
        );
        for (k, v) in [
            ("service", &self.info.service),
            ("domain", &self.info.domain),
            ("env", &self.info.env),
            ("region", &self.info.region),
            ("version", &self.info.version),
        ] {
            line.insert(k.into(), Value::String(v.clone()));
        }
        line.insert("trace_id".into(), Value::String(trace_id));
        line.insert("span_id".into(), Value::String(span_id));
        let http_request = event.metadata().target() == "mp_http_access";
        let mut fields = Map::new();
        for (name, value) in &raw {
            if http_request {
                let key = match name.as_str() {
                    "http_code" => Some("code"),
                    "http_trace_id" if line["trace_id"] == "" => Some("trace_id"),
                    "http_span_id" if line["span_id"] == "" => Some("span_id"),
                    _ => None,
                };
                if let Some(key) = key {
                    line.insert(key.into(), value.clone());
                    continue;
                }
                if matches!(name.as_str(), "http_trace_id" | "http_span_id") {
                    continue;
                }
            }
            if name == "tenant_ref" {
                let text = value
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| value.to_string());
                line.insert(
                    "tenant_hash".into(),
                    Value::String(
                        if http_request && matches!(text.as_str(), "system" | "anonymous") {
                            text
                        } else {
                            hmac16(&self.info.hash_key, &text)
                        },
                    ),
                );
                continue;
            }
            if http_request && name == "principal_ref" {
                let value = value.as_str().unwrap_or("anonymous");
                let hash = if value == "anonymous" {
                    "anonymous".to_string()
                } else {
                    hmac16(&self.info.hash_key, value)
                };
                line.insert("principal_hash".into(), Value::String(hash));
                continue;
            }
            let class = class_of(name);
            if class == LogClass::A && crate::class::SCHEMA_KEYS.contains(&name.as_str()) {
                let v = match value {
                    Value::String(s) => Value::String(scan(s).0),
                    other => other.clone(),
                };
                line.insert(name.clone(), v);
                continue;
            }
            let (k, v) = scrub_field(name, value, class, &self.info.hash_key);
            fields.insert(k, v);
        }
        line.insert("fields".into(), Value::Object(fields));
        let log = Value::Object(line);
        for sink in &self.sinks {
            if let Ok(mut writer) = sink.lock() {
                let _ = writeln!(writer, "{log}");
            }
        }
    }
}

/// RFC 3339 UTC with microseconds (`2026-11-02T08:00:00.123456Z`).
pub fn rfc3339_micros(unix_micros: i64) -> String {
    let secs = unix_micros.div_euclid(1_000_000);
    let micros = unix_micros.rem_euclid(1_000_000);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    // H. Hinnant's civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{micros:06}Z",
        tod / 3600,
        tod % 3600 / 60,
        tod % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_format_microsecond_utc_timestamps() {
        assert_eq!(rfc3339_micros(0), "1970-01-01T00:00:00.000000Z");
        assert_eq!(
            rfc3339_micros(1_793_318_399_123_456),
            "2026-10-29T23:59:59.123456Z"
        );
        assert_eq!(
            rfc3339_micros(951_782_400_000_001),
            "2000-02-29T00:00:00.000001Z"
        );
    }
}
