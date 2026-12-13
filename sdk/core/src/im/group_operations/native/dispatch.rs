//! Independent retry and wakeup loop for stable group operations.

use crate::SdkResult;
use std::{future::Future, time::Duration};
use tokio::sync::Notify;

/// Drains available work, then waits for local enqueue without occupying the message driver.
pub(super) async fn drive<F: Future<Output = SdkResult<bool>>>(
    wake: &Notify,
    mut next: impl FnMut() -> F,
) {
    let mut delay = Duration::from_millis(500);
    loop {
        match next().await {
            Ok(true) => delay = Duration::from_millis(500),
            Ok(false) => {
                wake.notified().await;
                delay = Duration::from_millis(500);
            }
            Err(error) => {
                tracing::debug!(
                    code = error.error_code(),
                    "stable group operation will retry"
                );
                crate::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(30));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;
    use std::cell::Cell;

    /// An idle queue makes one read, then new durable work wakes it without a polling interval.
    #[tokio::test]
    async fn should_wait_when_idle_and_resume_after_new_group_work_is_queued() {
        // given
        let wake = Notify::new();
        let calls = Cell::new(0);
        let dispatch = drive(&wake, || {
            calls.set(calls.get() + 1);
            std::future::ready(Ok(false))
        });
        tokio::pin!(dispatch);
        // when / then
        assert!(dispatch.as_mut().now_or_never().is_none());
        assert_eq!(calls.get(), 1);
        assert!(dispatch.as_mut().now_or_never().is_none());
        assert_eq!(calls.get(), 1);
        wake.notify_one();
        assert!(dispatch.as_mut().now_or_never().is_none());
        assert_eq!(calls.get(), 2);
    }

    /// Unknown results must not spin; repeated retry delays grow to a bounded thirty seconds.
    #[tokio::test(start_paused = true)]
    async fn should_back_off_unknown_group_outcomes_and_cap_the_retry_delay() {
        // given
        let wake = Notify::new();
        let calls = Cell::new(0usize);
        let dispatch = drive(&wake, || {
            calls.set(calls.get() + 1);
            std::future::ready(Err(crate::SdkError::NetworkError("fixture offline".into())))
        });
        tokio::pin!(dispatch);
        assert!(dispatch.as_mut().now_or_never().is_none());
        assert_eq!(calls.get(), 1);
        // when / then
        for (index, delay) in [500, 1000, 2000, 4000, 8000, 16000, 30000, 30000]
            .into_iter()
            .enumerate()
        {
            tokio::time::advance(std::time::Duration::from_millis(delay - 1)).await;
            assert!(dispatch.as_mut().now_or_never().is_none());
            assert_eq!(calls.get(), index + 1, "no early retry at {delay} ms");
            tokio::time::advance(std::time::Duration::from_millis(1)).await;
            assert!(dispatch.as_mut().now_or_never().is_none());
            assert_eq!(calls.get(), index + 2, "retry at {delay} ms");
        }
    }

    /// Progress or a newly awakened queue starts the next unknown result at the initial delay.
    #[tokio::test(start_paused = true)]
    async fn should_reset_retry_delay_after_progress_and_idle_wakeup() {
        // given
        let wake = Notify::new();
        let calls = Cell::new(0);
        let dispatch = drive(&wake, || {
            calls.set(calls.get() + 1);
            std::future::ready(match calls.get() {
                2 => Ok(true),
                4 | 6 => Ok(false),
                _ => Err(crate::SdkError::NetworkError("fixture offline".into())),
            })
        });
        tokio::pin!(dispatch);
        assert!(dispatch.as_mut().now_or_never().is_none());
        // when / then
        tokio::time::advance(Duration::from_millis(500)).await;
        assert!(dispatch.as_mut().now_or_never().is_none());
        assert_eq!(calls.get(), 3);
        tokio::time::advance(Duration::from_millis(499)).await;
        assert!(dispatch.as_mut().now_or_never().is_none());
        assert_eq!(calls.get(), 3);
        tokio::time::advance(Duration::from_millis(1)).await;
        assert!(dispatch.as_mut().now_or_never().is_none());
        assert_eq!(calls.get(), 4);
        wake.notify_one();
        assert!(dispatch.as_mut().now_or_never().is_none());
        assert_eq!(calls.get(), 5);
        tokio::time::advance(Duration::from_millis(499)).await;
        assert!(dispatch.as_mut().now_or_never().is_none());
        assert_eq!(calls.get(), 5);
        tokio::time::advance(Duration::from_millis(1)).await;
        assert!(dispatch.as_mut().now_or_never().is_none());
        assert_eq!(calls.get(), 6);
    }
}
