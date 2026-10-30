//! Per-request context visible to code that has no `HttpRequest` at hand.
//!
//! The `RequestId` middleware (f2 task 5.8) runs the inner service inside [`scope`], so
//! `ErrorResponse::new` can put the same `request_id` in the body that the response header
//! carries, and log lines for code 1000 can name it (`http-surface` spec, "统一响应信封").

use parking_lot::RwLock;
use std::future::Future;
use std::sync::Arc;

tokio::task_local! {
    static REQUEST_CONTEXT: RequestContext;
}

/// Values fixed once per request by the outer middleware.
#[derive(Debug, Clone)]
pub struct RequestContext {
    /// UUID v7 string, echoed in `X-Request-Id` and in error bodies.
    pub request_id: String,
    /// Negotiated response language. The I18n middleware sets it from `?lang` / `Accept-Language`;
    /// Auth may refine it with the user and tenant preferences (`set_current_locale`).
    locale: Arc<RwLock<String>>,
}

impl RequestContext {
    /// Context with the given request id.
    pub fn new(request_id: impl Into<String>) -> Self {
        Self {
            request_id: request_id.into(),
            locale: Arc::new(RwLock::new(crate::i18n::DEFAULT_LOCALE.to_string())),
        }
    }

    /// Same context with another negotiated locale.
    pub fn with_locale(self, locale: impl Into<String>) -> Self {
        *self.locale.write() = locale.into();
        self
    }

    /// Current negotiated locale.
    pub fn locale(&self) -> String {
        self.locale.read().clone()
    }
}

/// Runs `fut` with `ctx` as the current request context.
pub async fn scope<F: Future>(ctx: RequestContext, fut: F) -> F::Output {
    REQUEST_CONTEXT.scope(ctx, fut).await
}

/// Runs the closure `f` with `ctx` as the current request context (sync code and tests).
pub fn sync_scope<R>(ctx: RequestContext, f: impl FnOnce() -> R) -> R {
    REQUEST_CONTEXT.sync_scope(ctx, f)
}

/// Clone of the current request context (shares the locale cell), if a context is set.
pub fn current() -> Option<RequestContext> {
    REQUEST_CONTEXT.try_with(|ctx| ctx.clone()).ok()
}

/// Request id of the current request, if a context is set.
pub fn current_request_id() -> Option<String> {
    REQUEST_CONTEXT.try_with(|ctx| ctx.request_id.clone()).ok()
}

/// Negotiated locale of the current request, or the default locale outside any request scope.
pub fn current_locale() -> String {
    REQUEST_CONTEXT
        .try_with(|ctx| ctx.locale())
        .unwrap_or_else(|_| crate::i18n::DEFAULT_LOCALE.to_string())
}

/// Replaces the negotiated locale of the current request; returns false outside a request scope.
pub fn set_current_locale(locale: &str) -> bool {
    REQUEST_CONTEXT
        .try_with(|ctx| *ctx.locale.write() = locale.to_string())
        .is_ok()
}

/// Request id of the current request, or a fresh UUID v7 outside any request scope.
///
/// The fallback keeps the envelope field present for responses built outside the middleware
/// (startup probes, unit tests); such ids are logged with the error so they still correlate.
pub fn request_id_or_new() -> String {
    current_request_id().unwrap_or_else(|| uuid::Uuid::now_v7().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_request_id_is_none_outside_scope() {
        assert_eq!(current_request_id(), None);
    }

    #[test]
    fn sync_scope_exposes_request_id() {
        let id = sync_scope(RequestContext::new("rid-1"), current_request_id);
        assert_eq!(id.as_deref(), Some("rid-1"));
    }

    #[tokio::test]
    async fn async_scope_exposes_request_id_across_await() {
        let id = scope(RequestContext::new("rid-2"), async {
            tokio::task::yield_now().await;
            current_request_id()
        })
        .await;
        assert_eq!(id.as_deref(), Some("rid-2"));
    }

    #[test]
    fn current_locale_defaults_and_follows_scope() {
        assert_eq!(current_locale(), crate::i18n::DEFAULT_LOCALE);
        let locale = sync_scope(
            RequestContext::new("rid-3").with_locale("ja-JP"),
            current_locale,
        );
        assert_eq!(locale, "ja-JP");
    }

    #[test]
    fn set_current_locale_updates_scope_only() {
        assert!(!set_current_locale("en-US"));
        let locale = sync_scope(RequestContext::new("rid-4"), || {
            assert!(set_current_locale("en-US"));
            current_locale()
        });
        assert_eq!(locale, "en-US");
    }

    #[test]
    fn request_id_or_new_generates_uuid_v7_outside_scope() {
        let id = request_id_or_new();
        let parsed = uuid::Uuid::parse_str(&id).expect("uuid");
        assert_eq!(parsed.get_version_num(), 7);
    }
}
