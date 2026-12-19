//! 待处理更新等待队列（§2.2.5）
//!
//! 空洞检测期间暂存乱序到达的更新，超时后触发 getDifference。

use super::types::{PendingUpdate, PendingUpdateType};
use tracing::{debug, warn};

/// 待处理更新队列（4 个独立队列）
pub struct PendingUpdateQueue {
    max_pending_updates: usize,
    pub pts_queue: Vec<PendingUpdate>,
    pub qts_queue: Vec<PendingUpdate>,
    pub seq_queue: Vec<PendingUpdate>,
    pub channel_queues: std::collections::HashMap<i64, Vec<PendingUpdate>>,
}

impl Default for PendingUpdateQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl PendingUpdateQueue {
    pub fn new() -> Self {
        Self::with_limit(usize::MAX)
    }

    pub fn with_limit(max_pending_updates: usize) -> Self {
        Self {
            max_pending_updates,
            pts_queue: Vec::new(),
            qts_queue: Vec::new(),
            seq_queue: Vec::new(),
            channel_queues: std::collections::HashMap::new(),
        }
    }

    /// 入队
    pub fn enqueue(&mut self, update: PendingUpdate) -> bool {
        if self.max_pending_updates == 0 {
            warn!("drop pending update because max_pending_updates=0");
            return false;
        }

        while self.total_len() >= self.max_pending_updates {
            if !self.evict_oldest() {
                break;
            }
        }

        match update.update_type {
            PendingUpdateType::Pts => {
                self.pts_queue.push(update);
                debug!(
                    queue = "pts",
                    len = self.pts_queue.len(),
                    "pending update enqueued"
                );
            }
            PendingUpdateType::Qts => {
                self.qts_queue.push(update);
                debug!(
                    queue = "qts",
                    len = self.qts_queue.len(),
                    "pending update enqueued"
                );
            }
            PendingUpdateType::Seq => {
                self.seq_queue.push(update);
                debug!(
                    queue = "seq",
                    len = self.seq_queue.len(),
                    "pending update enqueued"
                );
            }
            PendingUpdateType::ChannelPts => {
                let channel_id = update.channel_id.unwrap_or_default();
                if channel_id <= 0 {
                    warn!(channel_id, "channel pts update without valid channel id");
                }
                let queue = self.channel_queues.entry(channel_id).or_default();
                queue.push(update);
                debug!(
                    queue = "channel_pts",
                    channel_id,
                    len = queue.len(),
                    "pending update enqueued"
                );
            }
        }
        true
    }

    /// 尝试处理队列（排序 → 验证 → 处理/保留/丢弃）
    pub fn process_queue(
        &mut self,
        queue_type: PendingUpdateType,
        current_seq: i64,
    ) -> Vec<PendingUpdate> {
        let now = now_seconds();
        match queue_type {
            PendingUpdateType::Pts => {
                process_single_queue(&mut self.pts_queue, current_seq, now, "pts")
            }
            PendingUpdateType::Qts => {
                process_single_queue(&mut self.qts_queue, current_seq, now, "qts")
            }
            PendingUpdateType::Seq => {
                process_single_queue(&mut self.seq_queue, current_seq, now, "seq")
            }
            PendingUpdateType::ChannelPts => {
                let mut ready = Vec::new();
                let channel_ids: Vec<i64> = self.channel_queues.keys().copied().collect();
                for channel_id in channel_ids {
                    if let Some(queue) = self.channel_queues.get_mut(&channel_id) {
                        let mut channel_ready =
                            process_single_queue(queue, current_seq, now, "channel_pts");
                        ready.append(&mut channel_ready);
                    }
                    let should_remove = self
                        .channel_queues
                        .get(&channel_id)
                        .map(|queue| queue.is_empty())
                        .unwrap_or(false);
                    if should_remove {
                        self.channel_queues.remove(&channel_id);
                    }
                }
                ready.sort_by_key(|update| update.sequence_value);
                ready
            }
        }
    }

    /// 清空指定类型的队列
    pub fn clear(&mut self, queue_type: PendingUpdateType) {
        match queue_type {
            PendingUpdateType::Pts => self.pts_queue.clear(),
            PendingUpdateType::Qts => self.qts_queue.clear(),
            PendingUpdateType::Seq => self.seq_queue.clear(),
            PendingUpdateType::ChannelPts => self.channel_queues.clear(),
        }
    }

    /// 是否有待处理更新
    pub fn has_pending(&self) -> bool {
        !self.pts_queue.is_empty()
            || !self.qts_queue.is_empty()
            || !self.seq_queue.is_empty()
            || !self.channel_queues.is_empty()
    }

    fn total_len(&self) -> usize {
        self.pts_queue.len()
            + self.qts_queue.len()
            + self.seq_queue.len()
            + self
                .channel_queues
                .values()
                .map(std::vec::Vec::len)
                .sum::<usize>()
    }

    fn evict_oldest(&mut self) -> bool {
        #[derive(Clone, Copy)]
        enum QueueSlot {
            Pts(usize),
            Qts(usize),
            Seq(usize),
            Channel { channel_id: i64, index: usize },
        }

        let mut oldest: Option<(i64, QueueSlot)> = None;

        let mut consider = |received_at: i64, slot: QueueSlot| match oldest {
            Some((oldest_ts, _)) if received_at >= oldest_ts => {}
            _ => oldest = Some((received_at, slot)),
        };

        for (index, item) in self.pts_queue.iter().enumerate() {
            consider(item.received_at, QueueSlot::Pts(index));
        }
        for (index, item) in self.qts_queue.iter().enumerate() {
            consider(item.received_at, QueueSlot::Qts(index));
        }
        for (index, item) in self.seq_queue.iter().enumerate() {
            consider(item.received_at, QueueSlot::Seq(index));
        }
        for (channel_id, queue) in &self.channel_queues {
            for (index, item) in queue.iter().enumerate() {
                consider(
                    item.received_at,
                    QueueSlot::Channel {
                        channel_id: *channel_id,
                        index,
                    },
                );
            }
        }

        let Some((received_at, slot)) = oldest else {
            return false;
        };

        match slot {
            QueueSlot::Pts(index) => {
                let _ = self.pts_queue.remove(index);
            }
            QueueSlot::Qts(index) => {
                let _ = self.qts_queue.remove(index);
            }
            QueueSlot::Seq(index) => {
                let _ = self.seq_queue.remove(index);
            }
            QueueSlot::Channel { channel_id, index } => {
                if let Some(queue) = self.channel_queues.get_mut(&channel_id) {
                    let _ = queue.remove(index);
                }
                let empty = self
                    .channel_queues
                    .get(&channel_id)
                    .map(|queue| queue.is_empty())
                    .unwrap_or(false);
                if empty {
                    self.channel_queues.remove(&channel_id);
                }
            }
        }

        warn!(
            max_pending_updates = self.max_pending_updates,
            dropped_received_at = received_at,
            "pending queue reached capacity, dropped oldest update"
        );
        true
    }
}

fn now_seconds() -> i64 {
    (crate::utils::current_timestamp_ms() / 1000) as i64
}

fn process_single_queue(
    queue: &mut Vec<PendingUpdate>,
    current_seq: i64,
    now: i64,
    queue_name: &str,
) -> Vec<PendingUpdate> {
    if queue.is_empty() {
        return Vec::new();
    }

    queue.sort_by(|left, right| {
        left.sequence_value
            .cmp(&right.sequence_value)
            .then_with(|| left.received_at.cmp(&right.received_at))
    });

    let mut ready = Vec::new();
    let mut retained = Vec::new();

    for update in queue.drain(..) {
        if update.expires_at <= now {
            warn!(
                queue = queue_name,
                sequence_value = update.sequence_value,
                expires_at = update.expires_at,
                "drop expired pending update"
            );
            continue;
        }

        if update.sequence_value <= current_seq {
            ready.push(update);
        } else {
            retained.push(update);
        }
    }

    let ready_len = ready.len();
    let retained_len = retained.len();
    *queue = retained;

    debug!(
        queue = queue_name,
        current_seq,
        ready = ready_len,
        retained = retained_len,
        "pending queue processed"
    );

    ready
}

#[cfg(test)]
mod tests {
    use super::PendingUpdateQueue;
    use crate::updates::types::{PendingUpdate, PendingUpdateType};

    fn update(
        update_type: PendingUpdateType,
        sequence_value: i64,
        channel_id: Option<i64>,
        expires_offset_secs: i64,
    ) -> PendingUpdate {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time")
            .as_secs() as i64;
        PendingUpdate {
            update_type,
            sequence_value,
            pts_count: 1,
            channel_id,
            raw_data: vec![sequence_value as u8],
            received_at: now.saturating_add(sequence_value),
            expires_at: now + expires_offset_secs,
        }
    }

    #[test]
    fn enqueue_routes_updates_to_correct_queue() {
        let mut queue = PendingUpdateQueue::new();
        let _ = queue.enqueue(update(PendingUpdateType::Pts, 1, None, 30));
        let _ = queue.enqueue(update(PendingUpdateType::Qts, 2, None, 30));
        let _ = queue.enqueue(update(PendingUpdateType::Seq, 3, None, 30));
        let _ = queue.enqueue(update(PendingUpdateType::ChannelPts, 4, Some(100), 30));

        assert_eq!(queue.pts_queue.len(), 1);
        assert_eq!(queue.qts_queue.len(), 1);
        assert_eq!(queue.seq_queue.len(), 1);
        assert_eq!(
            queue
                .channel_queues
                .get(&100)
                .expect("channel queue exists")
                .len(),
            1
        );
    }

    #[test]
    fn process_queue_returns_applicable_and_retains_future_updates() {
        let mut queue = PendingUpdateQueue::new();
        let _ = queue.enqueue(update(PendingUpdateType::Pts, 10, None, 30));
        let _ = queue.enqueue(update(PendingUpdateType::Pts, 8, None, 30));
        let _ = queue.enqueue(update(PendingUpdateType::Pts, 12, None, 30));

        let ready = queue.process_queue(PendingUpdateType::Pts, 10);
        let ready_seq: Vec<i64> = ready.iter().map(|item| item.sequence_value).collect();
        assert_eq!(ready_seq, vec![8, 10]);
        assert_eq!(queue.pts_queue.len(), 1);
        assert_eq!(queue.pts_queue[0].sequence_value, 12);
    }

    #[test]
    fn process_queue_drops_expired_updates() {
        let mut queue = PendingUpdateQueue::new();
        let _ = queue.enqueue(update(PendingUpdateType::Qts, 1, None, -1));
        let _ = queue.enqueue(update(PendingUpdateType::Qts, 2, None, 30));

        let ready = queue.process_queue(PendingUpdateType::Qts, 10);
        let ready_seq: Vec<i64> = ready.iter().map(|item| item.sequence_value).collect();
        assert_eq!(ready_seq, vec![2]);
        assert!(queue.qts_queue.is_empty());
    }

    #[test]
    fn process_channel_queue_merges_all_channels_and_cleans_empty_entries() {
        let mut queue = PendingUpdateQueue::new();
        let _ = queue.enqueue(update(PendingUpdateType::ChannelPts, 2, Some(10), 30));
        let _ = queue.enqueue(update(PendingUpdateType::ChannelPts, 1, Some(20), 30));
        let _ = queue.enqueue(update(PendingUpdateType::ChannelPts, 5, Some(10), 30));

        let ready = queue.process_queue(PendingUpdateType::ChannelPts, 3);
        let ready_seq: Vec<i64> = ready.iter().map(|item| item.sequence_value).collect();
        assert_eq!(ready_seq, vec![1, 2]);

        // channel 20 已清空并自动移除；channel 10 仍保留 sequence=5 的未来更新
        assert!(!queue.channel_queues.contains_key(&20));
        assert_eq!(
            queue
                .channel_queues
                .get(&10)
                .expect("channel 10 should still exist")
                .len(),
            1
        );
        assert!(queue.has_pending());
    }

    #[test]
    fn clear_removes_selected_queue_type() {
        let mut queue = PendingUpdateQueue::new();
        let _ = queue.enqueue(update(PendingUpdateType::Pts, 1, None, 30));
        let _ = queue.enqueue(update(PendingUpdateType::Qts, 1, None, 30));
        let _ = queue.enqueue(update(PendingUpdateType::Seq, 1, None, 30));
        let _ = queue.enqueue(update(PendingUpdateType::ChannelPts, 1, Some(1), 30));

        queue.clear(PendingUpdateType::Pts);
        assert!(queue.pts_queue.is_empty());
        assert!(!queue.qts_queue.is_empty());

        queue.clear(PendingUpdateType::ChannelPts);
        assert!(queue.channel_queues.is_empty());
    }

    #[test]
    fn enqueue_enforces_max_pending_updates_limit() {
        let mut queue = PendingUpdateQueue::with_limit(2);
        assert!(queue.enqueue(update(PendingUpdateType::Pts, 1, None, 30)));
        assert!(queue.enqueue(update(PendingUpdateType::Qts, 2, None, 30)));
        assert!(queue.enqueue(update(PendingUpdateType::Seq, 3, None, 30)));

        assert_eq!(queue.total_len(), 2);
        assert!(queue.pts_queue.is_empty());
        assert_eq!(queue.qts_queue.len(), 1);
        assert_eq!(queue.seq_queue.len(), 1);
    }
}
