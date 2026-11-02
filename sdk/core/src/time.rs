//! Cross-platform time helpers for the SDK core.
//!
//! On wasm32-unknown-unknown, tokio::time uses std::time::Instant internally,
//! which panics at runtime. Use gloo_timers for sleep on wasm.

use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
pub async fn sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}

#[cfg(target_arch = "wasm32")]
pub async fn sleep(duration: Duration) {
    gloo_timers::future::sleep(duration).await;
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn timeout<F, T>(duration: Duration, future: F) -> Result<T, tokio::time::error::Elapsed>
where
    F: std::future::Future<Output = T>,
{
    tokio::time::timeout(duration, future).await
}

#[cfg(target_arch = "wasm32")]
pub async fn timeout<F, T>(duration: Duration, future: F) -> Result<T, crate::errors::SdkError>
where
    F: std::future::Future<Output = T>,
{
    use futures_util::future::{select, Either};

    let timer = gloo_timers::future::sleep(duration);
    futures_util::pin_mut!(future);
    futures_util::pin_mut!(timer);

    match select(future, timer).await {
        Either::Left((output, _)) => Ok(output),
        Either::Right((_, _)) => Err(crate::errors::SdkError::Network(format!(
            "operation timed out after {}ms",
            duration.as_millis()
        ))),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn utc_now() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now()
}

#[cfg(target_arch = "wasm32")]
pub fn utc_now() -> chrono::DateTime<chrono::Utc> {
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .unwrap_or_default();
    chrono::DateTime::<chrono::Utc>::from_timestamp(now.as_secs() as i64, now.subsec_nanos())
        .unwrap_or_else(|| chrono::DateTime::<chrono::Utc>::from_timestamp(0, 0).unwrap())
}
