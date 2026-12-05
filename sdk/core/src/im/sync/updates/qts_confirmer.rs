//! QTS 批量确认器（§2.5）

use crate::errors::SdkError;
use crate::group_channel_session::SessionRpcTransport;
use im_protocol::protocol::{ApiMethodId, MessagesReceivedQueueRequest};
use prost::Message;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
#[cfg(not(target_arch = "wasm32"))]
use tokio_util::task::LocalPoolHandle;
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
    timer_started: AtomicBool,
    stop: CancellationToken,
    #[cfg(not(target_arch = "wasm32"))]
    executor: std::sync::OnceLock<LocalPoolHandle>,
}

impl QtsConfirmer {
    /// Sends the current watermark and retains the batch when the RPC fails.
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

    /// Schedules local QTS work and cancels it when its confirmer is dropped.
    fn spawn_background<F, Fut>(&self, create_task: F)
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        let stop = self.stop.clone();
        let worker = move || async move {
            tokio::select! {
                biased;
                () = stop.cancelled() => {}
                () = create_task() => {}
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        self.executor
            .get_or_init(|| LocalPoolHandle::new(1))
            .spawn_pinned(worker);
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(worker());
    }

    /// Creates a confirmer with a positive batch size and flush interval.
    pub fn new(rpc: Arc<dyn SessionRpcTransport>, batch_size: usize, interval_secs: u64) -> Self {
        Self {
            rpc,
            batch_size: batch_size.max(1),
            interval_secs: interval_secs.max(1),
            max_qts: Arc::new(AtomicI32::new(0)),
            pending_count: Arc::new(AtomicUsize::new(0)),
            timer_started: AtomicBool::new(false),
            stop: CancellationToken::new(),
            #[cfg(not(target_arch = "wasm32"))]
            executor: std::sync::OnceLock::new(),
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
            let rpc = self.rpc.clone();
            let max_qts = self.max_qts.clone();
            let pending_count = self.pending_count.clone();
            self.spawn_background(move || async move {
                if let Err(err) = Self::flush_internal(rpc, max_qts, pending_count).await {
                    warn!(error = %err, "qts flush task failed");
                }
            });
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

    /// 启动后台定时 flush，同一实例只启动一次。
    pub fn start_timer(&self) {
        if self.timer_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let interval = Duration::from_secs(self.interval_secs);
        let rpc = self.rpc.clone();
        let max_qts = self.max_qts.clone();
        let pending_count = self.pending_count.clone();

        self.spawn_background(move || async move {
            loop {
                crate::time::sleep(interval).await;
                if let Err(err) =
                    Self::flush_internal(rpc.clone(), max_qts.clone(), pending_count.clone()).await
                {
                    warn!(error = %err, "periodic qts flush failed");
                }
            }
        });

        debug!(
            interval_secs = self.interval_secs,
            "started qts periodic flush timer"
        );
    }
}

impl Drop for QtsConfirmer {
    /// Stops periodic acknowledgements and releases the transport.
    fn drop(&mut self) {
        self.stop.cancel();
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
        #[cfg(not(target_arch = "wasm32"))]
        async_completed: Option<tokio::sync::Notify>,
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
            #[cfg(not(target_arch = "wasm32"))]
            if self.async_completed.is_some() {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            self.calls
                .lock()
                .expect("calls lock")
                .push((method_id, payload));
            if *self.fail.lock().expect("fail lock") {
                return Err(SdkError::Network("mock rpc failure".into()));
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(completed) = &self.async_completed {
                completed.notify_one();
            }
            Ok(Vec::new())
        }
    }

    /// A background acknowledgement can await async I/O on its executor.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_run_qts_rpc_with_async_timer() {
        let rpc = Arc::new(MockRpc {
            async_completed: Some(tokio::sync::Notify::new()),
            ..Default::default()
        });
        let confirmer = QtsConfirmer::new(rpc.clone(), 1, 30);
        confirmer.accumulate(7);
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            rpc.async_completed.as_ref().unwrap().notified(),
        )
        .await
        .expect("background RPC can await an asynchronous timer");
        assert_eq!(rpc.decode_last_request().max_qts, 7);
    }

    /// An idle batch below the threshold still gets acknowledged on the timer.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_flush_below_threshold_on_periodic_qts_timer() {
        let rpc = Arc::new(MockRpc {
            async_completed: Some(tokio::sync::Notify::new()),
            ..Default::default()
        });
        let confirmer = QtsConfirmer::new(rpc.clone(), 3, 1);
        confirmer.accumulate(11);
        assert_eq!(rpc.call_count(), 0);
        confirmer.start_timer();
        confirmer.start_timer();
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            rpc.async_completed.as_ref().unwrap().notified(),
        )
        .await
        .expect("timer flushes a partial batch");
        assert_eq!(rpc.decode_last_request().max_qts, 11);
    }

    /// A dropped confirmer releases its periodic timer and transport promptly.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_release_periodic_qts_transport_on_drop() {
        let rpc = Arc::new(MockRpc::default());
        let transport = Arc::downgrade(&rpc);
        let confirmer = QtsConfirmer::new(rpc, 2, 30);
        confirmer.start_timer();
        drop(confirmer);
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while transport.strong_count() > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("timer relinquishes the transport");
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
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::Network(_),
                ..
            }
        ));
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
