//! Polling and settlement for transport-independent Updates consumers.

use std::{future::Future, time::Duration};

use super::batch::{PendingUpdatesBatch, ProcessedUpdatesBatch};
use crate::updates::config::UpdatesConfig;
use crate::updates::traits::event_bus::UpdatesEventConsumer;
use crate::updates::types::UpdatesStorageError;
use crate::PeriodicTask;

/// Polls synchronously, processes one batch, and observes backlog after settling receipts.
pub fn consume_once(
    source: &dyn UpdatesEventConsumer,
    limit: usize,
    apply: impl FnOnce(PendingUpdatesBatch) -> ProcessedUpdatesBatch,
    observe_backlog: Option<impl FnOnce(usize)>,
) -> usize {
    let batch = received_batch(source.poll_pending_batch(limit));
    let count = apply(batch).acknowledge_blocking();
    report_backlog(source, observe_backlog);
    count
}

/// Polls asynchronously, processes one batch, and settles its receipts before observing backlog.
pub async fn consume_once_async(
    source: &dyn UpdatesEventConsumer,
    limit: usize,
    apply: impl FnOnce(PendingUpdatesBatch) -> ProcessedUpdatesBatch,
    observe_backlog: Option<impl FnOnce(usize)>,
) -> usize {
    let batch = received_batch(source.poll_pending_batch_async(limit).await);
    let count = apply(batch).acknowledge().await;
    report_backlog(source, observe_backlog);
    count
}

/// Schedules serial consumption and gives the host an explicit shutdown handle.
pub fn spawn_updates_consumer<F: Future<Output = usize> + Send>(
    config: &UpdatesConfig,
    mut consume: impl FnMut(usize) -> F + Send + 'static,
) -> PeriodicTask {
    let limit = config.consumer_batch_size;
    let interval = Duration::from_millis(config.consumer_poll_interval_ms);
    PeriodicTask::spawn("updates-consumer", interval, move || {
        let batch = consume(limit);
        async move {
            let processed = batch.await;
            if processed > 0 {
                tracing::debug!(processed, "Event bus consumer processed batch");
            }
        }
    })
}

/// Reports a polling error and leaves the next batch eligible for another poll.
fn received_batch(result: Result<PendingUpdatesBatch, UpdatesStorageError>) -> PendingUpdatesBatch {
    match result {
        Ok(batch) => batch,
        Err(error) => {
            tracing::warn!(%error, "Updates event polling failed");
            PendingUpdatesBatch::default()
        }
    }
}

/// Samples the source's queue depth after all eligible acknowledgements have completed.
fn report_backlog(source: &dyn UpdatesEventConsumer, observe: Option<impl FnOnce(usize)>) {
    if let (Some(observe), Some(depth)) = (observe, source.pending_events_len()) {
        observe(depth);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;

    use super::*;
    use crate::updates::event_bus::batch::process_pending_batch;
    use crate::updates::types::UpdatesEvent;

    struct BrokerFixture {
        steps: Arc<Mutex<Vec<&'static str>>>,
    }

    #[async_trait]
    impl UpdatesEventConsumer for BrokerFixture {
        /// The raw poll would lose this source's deferred receipt.
        fn poll_batch(&self, _limit: usize) -> Result<Vec<UpdatesEvent>, UpdatesStorageError> {
            panic!("unexpected raw poll")
        }

        /// Returns one decoded event whose acknowledgement records when it was sent.
        async fn poll_pending_batch_async(
            &self,
            limit: usize,
        ) -> Result<PendingUpdatesBatch, UpdatesStorageError> {
            assert_eq!(limit, 2);
            self.steps.lock().unwrap().push("poll");
            let mut pending = PendingUpdatesBatch::default();
            let steps = Arc::clone(&self.steps);
            pending.push_delivery(
                UpdatesEvent::DeviceOnline {
                    app_id: 9,
                    user_id: 42,
                    device_id: 3,
                },
                Box::pin(async move {
                    steps.lock().unwrap().push("ack");
                    Ok(())
                }),
            );
            Ok(pending)
        }

        /// Reports the remaining queue depth after settlement.
        fn pending_events_len(&self) -> Option<usize> {
            self.steps.lock().unwrap().push("backlog");
            Some(4)
        }
    }

    /// Shared consumption delivers through the application before settling the broker receipt.
    #[tokio::test]
    async fn should_observe_backlog_after_applying_and_acknowledging_the_batch() {
        // given
        let source = BrokerFixture {
            steps: Arc::new(Mutex::new(Vec::new())),
        };

        // when
        let count = consume_once_async(
            &source,
            2,
            |pending| {
                process_pending_batch(
                    pending,
                    0,
                    |event| {
                        assert!(matches!(
                            event,
                            UpdatesEvent::DeviceOnline {
                                app_id: 9,
                                user_id: 42,
                                device_id: 3
                            }
                        ));
                        source.steps.lock().unwrap().push("apply");
                        Ok(())
                    },
                    |_| panic!("unexpected dead letter"),
                )
            },
            Some(|depth| {
                assert_eq!(depth, 4);
                source.steps.lock().unwrap().push("observe");
            }),
        )
        .await;

        // then
        assert_eq!(count, 1);
        assert_eq!(
            *source.steps.lock().unwrap(),
            ["poll", "apply", "ack", "backlog", "observe"]
        );
    }

    /// Closing the consumer waits for the active batch and prevents another poll.
    #[tokio::test(start_paused = true)]
    async fn should_wait_for_the_active_batch_when_stopping_the_updates_consumer() {
        // given
        let config = UpdatesConfig {
            consumer_batch_size: 3,
            consumer_poll_interval_ms: 10,
            ..UpdatesConfig::default()
        };
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, permit) = tokio::sync::oneshot::channel();
        let mut first_tick = Some((entered, permit));
        let polls = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&polls);
        let task = spawn_updates_consumer(&config, move |limit| {
            assert_eq!(limit, 3);
            count.fetch_add(1, Ordering::SeqCst);
            let (entered, permit) = first_tick.take().expect("a second poll began");
            async move {
                entered.send(()).unwrap();
                permit.await.unwrap();
                1
            }
        });
        tokio::time::timeout(std::time::Duration::from_secs(1), started)
            .await
            .expect("the first poll starts immediately")
            .unwrap();

        // when
        let shutdown = task.shutdown();
        tokio::pin!(shutdown);
        tokio::select! {
            biased;
            _ = &mut shutdown => panic!("the active batch has not settled"),
            _ = tokio::task::yield_now() => {},
        }
        tokio::time::advance(std::time::Duration::from_millis(30)).await;
        release.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(1), shutdown)
            .await
            .expect("shutdown finishes after settlement");

        // then
        assert_eq!(polls.load(Ordering::SeqCst), 1);
    }
}
