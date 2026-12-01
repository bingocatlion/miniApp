//! 事件总线抽象。

use std::sync::Arc;

use async_trait::async_trait;

use crate::updates::event_bus::batch::PendingUpdatesBatch;
use crate::updates::types::{UpdatesEvent, UpdatesStorageError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MqObservabilityLabels {
    pub topic: String,
    pub consumer_group: String,
    pub backend: &'static str,
}

/// 更新事件生产者。
pub trait UpdatesEventProducer: Send + Sync {
    fn publish(&self, event: UpdatesEvent) -> Result<(), UpdatesStorageError>;
}

/// 更新事件消费者。
#[async_trait]
pub trait UpdatesEventConsumer: Send + Sync {
    fn poll_batch(&self, limit: usize) -> Result<Vec<UpdatesEvent>, UpdatesStorageError>;

    /// Polls for application, retaining any acknowledgement supported by the source.
    fn poll_pending_batch(&self, limit: usize) -> Result<PendingUpdatesBatch, UpdatesStorageError> {
        self.poll_batch(limit).map(PendingUpdatesBatch::from_events)
    }

    fn pending_events_len(&self) -> Option<usize> {
        None
    }

    fn mq_observability_labels(&self) -> Option<MqObservabilityLabels> {
        None
    }

    async fn poll_batch_async(
        &self,
        limit: usize,
    ) -> Result<Vec<UpdatesEvent>, UpdatesStorageError> {
        self.poll_batch(limit)
    }

    /// Async polling for the application path. In-memory sources have no receipt.
    async fn poll_pending_batch_async(
        &self,
        limit: usize,
    ) -> Result<PendingUpdatesBatch, UpdatesStorageError> {
        self.poll_batch_async(limit)
            .await
            .map(PendingUpdatesBatch::from_events)
    }
}

impl UpdatesEventProducer for Arc<dyn UpdatesEventProducer> {
    fn publish(&self, event: UpdatesEvent) -> Result<(), UpdatesStorageError> {
        self.as_ref().publish(event)
    }
}

#[async_trait]
impl UpdatesEventConsumer for Arc<dyn UpdatesEventConsumer> {
    fn poll_batch(&self, limit: usize) -> Result<Vec<UpdatesEvent>, UpdatesStorageError> {
        self.as_ref().poll_batch(limit)
    }

    /// Preserves deferred acknowledgements when a host uses an erased consumer.
    fn poll_pending_batch(&self, limit: usize) -> Result<PendingUpdatesBatch, UpdatesStorageError> {
        self.as_ref().poll_pending_batch(limit)
    }

    fn pending_events_len(&self) -> Option<usize> {
        self.as_ref().pending_events_len()
    }

    fn mq_observability_labels(&self) -> Option<MqObservabilityLabels> {
        self.as_ref().mq_observability_labels()
    }

    async fn poll_batch_async(
        &self,
        limit: usize,
    ) -> Result<Vec<UpdatesEvent>, UpdatesStorageError> {
        self.as_ref().poll_batch_async(limit).await
    }

    /// Preserves the asynchronous deferred acknowledgement path on trait objects.
    async fn poll_pending_batch_async(
        &self,
        limit: usize,
    ) -> Result<PendingUpdatesBatch, UpdatesStorageError> {
        self.as_ref().poll_pending_batch_async(limit).await
    }
}
