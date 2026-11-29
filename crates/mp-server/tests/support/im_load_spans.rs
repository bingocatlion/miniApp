//! Measures the server's existing websocket push enqueue span during the local load fixture.

use std::{
    fmt::Debug,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use mp_server::observability::tracing::PUSH_ENQUEUE_SPAN;
use tracing::{
    field::{Field, Visit},
    span::{Attributes, Id, Record},
    Subscriber,
};
use tracing_subscriber::{layer::Context, registry::LookupSpan, Layer};

#[derive(Clone, Default)]
pub(super) struct PushEnqueueSamples(Arc<Mutex<Vec<Duration>>>);

struct Sample {
    started: Instant,
    delivered: bool,
}

#[derive(Default)]
struct Fields {
    websocket: bool,
    delivered: bool,
}

impl Visit for Fields {
    /// Reads the bounded transport and delivery status labels.
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "push.channel" => self.websocket = value == "websocket",
            "status" => self.delivered = value == "delivered",
            _ => {}
        }
    }

    /// Handles the display-formatted delivery status recorded by the push consumer.
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        if matches!(field.name(), "push.channel" | "status") {
            self.record_str(field, format!("{value:?}").trim_matches('"'));
        }
    }
}

impl<S: Subscriber + for<'lookup> LookupSpan<'lookup>> Layer<S> for PushEnqueueSamples {
    /// Starts timing the WebSocket enqueue boundary.
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if attrs.metadata().name() != PUSH_ENQUEUE_SPAN {
            return;
        }
        let mut fields = Fields::default();
        attrs.record(&mut fields);
        if fields.websocket {
            ctx.span(id).unwrap().extensions_mut().insert(Sample {
                started: Instant::now(),
                delivered: false,
            });
        }
    }

    /// Retains only events that reach the WebSocket delivery bridge successfully.
    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        let span = ctx.span(id).unwrap();
        let mut fields_mut = span.extensions_mut();
        if let Some(sample) = fields_mut.get_mut::<Sample>() {
            let mut fields = Fields::default();
            values.record(&mut fields);
            sample.delivered |= fields.delivered;
        }
    }

    /// Records the measured duration once the push span has closed.
    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let span = ctx.span(&id).unwrap();
        let fields = span.extensions();
        if let Some(sample) = fields.get::<Sample>() {
            if sample.delivered {
                self.0.lock().unwrap().push(sample.started.elapsed());
            }
        }
    }
}

impl PushEnqueueSamples {
    /// Returns sample count and nearest-rank p95 in milliseconds.
    pub(super) fn summary(&self) -> (usize, f64) {
        let mut samples = self.0.lock().unwrap();
        assert!(
            !samples.is_empty(),
            "no successful WebSocket push.enqueue spans were recorded"
        );
        samples.sort_unstable();
        let index = (95 * samples.len()).div_ceil(100) - 1;
        (samples.len(), samples[index].as_secs_f64() * 1000.0)
    }
}
