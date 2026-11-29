//! Basu 事件总线（单机/单进程实现）。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use crate::updates::traits::event_bus::{UpdatesEventConsumer, UpdatesEventProducer};
use crate::updates::types::{UpdatesEvent, UpdatesStorageError};

/// Basu 事件总线占位类型（用于配置选型标记）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BasuEventBus;

/// Basu 的内存实现（单进程开发与单测使用）。
#[derive(Debug, Default, Clone)]
pub struct InMemoryBasuEventBus {
    queue: Arc<Mutex<VecDeque<UpdatesEvent>>>,
}

impl InMemoryBasuEventBus {
    pub fn new() -> Self {
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    pub fn pending_len(&self) -> usize {
        self.queue.lock().expect("queue lock poisoned").len()
    }
}

impl UpdatesEventProducer for InMemoryBasuEventBus {
    fn publish(&self, event: UpdatesEvent) -> Result<(), UpdatesStorageError> {
        self.queue
            .lock()
            .map_err(|_| UpdatesStorageError::Unavailable("queue lock poisoned".to_string()))?
            .push_back(event);
        Ok(())
    }
}

impl UpdatesEventConsumer for InMemoryBasuEventBus {
    fn poll_batch(&self, limit: usize) -> Result<Vec<UpdatesEvent>, UpdatesStorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut queue = self
            .queue
            .lock()
            .map_err(|_| UpdatesStorageError::Unavailable("queue lock poisoned".to_string()))?;
        let take = limit.min(queue.len());
        Ok((0..take).filter_map(|_| queue.pop_front()).collect())
    }

    fn pending_events_len(&self) -> Option<usize> {
        Some(InMemoryBasuEventBus::pending_len(self))
    }
}

impl UpdatesEventProducer for Arc<InMemoryBasuEventBus> {
    fn publish(&self, event: UpdatesEvent) -> Result<(), UpdatesStorageError> {
        self.as_ref().publish(event)
    }
}

impl UpdatesEventConsumer for Arc<InMemoryBasuEventBus> {
    fn poll_batch(&self, limit: usize) -> Result<Vec<UpdatesEvent>, UpdatesStorageError> {
        self.as_ref().poll_batch(limit)
    }

    fn pending_events_len(&self) -> Option<usize> {
        Some(self.as_ref().pending_len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::types::{PushNotification, PushType, UpdatesEvent};

    #[test]
    fn basu_memory_bus_publish_and_poll_batch() {
        let bus = InMemoryBasuEventBus::new();
        let event = UpdatesEvent::PushNotification(PushNotification {
            app_id: 1,
            user_id: 2,
            device_ids: vec![3],
            push_type: PushType::Realtime,
            update_message: None,
            seq: None,
        });
        bus.publish(event.clone()).expect("publish should succeed");
        assert_eq!(bus.pending_len(), 1);

        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::PushNotification(n) => {
                assert_eq!(n.app_id, 1);
                assert_eq!(n.user_id, 2);
                assert_eq!(n.device_ids, vec![3]);
                assert_eq!(n.push_type, PushType::Realtime);
            }
            other => panic!("unexpected event: {:?}", other),
        }
        assert_eq!(bus.pending_len(), 0);
    }

    #[test]
    fn basu_memory_bus_poll_limit_is_respected() {
        let bus = InMemoryBasuEventBus::new();
        for idx in 0..3 {
            bus.publish(UpdatesEvent::DeviceOnline {
                app_id: 1,
                user_id: idx,
                device_id: idx,
            })
            .expect("publish should succeed");
        }
        let batch = bus.poll_batch(2).unwrap();
        assert_eq!(batch.len(), 2);
        assert_eq!(bus.pending_len(), 1);
    }
}
