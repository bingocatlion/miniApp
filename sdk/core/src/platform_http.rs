//! HTTP transport for signed platform calls.

use std::time::Duration;

use url::{Host, Url};
use zeroize::Zeroizing;

use crate::{SdkError, SdkResult};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_PLATFORM_GET_BYTES: usize = 64 * 1024;
pub(crate) const SDK_VERSION_HEADER: &str = "x-sdk-version";
pub(crate) const SDK_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Raw result of a signed platform request.
pub(crate) struct PlatformReply {
    pub(crate) status: u16,
    pub(crate) body: Zeroizing<Vec<u8>>,
    #[cfg(all(feature = "file", feature = "updates", not(target_arch = "wasm32")))]
    pub(crate) location: Option<Zeroizing<String>>,
    #[cfg(feature = "updates")]
    pub(crate) retry_after: Option<String>,
}

/// Connection settings and client bound to a validated platform origin.
pub(crate) struct PlatformOrigin {
    url: Url,
    #[cfg(not(target_arch = "wasm32"))]
    client: reqwest::Client,
    #[cfg(target_arch = "wasm32")]
    locale: Option<String>,
}

impl PlatformOrigin {
    /// Configure HTTP without issuing a request or following redirects.
    pub(crate) fn new(url: Url, locale: Option<&str>) -> SdkResult<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        let client = {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(
                SDK_VERSION_HEADER,
                reqwest::header::HeaderValue::from_static(SDK_VERSION),
            );
            if let Some(locale) = locale {
                let value = reqwest::header::HeaderValue::from_str(locale)
                    .map_err(|_| SdkError::config("invalid host locale"))?;
                headers.insert(reqwest::header::ACCEPT_LANGUAGE, value);
            }
            let builder = reqwest::Client::builder()
                .default_headers(headers)
                .timeout(REQUEST_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none());
            let builder = if url.scheme() == "http" {
                builder.no_proxy()
            } else {
                builder
            };
            builder.build().map_err(|_| {
                SdkError::ConfigurationError("could not configure platform HTTP".into())
            })?
        };
        Ok(Self {
            url,
            #[cfg(not(target_arch = "wasm32"))]
            client,
            #[cfg(target_arch = "wasm32")]
            locale: locale.map(str::to_owned),
        })
    }

    /// Borrow the validated origin for routing and device proof construction.
    pub(crate) fn url(&self) -> &Url {
        &self.url
    }

    /// Downloads the bounded public key set from the configured issuer's origin.
    #[cfg(all(feature = "p2p", feature = "updates", not(target_arch = "wasm32")))]
    pub(crate) async fn device_issuer_jwks(
        &self,
        runtime: &tokio::runtime::Handle,
    ) -> SdkResult<Vec<u8>> {
        use mp_contract::{MethodSpec, OauthJwks};
        use tokio_util::task::AbortOnDropHandle;

        const MAX_JWKS_BYTES: usize = 64 * 1024;
        let mut url = self.url.clone();
        url.set_path(OauthJwks::PATH);
        let request = self
            .client
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json");
        AbortOnDropHandle::new(runtime.spawn(async move {
            let mut response = request.send().await.map_err(|_| transport_error())?;
            if !response.status().is_success() {
                return Err(SdkError::AuthenticationError(
                    "platform device issuer keys unavailable".into(),
                ));
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| transport_error())? {
                if chunk.len() > MAX_JWKS_BYTES - body.len() {
                    return Err(SdkError::SerializationError(
                        "platform device issuer key set is too large".into(),
                    ));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(body)
        }))
        .await
        .map_err(|_| transport_error())?
    }

    /// Send one authenticated platform POST on the native SDK runtime.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn post(
        &self,
        url: Url,
        headers: &[(&'static str, &str)],
        body: Zeroizing<Vec<u8>>,
        runtime: &tokio::runtime::Handle,
    ) -> SdkResult<PlatformReply> {
        self.post_with_limit(url, headers, body, None, runtime)
            .await
    }

    /// Sends an issuer POST with an optional response size limit.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn post_with_limit(
        &self,
        url: Url,
        headers: &[(&'static str, &str)],
        body: Zeroizing<Vec<u8>>,
        limit: Option<usize>,
        runtime: &tokio::runtime::Handle,
    ) -> SdkResult<PlatformReply> {
        let request = self.client.post(url).body(bytes::Bytes::from_owner(body));
        self.send_native(request, headers, runtime, limit).await
    }

    /// Sends a bounded GET on the same redirect-free platform transport.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn get(
        &self,
        url: Url,
        headers: &[(&'static str, &str)],
        runtime: &tokio::runtime::Handle,
    ) -> SdkResult<PlatformReply> {
        self.get_with_limit(url, headers, MAX_PLATFORM_GET_BYTES, runtime)
            .await
    }

    /// Reads an issuer response with an operation-specific upper bound.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn get_with_limit(
        &self,
        url: Url,
        headers: &[(&'static str, &str)],
        limit: usize,
        runtime: &tokio::runtime::Handle,
    ) -> SdkResult<PlatformReply> {
        self.send_native(self.client.get(url), headers, runtime, Some(limit))
            .await
    }

    /// Sends a bounded DELETE on the same redirect-free platform transport.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn delete(
        &self,
        url: Url,
        headers: &[(&'static str, &str)],
        runtime: &tokio::runtime::Handle,
    ) -> SdkResult<PlatformReply> {
        self.send_native(
            self.client.delete(url),
            headers,
            runtime,
            Some(MAX_PLATFORM_GET_BYTES),
        )
        .await
    }

    /// Executes an origin-bound request with credentials marked as sensitive.
    #[cfg(not(target_arch = "wasm32"))]
    async fn send_native(
        &self,
        mut request: reqwest::RequestBuilder,
        headers: &[(&'static str, &str)],
        runtime: &tokio::runtime::Handle,
        max_bytes: Option<usize>,
    ) -> SdkResult<PlatformReply> {
        use reqwest::header::HeaderValue;
        use tokio_util::task::AbortOnDropHandle;

        for &(name, value) in headers {
            let mut value = HeaderValue::from_str(value).map_err(|_| transport_error())?;
            value.set_sensitive(matches!(
                name,
                "x-host-sign"
                    | "x-host-key"
                    | "x-device-sign"
                    | "authorization"
                    | "x-device-session"
            ));
            request = request.header(name, value);
        }
        AbortOnDropHandle::new(runtime.spawn(async move {
            let mut response = request.send().await.map_err(|_| transport_error())?;
            let status = response.status().as_u16();
            #[cfg(all(feature = "file", feature = "updates"))]
            let location = {
                let values = response.headers().get_all(reqwest::header::LOCATION);
                let mut values = values.iter();
                match (values.next(), values.next()) {
                    (Some(value), None) => value
                        .to_str()
                        .ok()
                        .map(|value| Zeroizing::new(value.to_owned())),
                    _ => None,
                }
            };
            #[cfg(feature = "updates")]
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let body = if let Some(max_bytes) = max_bytes {
                let mut body = Zeroizing::new(Vec::new());
                while let Some(chunk) = response.chunk().await.map_err(|_| transport_error())? {
                    if chunk.len() > max_bytes - body.len() {
                        return Err(response_too_large());
                    }
                    body.extend_from_slice(&chunk);
                }
                body
            } else {
                let bytes = response.bytes().await.map_err(|_| transport_error())?;
                Zeroizing::new(bytes.to_vec())
            };
            Ok(PlatformReply {
                status,
                body,
                #[cfg(all(feature = "file", feature = "updates"))]
                location,
                #[cfg(feature = "updates")]
                retry_after,
            })
        }))
        .await
        .map_err(|_| transport_error())?
    }

    /// Send an authenticated browser POST without ambient cookies or redirect forwarding.
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn post(
        &self,
        url: Url,
        headers: &[(&'static str, &str)],
        body: Zeroizing<Vec<u8>>,
    ) -> SdkResult<PlatformReply> {
        self.post_with_limit(url, headers, body, None).await
    }

    /// Sends an issuer POST with an optional response size limit.
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn post_with_limit(
        &self,
        url: Url,
        headers: &[(&'static str, &str)],
        body: Zeroizing<Vec<u8>>,
        limit: Option<usize>,
    ) -> SdkResult<PlatformReply> {
        self.fetch_browser("POST", url, headers, Some(body), limit)
            .await
    }

    /// Sends a browser GET with no ambient cookies or redirect forwarding.
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn get(
        &self,
        url: Url,
        headers: &[(&'static str, &str)],
    ) -> SdkResult<PlatformReply> {
        self.get_with_limit(url, headers, MAX_PLATFORM_GET_BYTES)
            .await
    }

    /// Reads an issuer response with an operation-specific upper bound.
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn get_with_limit(
        &self,
        url: Url,
        headers: &[(&'static str, &str)],
        limit: usize,
    ) -> SdkResult<PlatformReply> {
        self.fetch_browser("GET", url, headers, None, Some(limit))
            .await
    }

    /// Sends a browser DELETE without ambient cookies or redirect forwarding.
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn delete(
        &self,
        url: Url,
        headers: &[(&'static str, &str)],
    ) -> SdkResult<PlatformReply> {
        self.fetch_browser("DELETE", url, headers, None, Some(MAX_PLATFORM_GET_BYTES))
            .await
    }

    /// Uses the browser's native async transport for platform requests.
    #[cfg(target_arch = "wasm32")]
    async fn fetch_browser(
        &self,
        method: &str,
        url: Url,
        headers: &[(&'static str, &str)],
        body: Option<Zeroizing<Vec<u8>>>,
        limit: Option<usize>,
    ) -> SdkResult<PlatformReply> {
        use wasm_bindgen::JsCast;
        use wasm_bindgen_futures::JsFuture;
        use web_sys::{
            Request, RequestCredentials, RequestInit, RequestMode, RequestRedirect, Response,
        };

        let options = RequestInit::new();
        options.set_method(method);
        if let Some(body) = body {
            let body = js_sys::Uint8Array::from(body.as_slice());
            options.set_body(body.as_ref());
        }
        options.set_mode(RequestMode::Cors);
        options.set_redirect(RequestRedirect::Error);
        options.set_credentials(RequestCredentials::Omit);
        let request = Request::new_with_str_and_init(url.as_str(), &options)
            .map_err(|_| transport_error())?;
        if let Some(locale) = &self.locale {
            request
                .headers()
                .set("accept-language", locale)
                .map_err(|_| transport_error())?;
        }
        for &(name, value) in headers {
            request
                .headers()
                .set(name, value)
                .map_err(|_| transport_error())?;
        }
        request
            .headers()
            .set(SDK_VERSION_HEADER, SDK_VERSION)
            .map_err(|_| transport_error())?;
        let window = web_sys::window().ok_or_else(transport_error)?;
        crate::time::timeout(REQUEST_TIMEOUT, async {
            let response = JsFuture::from(window.fetch_with_request(&request))
                .await
                .map_err(|_| transport_error())?
                .dyn_into::<Response>()
                .map_err(|_| transport_error())?;
            let bytes = JsFuture::from(response.array_buffer().map_err(|_| transport_error())?)
                .await
                .map_err(|_| transport_error())?;
            let bytes = js_sys::Uint8Array::new(&bytes);
            if limit.is_some_and(|limit| bytes.length() as usize > limit) {
                return Err(response_too_large());
            }
            Ok(PlatformReply {
                status: response.status(),
                body: Zeroizing::new(bytes.to_vec()),
                #[cfg(feature = "updates")]
                retry_after: response.headers().get("retry-after").ok().flatten(),
            })
        })
        .await
        .map_err(|_| crate::SdkError::timeout())?
    }
}

/// Reports a response limit without keeping the payload.
fn response_too_large() -> SdkError {
    SdkError::SerializationError("platform HTTP response is too large".into())
}

const TRANSPORT_FAILURE: &str = "platform HTTP request failed";

/// Report a signed request failure without its URL, headers or body.
fn transport_error() -> SdkError {
    SdkError::NetworkError(TRANSPORT_FAILURE.into())
}

/// Distinguishes failures to reach the platform from explicit HTTP response errors.
#[cfg(feature = "updates")]
pub(crate) fn is_offline(error: &SdkError) -> bool {
    matches!(
        error,
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::Timeout,
            ..
        }
    ) || matches!(error, crate::SdkError { diagnostic: crate::SdkErrorKind::NetworkError(message), .. } if message == TRANSPORT_FAILURE)
}

/// Parse a platform origin with the loopback exception for local development.
pub(crate) fn parse_origin(input: &str) -> SdkResult<Url> {
    let invalid = || SdkError::ConfigurationError("invalid platform origin".into());
    let url = Url::parse(input).map_err(|_| invalid())?;
    let loopback = match url.host() {
        Some(Host::Domain("localhost")) => true,
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https" || url.scheme() == "http" && loopback)
    {
        return Err(invalid());
    }
    Ok(url)
}
