//! HTTP transport for signed platform calls.

use std::time::Duration;

use url::{Host, Url};
use zeroize::Zeroizing;

use crate::{SdkError, SdkResult};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Raw result of a signed platform request.
pub(crate) struct PlatformReply {
    pub(crate) status: u16,
    pub(crate) body: Zeroizing<Vec<u8>>,
    #[cfg(feature = "updates")]
    pub(crate) retry_after: Option<String>,
}

/// Connection settings and client bound to a validated platform origin.
pub(crate) struct PlatformOrigin {
    url: Url,
    #[cfg(not(target_arch = "wasm32"))]
    client: reqwest::Client,
}

impl PlatformOrigin {
    /// Configure HTTP without issuing a request or following redirects.
    pub(crate) fn new(url: Url) -> SdkResult<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        let client = {
            let builder = reqwest::Client::builder()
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
        use reqwest::header::HeaderValue;
        use tokio_util::task::AbortOnDropHandle;

        let mut request = self.client.post(url).body(bytes::Bytes::from_owner(body));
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
            let response = request.send().await.map_err(|_| transport_error())?;
            let status = response.status().as_u16();
            #[cfg(feature = "updates")]
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let bytes = response.bytes().await.map_err(|_| transport_error())?;
            Ok(PlatformReply {
                status,
                body: Zeroizing::new(bytes.to_vec()),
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
        use wasm_bindgen::JsCast;
        use wasm_bindgen_futures::JsFuture;
        use web_sys::{
            Request, RequestCredentials, RequestInit, RequestMode, RequestRedirect, Response,
        };

        let options = RequestInit::new();
        options.set_method("POST");
        let body = js_sys::Uint8Array::from(body.as_slice());
        options.set_body(body.as_ref());
        options.set_mode(RequestMode::Cors);
        options.set_redirect(RequestRedirect::Error);
        options.set_credentials(RequestCredentials::Omit);
        let request = Request::new_with_str_and_init(url.as_str(), &options)
            .map_err(|_| transport_error())?;
        for &(name, value) in headers {
            request
                .headers()
                .set(name, value)
                .map_err(|_| transport_error())?;
        }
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
            Ok(PlatformReply {
                status: response.status(),
                body: Zeroizing::new(js_sys::Uint8Array::new(&bytes).to_vec()),
                #[cfg(feature = "updates")]
                retry_after: response.headers().get("retry-after").ok().flatten(),
            })
        })
        .await
        .map_err(|_| SdkError::Timeout)?
    }
}

const TRANSPORT_FAILURE: &str = "platform HTTP request failed";

/// Report a signed request failure without its URL, headers or body.
fn transport_error() -> SdkError {
    SdkError::NetworkError(TRANSPORT_FAILURE.into())
}

/// Distinguishes failures to reach the platform from explicit HTTP response errors.
#[cfg(feature = "updates")]
pub(crate) fn is_offline(error: &SdkError) -> bool {
    matches!(error, SdkError::Timeout)
        || matches!(error, SdkError::NetworkError(message) if message == TRANSPORT_FAILURE)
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
