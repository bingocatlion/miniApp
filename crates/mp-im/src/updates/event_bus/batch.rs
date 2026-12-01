//! Ordering and retry policy for one batch of Updates events.

use std::collections::HashMap;
use std::future::Future;

use futures_util::future::BoxFuture;

use super::dead_letter_store::{now_unix_ts, DeadLetterRecord};
use crate::updates::types::{UpdateMessage, UpdatePartitionKey, UpdatesEvent, UpdatesStorageError};

type WritePartitions = HashMap<UpdatePartitionKey, Vec<(usize, UpdateMessage)>>;
type Acknowledgement = BoxFuture<'static, Result<(), UpdatesStorageError>>;

/// Decoded events with optional individual broker acknowledgements in arrival order.
#[derive(Default)]
pub struct PendingUpdatesBatch {
    events: Vec<UpdatesEvent>,
    acknowledgements: Vec<Option<Acknowledgement>>,
}

impl PendingUpdatesBatch {
    /// Wraps events polled from a source without deferred acknowledgements.
    pub fn from_events(events: Vec<UpdatesEvent>) -> Self {
        Self {
            events,
            acknowledgements: Vec::new(),
        }
    }

    /// Returns the number of decoded events in this batch.
    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    /// Adds a broker delivery to a batch that owns all of its acknowledgements.
    pub(crate) fn push_delivery(&mut self, event: UpdatesEvent, acknowledgement: Acknowledgement) {
        self.events.push(event);
        self.acknowledgements.push(Some(acknowledgement));
    }

    /// Acknowledges immediately for raw poll callers that do not run an Updates handler.
    pub async fn acknowledge_all(self) -> Vec<UpdatesEvent> {
        acknowledge_receipts(self.acknowledgements).await;
        self.events
    }
}

/// Holds acknowledgements for events with a successful handler or a saved dead letter.
#[must_use = "discarding the batch leaves its broker deliveries unacknowledged"]
pub struct ProcessedUpdatesBatch {
    count: usize,
    acknowledgements: Vec<Option<Acknowledgement>>,
}

impl ProcessedUpdatesBatch {
    /// Acknowledges the processed deliveries and returns the number of events visited.
    pub async fn acknowledge(self) -> usize {
        acknowledge_receipts(self.acknowledgements).await;
        self.count
    }

    /// Completes acknowledgements from the compatibility synchronous dispatcher.
    pub fn acknowledge_blocking(self) -> usize {
        let count = self.count;
        if !self.acknowledgements.is_empty() {
            if let Err(error) = block_on_updates(async move {
                self.acknowledge().await;
                Ok(())
            }) {
                tracing::warn!(%error, "could not run Updates broker acknowledgements");
            }
        }
        count
    }
}

/// Sends individual acknowledgements in arrival order, independently of write sorting.
async fn acknowledge_receipts(acknowledgements: Vec<Option<Acknowledgement>>) {
    for acknowledgement in acknowledgements.into_iter().flatten() {
        if let Err(error) = acknowledgement.await {
            tracing::warn!(%error, "Updates broker acknowledgement failed");
        }
    }
}

/// Runs a synchronous Updates adapter call outside any active Tokio runtime.
pub fn block_on_updates<T: Send>(
    future: impl Future<Output = Result<T, UpdatesStorageError>> + Send,
) -> Result<T, UpdatesStorageError> {
    let run = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| UpdatesStorageError::Unavailable(format!("build runtime: {error}")))?
            .block_on(future)
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|scope| {
            scope.spawn(run).join().map_err(|_| {
                UpdatesStorageError::Unavailable("Updates adapter worker panicked".into())
            })?
        })
    } else {
        run()
    }
}

/// Processes a batch and hands exhausted events to the caller's dead-letter sink.
pub fn process_batch(
    events: Vec<UpdatesEvent>,
    max_retries: usize,
    apply: impl FnMut(&UpdatesEvent) -> Result<(), String>,
    mut dead_letter: impl FnMut(DeadLetterRecord),
) {
    let _ = process_pending_batch(
        PendingUpdatesBatch::from_events(events),
        max_retries,
        apply,
        |record| {
            dead_letter(record);
            Ok(())
        },
    );
}

/// Runs the ordered batch and keeps only acknowledgements for resolved events.
pub fn process_pending_batch(
    batch: PendingUpdatesBatch,
    max_retries: usize,
    mut apply: impl FnMut(&UpdatesEvent) -> Result<(), String>,
    mut dead_letter: impl FnMut(DeadLetterRecord) -> Result<(), UpdatesStorageError>,
) -> ProcessedUpdatesBatch {
    let PendingUpdatesBatch {
        events,
        mut acknowledgements,
    } = batch;
    let count = events.len();
    visit_ordered_events(events, |index, event| {
        let Some(record) = retry_event(event, max_retries, &mut apply) else {
            return;
        };
        if let Err(error) = dead_letter(record) {
            tracing::error!(%error, "failed to persist Updates dead letter");
            if let Some(acknowledgement) = acknowledgements.get_mut(index) {
                acknowledgement.take();
            }
        }
    });
    ProcessedUpdatesBatch {
        count,
        acknowledgements,
    }
}

/// Dispatches controls in arrival order and groups writes by their partition and position.
fn visit_ordered_events(events: Vec<UpdatesEvent>, mut visit: impl FnMut(usize, UpdatesEvent)) {
    let mut pts = WritePartitions::new();
    let mut qts = WritePartitions::new();
    let mut channels = WritePartitions::new();

    for (index, event) in events.into_iter().enumerate() {
        match event {
            UpdatesEvent::WritePts(message) => pts
                .entry(UpdatePartitionKey::User {
                    app_id: message.app_id,
                    user_id: message.user_id,
                })
                .or_default()
                .push((index, message)),
            UpdatesEvent::WriteQts(message) => qts
                .entry(UpdatePartitionKey::Device {
                    app_id: message.app_id,
                    user_id: message.user_id,
                    device_id: message.device_id,
                })
                .or_default()
                .push((index, message)),
            UpdatesEvent::WriteChannel(message) => match message.channel_id {
                Some(channel_id) => channels
                    .entry(UpdatePartitionKey::Channel {
                        app_id: message.app_id,
                        channel_id,
                    })
                    .or_default()
                    .push((index, message)),
                None => visit(index, UpdatesEvent::WriteChannel(message)),
            },
            other => visit(index, other),
        }
    }

    visit_writes(
        pts,
        |message| message.pts,
        UpdatesEvent::WritePts,
        &mut visit,
    );
    visit_writes(
        qts,
        |message| message.qts,
        UpdatesEvent::WriteQts,
        &mut visit,
    );
    visit_writes(
        channels,
        |message| message.pts,
        UpdatesEvent::WriteChannel,
        &mut visit,
    );
}

/// Keeps equal positions in arrival order within each scoped write partition.
fn visit_writes(
    batches: WritePartitions,
    position: impl Fn(&UpdateMessage) -> i64,
    wrap: impl Fn(UpdateMessage) -> UpdatesEvent,
    visit: &mut impl FnMut(usize, UpdatesEvent),
) {
    for mut messages in batches.into_values() {
        messages.sort_by_key(|(_, message)| position(message));
        for (index, message) in messages {
            visit(index, wrap(message));
        }
    }
}

/// Stops retrying once a write may have advanced its watermark after claiming the event.
fn retry_event(
    event: UpdatesEvent,
    max_retries: usize,
    apply: &mut impl FnMut(&UpdatesEvent) -> Result<(), String>,
) -> Option<DeadLetterRecord> {
    let mut attempt = 0;
    let (reason, retry_count) = loop {
        let result = match &event {
            UpdatesEvent::WriteChannel(message) if message.channel_id.is_none() => {
                Err("CHANNEL_ID_REQUIRED".to_string())
            }
            _ => apply(&event),
        };
        let Err(reason) = result else { return None };
        if attempt == max_retries || reason.contains("claim_status=claimed") {
            break (reason, attempt);
        }
        attempt += 1;
    };
    tracing::debug!(retry_count, "Updates event moved to dead-letter sink");
    Some(DeadLetterRecord::pending(
        format!("dlq:{}", uuid::Uuid::new_v4()),
        event,
        retry_count,
        reason,
        now_unix_ts(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::UkUpdate;

    /// Identifies an update's original order and all three possible partition scopes.
    fn message(app_id: i64, user_id: i64, device_id: i64, position: i64) -> UpdateMessage {
        UpdateMessage::with_legacy_defaults(
            app_id,
            None,
            user_id,
            device_id,
            position,
            position,
            position,
            UkUpdate::default(),
        )
    }

    /// Control events keep their arrival order and each write partition keeps ascending positions.
    #[test]
    fn control_events_precede_ordered_app_scoped_writes() {
        let mut applied = Vec::new();
        let mut channel_high = message(1, 10, 11, 8);
        channel_high.channel_id = Some(12);
        let mut channel_low = channel_high.clone();
        channel_low.pts = 4;
        process_batch(
            vec![
                UpdatesEvent::WritePts(message(1, 10, 11, 9)),
                UpdatesEvent::WriteQts(message(1, 10, 11, 7)),
                UpdatesEvent::WriteChannel(channel_high),
                UpdatesEvent::DeviceOnline {
                    app_id: 1,
                    user_id: 10,
                    device_id: 11,
                },
                UpdatesEvent::WritePts(message(2, 10, 11, 6)),
                UpdatesEvent::WritePts(message(1, 10, 11, 3)),
                UpdatesEvent::WriteQts(message(1, 10, 11, 2)),
                UpdatesEvent::WriteChannel(channel_low),
                UpdatesEvent::DeviceOffline {
                    app_id: 1,
                    user_id: 10,
                    device_id: 11,
                },
            ],
            0,
            |event| {
                applied.push(match event {
                    UpdatesEvent::DeviceOnline { .. } => ("online", 1, 0),
                    UpdatesEvent::DeviceOffline { .. } => ("offline", 1, 0),
                    UpdatesEvent::WritePts(message) => ("pts", message.app_id, message.pts),
                    UpdatesEvent::WriteQts(message) => ("qts", message.app_id, message.qts),
                    UpdatesEvent::WriteChannel(message) => ("channel", message.app_id, message.pts),
                    other => panic!("unexpected event {other:?}"),
                });
                Ok(())
            },
            |record| panic!("unexpected dead letter {record:?}"),
        );
        assert_eq!(applied.len(), 9);
        assert_eq!(&applied[..2], &[("online", 1, 0), ("offline", 1, 0)]);
        assert!(matches!(
            &applied[2..5],
            [("pts", 1, 3), ("pts", 1, 9), ("pts", 2, 6)]
                | [("pts", 2, 6), ("pts", 1, 3), ("pts", 1, 9)]
        ));
        assert_eq!(
            &applied[5..],
            &[
                ("qts", 1, 2),
                ("qts", 1, 7),
                ("channel", 1, 4),
                ("channel", 1, 8)
            ]
        );
    }

    /// Exhausted and already claimed writes yield individual replayable records.
    #[test]
    fn retryable_writes_retry_but_claimed_and_invalid_writes_go_to_dead_letter() {
        let mut attempts = [0; 4];
        let mut dead_letters = Vec::new();
        process_batch(
            vec![
                UpdatesEvent::WriteChannel(message(1, 10, 11, 4)),
                UpdatesEvent::WritePts(message(1, 10, 11, 1)),
                UpdatesEvent::WritePts(message(1, 10, 11, 2)),
                UpdatesEvent::WritePts(message(1, 10, 11, 3)),
            ],
            2,
            |event| {
                let UpdatesEvent::WritePts(message) = event else {
                    panic!("a channel write without an ID must not reach storage");
                };
                let count = &mut attempts[message.pts as usize];
                *count += 1;
                match message.pts {
                    1 if *count == 2 => Ok(()),
                    3 => Err("claim_status=claimed write failed".to_string()),
                    _ => Err("transient write failed".to_string()),
                }
            },
            |record| dead_letters.push(record),
        );
        assert_eq!(attempts, [0, 2, 3, 1]);
        assert_eq!(dead_letters.len(), 3);
        assert_eq!(dead_letters[0].reason, "CHANNEL_ID_REQUIRED");
        assert_eq!(dead_letters[1].retry_count, 2);
        assert_eq!(dead_letters[2].retry_count, 0);
        let ids: std::collections::HashSet<_> = dead_letters
            .iter()
            .map(|record| uuid::Uuid::parse_str(record.id.strip_prefix("dlq:").unwrap()).unwrap())
            .collect();
        assert_eq!(ids.len(), dead_letters.len());
    }

    /// Reordering a write cannot acknowledge the delivery whose dead-letter save failed.
    #[tokio::test]
    async fn should_acknowledge_only_settled_deliveries_when_writes_are_reordered() {
        // given
        let acknowledgements = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut batch = PendingUpdatesBatch::default();
        for pts in [9, 2, 4] {
            let receipts = acknowledgements.clone();
            batch.push_delivery(
                UpdatesEvent::WritePts(message(1, 10, 11, pts)),
                Box::pin(async move {
                    receipts.lock().unwrap().push(pts);
                    Ok(())
                }),
            );
        }
        let mut visit_order = Vec::new();

        // when
        let processed = process_pending_batch(
            batch,
            0,
            |event| {
                let UpdatesEvent::WritePts(message) = event else {
                    panic!("expected a PTS write")
                };
                visit_order.push(message.pts);
                match message.pts {
                    9 => Ok(()),
                    pts => Err(format!("write failed at {pts}")),
                }
            },
            |record| {
                if record.reason == "write failed at 2" {
                    return Err(UpdatesStorageError::Unavailable("fixture outage".into()));
                }
                Ok(())
            },
        );
        assert!(acknowledgements.lock().unwrap().is_empty());
        let count = processed.acknowledge().await;

        // then
        assert_eq!(count, 3);
        assert_eq!(visit_order, [2, 4, 9]);
        assert_eq!(*acknowledgements.lock().unwrap(), [9, 4]);
    }
}
