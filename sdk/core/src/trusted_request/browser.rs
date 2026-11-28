//! Browser transport for a single developer request.

use js_sys::{Array, Reflect, Uint8Array};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, ReadableStreamDefaultReader, ReferrerPolicy, Request, RequestCredentials,
    RequestInit, RequestMode, RequestRedirect, Response, ResponseType,
};

use super::{
    domain_denied, response_too_large, unreachable_error, DeveloperClient, PreparedRequest,
    TrustedResponse, MAX_RESPONSE_BYTES,
};
use crate::{SdkError, SdkResult};

/// Cancels Fetch when the request expires, its ticket closes, or the caller drops the future.
struct FetchAbort(AbortController);

impl Drop for FetchAbort {
    /// Stops the browser request and any unread response body.
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl PreparedRequest {
    /// Starts one Fetch operation for the current developer destination.
    pub(super) async fn send(
        &self,
        _client: &DeveloperClient,
        bearer: Option<&str>,
    ) -> SdkResult<TrustedResponse> {
        tracing::debug!(method = %self.method, authenticated = bearer.is_some(), "browser developer request started");
        let abort = FetchAbort(AbortController::new().map_err(|_| unreachable_error())?);
        let options = RequestInit::new();
        options.set_method(self.method.as_str());
        options.set_mode(RequestMode::Cors);
        options.set_credentials(RequestCredentials::Omit);
        options.set_referrer_policy(ReferrerPolicy::NoReferrer);
        options.set_redirect(RequestRedirect::Manual);
        options.set_signal(Some(&abort.0.signal()));
        if let Some(body) = &self.body {
            options.set_body_opt_u8_array(Some(&Uint8Array::from(body.as_slice())));
        }
        let request = Request::new_with_str_and_init(self.url.as_str(), &options)
            .map_err(|_| invalid_options())?;
        for (name, value) in &self.headers {
            request
                .headers()
                .append(
                    name.as_str(),
                    value.to_str().map_err(|_| invalid_options())?,
                )
                .map_err(|_| invalid_options())?;
        }
        if let Some(bearer) = bearer {
            request
                .headers()
                .set(AUTHORIZATION.as_str(), &format!("Bearer {bearer}"))
                .map_err(|_| invalid_options())?;
        }
        let window = web_sys::window().ok_or_else(unreachable_error)?;
        let response = JsFuture::from(window.fetch_with_request(&request))
            .await
            .map_err(|_| unreachable_error())?
            .dyn_into::<Response>()
            .map_err(|_| unreachable_error())?;
        if response.type_() == ResponseType::Opaqueredirect {
            return Err(domain_denied());
        }
        let status_code = response.status();
        let headers = browser_headers(&response)?;
        let body = read_body(&response).await?;
        tracing::debug!(
            status_code,
            bytes = body.len(),
            "browser developer request completed"
        );
        Ok(TrustedResponse {
            status_code,
            headers,
            body,
        })
    }
}

/// Copies the response headers exposed by the browser's origin policy.
fn browser_headers(response: &Response) -> SdkResult<HeaderMap> {
    let mut headers = HeaderMap::new();
    for entry in response.headers().entries() {
        let pair = entry
            .map_err(|_| unreachable_error())?
            .dyn_into::<Array>()
            .map_err(|_| unreachable_error())?;
        let name = pair.get(0).as_string().ok_or_else(unreachable_error)?;
        let value = pair.get(1).as_string().ok_or_else(unreachable_error)?;
        headers.append(
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| unreachable_error())?,
            HeaderValue::from_str(&value).map_err(|_| unreachable_error())?,
        );
    }
    Ok(headers)
}

/// Streams the body and stops reading as soon as the byte limit is exceeded.
async fn read_body(response: &Response) -> SdkResult<Vec<u8>> {
    let Some(stream) = response.body() else {
        return Ok(Vec::new());
    };
    let reader = stream
        .get_reader()
        .dyn_into::<ReadableStreamDefaultReader>()
        .map_err(|_| unreachable_error())?;
    let mut body = Vec::new();
    loop {
        let read = JsFuture::from(reader.read())
            .await
            .map_err(|_| unreachable_error())?;
        let done = Reflect::get(&read, &JsValue::from_str("done"))
            .ok()
            .and_then(|value| value.as_bool())
            .ok_or_else(unreachable_error)?;
        if done {
            return Ok(body);
        }
        let bytes = Reflect::get(&read, &JsValue::from_str("value"))
            .map_err(|_| unreachable_error())?
            .dyn_into::<Uint8Array>()
            .map_err(|_| unreachable_error())?;
        let length = bytes.length() as usize;
        let offset = body.len();
        if length > MAX_RESPONSE_BYTES - offset {
            return Err(response_too_large());
        }
        body.resize(offset + length, 0);
        bytes.copy_to(&mut body[offset..]);
    }
}

/// Reports options that Fetch cannot represent without including their values.
fn invalid_options() -> SdkError {
    SdkError::Api {
        code: 1001,
        message: "invalid developer request options".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::{header::HeaderMap, Method};
    use std::time::Duration;
    use url::Url;

    wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

    /// Browser Fetch maps an unreachable developer origin to the same SDK error as native HTTP.
    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn should_return_9001_when_browser_fetch_cannot_connect() {
        // given
        let request = PreparedRequest {
            url: Url::parse("https://127.0.0.1:1/dev-status").unwrap(),
            method: Method::POST,
            headers: HeaderMap::new(),
            body: Some(b"no replay".to_vec()),
            timeout: Duration::from_secs(2),
        };

        // when
        let client = DeveloperClient::new().unwrap();
        let failure = crate::time::timeout(request.timeout, request.send(&client, None))
            .await
            .unwrap()
            .unwrap_err();

        // then
        assert_eq!(failure.error_code(), 9001);
        assert!(failure.is_retryable());
    }

    /// An explicit subsequent Fetch returns the origin's status, headers and body.
    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn should_stream_the_http_response_from_the_browser_origin() {
        // given
        let window = web_sys::window().unwrap();
        let origin = Url::parse(&window.location().href().unwrap()).unwrap();
        let request = PreparedRequest {
            url: origin,
            method: Method::GET,
            headers: HeaderMap::new(),
            body: None,
            timeout: Duration::from_secs(2),
        };

        // when
        let client = DeveloperClient::new().unwrap();
        let response = crate::time::timeout(request.timeout, request.send(&client, None))
            .await
            .unwrap()
            .unwrap();

        // then
        assert_eq!(response.status_code, 200);
        assert!(response.headers["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html"));
        assert!(String::from_utf8(response.body)
            .unwrap()
            .contains("<script src='run.js' type=module></script>"));
    }

    /// The browser response stream accepts the boundary and rejects its first extra byte.
    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn should_reject_browser_response_larger_than_the_shared_limit() {
        // given
        let exact = Uint8Array::new_with_length(MAX_RESPONSE_BYTES as u32);
        let exact = Response::new_with_opt_js_u8_array(Some(&exact)).unwrap();
        let oversized = Uint8Array::new_with_length(MAX_RESPONSE_BYTES as u32 + 1);
        let oversized = Response::new_with_opt_js_u8_array(Some(&oversized)).unwrap();

        // when / then
        assert_eq!(read_body(&exact).await.unwrap().len(), MAX_RESPONSE_BYTES);
        assert_eq!(read_body(&oversized).await.unwrap_err().error_code(), 1001);
    }

    /// Dropping a pending request stops its browser abort signal.
    #[wasm_bindgen_test::wasm_bindgen_test]
    fn should_abort_browser_signal_when_the_fetch_guard_is_dropped() {
        // given
        let guard = FetchAbort(AbortController::new().unwrap());
        let signal = guard.0.signal();
        assert!(!signal.aborted());

        // when
        drop(guard);

        // then
        assert!(signal.aborted());
    }
}
