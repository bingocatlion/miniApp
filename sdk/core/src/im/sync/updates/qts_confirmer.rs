//! QTS 批量确认器（§2.5）

use crate::errors::SdkError;
use crate::group_channel_session::SessionRpcTransport;
use im_protocol::protocol::{ApiMethodId, MessagesReceivedQueueRequest};
use prost::Message;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::Arc;
use tracing::{debug, warn};

/// QTS 批量确认器
///
/// 累积 QTS 消息，达到 batch_size 或 interval 时发送 messages.receivedQueue 确认。
pub struct QtsConfirmer {
    rpc: Arc<dyn SessionRpcTransport>,
    batch_size: usize,
    interval_secs: u64,
    max_qts: Arc<AtomicI32>,
    pending_count: Arc<AtomicUsize>,
}

impl QtsConfirmer {
    async fn flush_internal(
        rpc: Arc<dyn SessionRpcTransport>,
        max_qts: Arc<AtomicI32>,
        pending_count: Arc<AtomicUsize>,
    ) -> std::result::Result<(), SdkError> {
        let pending_snapshot = pending_count.load(Ordering::Acquire);
        if pending_snapshot == 0 {
            return Ok(());
        }

        let max_qts_snapshot = max_qts.load(Ordering::Acquire);
        if max_qts_snapshot <= 0 {
            return Ok(());
        }

        let payload = MessagesReceivedQueueRequest {
            max_qts: max_qts_snapshot,
        }
        .encode_to_vec();

        rpc.call_with_response(ApiMethodId::ApiMessagesReceivedqueue as i32, payload)
            .await?;

        let _ = pending_count.fetch_update(Ordering::AcqRel, Ordering::Acquire, |curr| {
            Some(curr.saturating_sub(pending_snapshot))
        });
        let _ = max_qts.compare_exchange(max_qts_snapshot, 0, Ordering::AcqRel, Ordering::Acquire);

        debug!(
            max_qts = max_qts_snapshot,
            pending = pending_snapshot,
            "flushed qts received queue confirmation"
        );
        Ok(())
    }

    fn spawn_flush_task(
        rpc: Arc<dyn SessionRpcTransport>,
        max_qts: Arc<AtomicI32>,
        pending_count: Arc<AtomicUsize>,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            if let Err(err) =
                futures::executor::block_on(Self::flush_internal(rpc, max_qts, pending_count))
            {
                warn!(error = %err, "qts flush task failed");
            }
        });

        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            if let Err(err) = Self::flush_internal(rpc, max_qts, pending_count).await {
                warn!(error = %err, "qts flush task failed");
            }
        });
    }

    pub fn new(rpc: Arc<dyn SessionRpcTransport>, batch_size: usize, interval_secs: u64) -> Self {
        Self {
            rpc,
            batch_size: batch_size.max(1),
            interval_secs: interval_secs.max(1),
            max_qts: Arc::new(AtomicI32::new(0)),
            pending_count: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// 累积一条 QTS 消息
    pub fn accumulate(&self, qts: i32) {
        if qts <= 0 {
            debug!(qts, "ignored non-positive qts");
            return;
        }

        self.max_qts.fetch_max(qts, Ordering::AcqRel);
        let pending = self.pending_count.fetch_add(1, Ordering::AcqRel) + 1;
        debug!(qts, pending, "accumulated qts confirmation item");

        if pending >= self.batch_size {
            debug!(
                pending,
                batch_size = self.batch_size,
                "qts pending reached batch size, trigger async flush"
            );
            Self::spawn_flush_task(
                self.rpc.clone(),
                self.max_qts.clone(),
                self.pending_count.clone(),
            );
        }
    }

    /// 立即发送确认
    pub async fn flush(&self) -> std::result::Result<(), SdkError> {
        Self::flush_internal(
            self.rpc.clone(),
            self.max_qts.clone(),
            self.pending_count.clone(),
        )
        .await
    }

    /// 启动后台定时 flush（native: tokio, WASM: gloo-timers）
    pub fn start_timer(&self) {
        let interval_secs = self.interval_secs.max(1);
        let rpc = self.rpc.clone();
        let max_qts = self.max_qts.clone();
        let pending_count = self.pending_count.clone();

        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            let interval = std::time::Duration::from_secs(interval_secs);
            loop {
                std::thread::sleep(interval);
                if let Err(err) = futures::executor::block_on(QtsConfirmer::flush_internal(
                    rpc.clone(),
                    max_qts.clone(),
                    pending_count.clone(),
                )) {
                    warn!(error = %err, "periodic qts flush failed");
                }
            }
        });

        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            loop {
                gloo_timers::future::TimeoutFuture::new((interval_secs * 1000) as u32).await;
                if let Err(err) = QtsConfirmer::flush_internal(
                    rpc.clone(),
                    max_qts.clone(),
                    pending_count.clone(),
                )
                .await
                {
                    warn!(error = %err, "periodic qts flush failed");
                }
            }
        });

        debug!(interval_secs, "started qts periodic flush timer");
    }
}

#[cfg(test)]
mod tests {
    use super::QtsConfirmer;
    use crate::errors::SdkError;
    use crate::group_channel_session::SessionRpcTransport;
    use async_trait::async_trait;
    use im_protocol::protocol::{ApiMethodId, MessagesReceivedQueueRequest};
    use prost::Message;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MockRpc {
        calls: Mutex<Vec<(i32, Vec<u8>)>>,
        fail: Mutex<bool>,
    }

    impl MockRpc {
        fn call_count(&self) -> usize {
            self.calls.lock().expect("calls lock").len()
        }

        fn decode_last_request(&self) -> MessagesReceivedQueueRequest {
            let calls = self.calls.lock().expect("calls lock");
            let payload = calls.last().expect("at least one rpc call").1.clone();
            MessagesReceivedQueueRequest::decode(payload.as_slice()).expect("decode request")
        }

        fn set_fail(&self, fail: bool) {
            *self.fail.lock().expect("fail lock") = fail;
        }
    }

    #[async_trait(?Send)]
    impl SessionRpcTransport for MockRpc {
        async fn call(&self, _method_id: i32, _payload: Vec<u8>) -> crate::errors::Result<i64> {
            Ok(1)
        }

        async fn call_with_response(
            &self,
            method_id: i32,
            payload: Vec<u8>,
        ) -> crate::errors::Result<Vec<u8>> {
            self.calls
                .lock()
                .expect("calls lock")
                .push((method_id, payload));
            if *self.fail.lock().expect("fail lock") {
                return Err(SdkError::network("mock rpc failure"));
            }
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn flush_sends_max_qts_and_resets_pending() {
        let rpc = Arc::new(MockRpc::default());
        let confirmer = QtsConfirmer::new(rpc.clone(), 10, 5);

        confirmer.accumulate(2);
        confirmer.accumulate(7);
        confirmer.accumulate(5);
        confirmer.flush().await.expect("flush should succeed");

        assert_eq!(rpc.call_count(), 1);
        let request = rpc.decode_last_request();
        assert_eq!(request.max_qts, 7);

        confirmer.flush().await.expect("second flush should no-op");
        assert_eq!(rpc.call_count(), 1);
    }

    #[tokio::test]
    async fn accumulate_ignores_non_positive_qts() {
        let rpc = Arc::new(MockRpc::default());
        let confirmer = QtsConfirmer::new(rpc.clone(), 10, 5);

        confirmer.accumulate(0);
        confirmer.accumulate(-5);
        confirmer.flush().await.expect("flush should no-op");

        assert_eq!(rpc.call_count(), 0);
    }

    #[tokio::test]
    async fn flush_failure_keeps_pending_for_retry() {
        let rpc = Arc::new(MockRpc::default());
        let confirmer = QtsConfirmer::new(rpc.clone(), 10, 5);

        confirmer.accumulate(11);
        rpc.set_fail(true);
        let err = confirmer.flush().await.expect_err("flush should fail");
        assert!(matches!(err, SdkError::Network(_)));
        assert_eq!(rpc.call_count(), 1);

        rpc.set_fail(false);
        confirmer.flush().await.expect("retry flush should succeed");
        assert_eq!(rpc.call_count(), 2);
        let request = rpc.decode_last_request();
        assert_eq!(request.max_qts, 11);
    }

    #[tokio::test]
    async fn accumulate_batch_threshold_triggers_async_flush() {
        let rpc = Arc::new(MockRpc::default());
        let confirmer = QtsConfirmer::new(rpc.clone(), 2, 30);

        confirmer.accumulate(3);
        confirmer.accumulate(6);
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;

        assert!(rpc.call_count() >= 1);
        let request = rpc.decode_last_request();
        assert_eq!(request.max_qts, 6);
        assert_eq!(
            rpc.calls.lock().expect("calls lock")[0].0,
            ApiMethodId::ApiMessagesReceivedqueue as i32
        );
    }
}
