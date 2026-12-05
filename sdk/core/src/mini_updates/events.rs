//! `dist.events.batch` records (mp-sdk-core.md §2 `updates/events.rs`, §10 queue).

mod queue;
mod reporter;
mod send;
mod track_event;

pub use mp_contract::DistEventsBatchRequestEvents as DistEvent;
pub use queue::AppEventQueue;
pub use reporter::EventReporter;
pub use send::EventFlush;
use serde::{Deserialize, Serialize};
pub use track_event::{LaunchTrackEvent, LaunchTrackEventKind};

/// Maximum number of events in one `dist.events.batch` request.
pub const EVENT_BATCH_MAX: usize = 500;
/// Maximum number of queued events per app before FIFO eviction (§10).
pub const EVENT_QUEUE_MAX_ENTRIES: usize = 5000;
/// Maximum queued event bytes per app before FIFO eviction (§10).
pub const EVENT_QUEUE_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Maximum number of events in one ticket-scoped recording call.
pub(crate) const TRACK_BATCH_MAX: usize = 50;

/// One tracked event as sent in `dist.events.batch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackEvent {
    /// Event name.
    pub name: String,
    /// Client timestamp in Unix milliseconds.
    pub ts_ms: i64,
    /// Event properties (JSON object).
    #[serde(default)]
    pub props: serde_json::Value,
}

/// Splits `events` into request batches of at most [`EVENT_BATCH_MAX`] events, in order.
pub fn split_event_batches(events: Vec<TrackEvent>) -> Vec<Vec<TrackEvent>> {
    tracing::debug!(count = events.len(), "split_event_batches");
    let mut batches = Vec::with_capacity(events.len().div_ceil(EVENT_BATCH_MAX));
    let mut iter = events.into_iter().peekable();
    while iter.peek().is_some() {
        batches.push(iter.by_ref().take(EVENT_BATCH_MAX).collect());
    }
    batches
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(i: usize) -> TrackEvent {
        TrackEvent {
            name: format!("e{i}"),
            ts_ms: i as i64,
            props: serde_json::Value::Null,
        }
    }

    #[test]
    fn should_return_no_batch_when_no_events() {
        assert!(split_event_batches(Vec::new()).is_empty());
    }

    #[test]
    fn should_split_at_batch_max_and_keep_order() {
        let events: Vec<_> = (0..EVENT_BATCH_MAX * 2 + 1).map(event).collect();
        let batches = split_event_batches(events);
        assert_eq!(batches.len(), 3);
        assert_eq!(batches[0].len(), EVENT_BATCH_MAX);
        assert_eq!(batches[1].len(), EVENT_BATCH_MAX);
        assert_eq!(batches[2].len(), 1);
        assert_eq!(batches[2][0].name, format!("e{}", EVENT_BATCH_MAX * 2));
    }

    #[test]
    fn should_default_props_when_missing_in_json() {
        let parsed: TrackEvent = serde_json::from_str(r#"{"name":"open","ts_ms":1}"#).unwrap();
        assert_eq!(parsed.props, serde_json::Value::Null);
    }
}
