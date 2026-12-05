//! Direct HTTP transport for a launch-authorized developer request.

use std::time::Duration;

use reqwest::{
    header::{HeaderMap, AUTHORIZATION, COOKIE, HOST, PROXY_AUTHORIZATION, WWW_AUTHENTICATE},
    Method,
};
use url::Url;

use crate::app_token::AppTokenProvider;
use crate::{SdkError, SdkResult};

const MAX_RESPONSE_BYTES: usize = 10 * 1024 * 1024;

/// Request submitted by the host, with headers and body owned by the caller.
pub struct TrustedRequest {
    /// HTTPS URL of an approved developer service.
    pub url: String,
    /// One of the methods offered by `mp.request`.
    pub method: Method,
    /// Request headers excluding SDK-managed and ambient credentials.
    pub headers: HeaderMap,
    /// Serialized request body, when present.
    pub body: Option<Vec<u8>>,
    /// Deadline for the request.
    pub timeout: Duration,
}

impl TrustedRequest {
    /// Validates the destination, headers and request parameters before any I/O.
    pub(crate) fn prepare(self, allowed_domains: &[String]) -> SdkResult<PreparedRequest> {
        let url = Url::parse(&self.url).map_err(|_| domain_denied())?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || !allowed_domains
                .iter()
                .any(|entry| matches_domain(&url, entry))
        {
            return Err(domain_denied());
        }
        if !matches!(
            self.method,
            Method::GET | Method::POST | Method::PUT | Method::PATCH | Method::DELETE
        ) || self.timeout.is_zero()
            || [AUTHORIZATION, COOKIE, HOST, PROXY_AUTHORIZATION]
                .iter()
                .any(|header| self.headers.contains_key(header))
        {
            return Err(crate::SdkError::api_failure(
                1001,
                "invalid developer request options".into(),
            ));
        }
        Ok(PreparedRequest {
            url,
            method: self.method,
            headers: self.headers,
            body: self.body,
            timeout: self.timeout,
        })
    }
}

/// Matches one trusted hostname or one subdomain label at the approved HTTPS port.
fn matches_domain(url: &Url, entry: &str) -> bool {
    let (wildcard, authority) = entry
        .strip_prefix("*.")
        .map_or((false, entry), |host| (true, host));
    if authority.contains(['/', '\\', '@', '?', '#', '*']) {
        return false;
    }
    let Ok(approved) = Url::parse(&format!("https://{authority}")) else {
        return false;
    };
    let (Some(url::Host::Domain(host)), Some(url::Host::Domain(approved_host))) =
        (url.host(), approved.host())
    else {
        return false;
    };
    if url.port_or_known_default() != approved.port_or_known_default() {
        return false;
    }
    if !wildcard {
        return host == approved_host;
    }
    host.strip_suffix(approved_host)
        .and_then(|prefix| prefix.strip_suffix('.'))
        .is_some_and(|label| !label.is_empty() && !label.contains('.'))
}

/// Creates the fail-closed error for an unapproved URL or a missing launch allowlist.
fn domain_denied() -> SdkError {
    crate::SdkError::api_failure(3416, "developer request domain not allowed".into())
}

/// Developer HTTP transport owned by the platform SDK.
pub(crate) struct DeveloperClient {
    #[cfg(not(target_arch = "wasm32"))]
    native: reqwest::Client,
}

impl DeveloperClient {
    /// Configures developer HTTP without redirects or automatic retries.
    pub(crate) fn new() -> SdkResult<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        let native = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| {
                SdkError::ConfigurationError("developer HTTP client unavailable".into())
            })?;
        Ok(Self {
            #[cfg(not(target_arch = "wasm32"))]
            native,
        })
    }
}

pub(crate) struct PreparedRequest {
    url: Url,
    method: Method,
    headers: HeaderMap,
    body: Option<Vec<u8>>,
    pub(crate) timeout: Duration,
}

impl PreparedRequest {
    /// Sends an anonymous request once or refreshes the developer bearer after a 401 challenge.
    pub(crate) async fn execute(
        &self,
        client: &DeveloperClient,
        provider: Option<AppTokenProvider>,
    ) -> SdkResult<TrustedResponse> {
        let Some(provider) = provider else {
            return self.send(client, None).await;
        };
        let token = provider.current().await?;
        let response = self.send(client, Some(token.access_token())).await?;
        if !response.invalid_token() {
            return Ok(response);
        }
        let renewed = provider.refresh_expired(&token).await?;
        self.send(client, Some(renewed.access_token())).await
    }

    /// Sends the request once on the connected transport.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn send(
        &self,
        client: &DeveloperClient,
        bearer: Option<&str>,
    ) -> SdkResult<TrustedResponse> {
        tracing::debug!(method = %self.method, authenticated = bearer.is_some(), "developer request started");
        let mut request = client
            .native
            .request(self.method.clone(), self.url.clone())
            .timeout(self.timeout)
            .headers(self.headers.clone());
        if let Some(body) = &self.body {
            request = request.body(body.clone());
        }
        if let Some(bearer) = bearer {
            request = request.bearer_auth(bearer);
        }
        let mut response = request.send().await.map_err(transport_failure)?;
        let status_code = response.status().as_u16();
        let headers = response.headers().clone();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_failure)? {
            if chunk.len() > MAX_RESPONSE_BYTES - body.len() {
                return Err(response_too_large());
            }
            body.extend_from_slice(&chunk);
        }
        tracing::debug!(
            status_code,
            bytes = body.len(),
            "developer request completed"
        );
        Ok(TrustedResponse {
            status_code,
            headers,
            body,
        })
    }
}

/// Bounds the size of a response across both transports.
fn response_too_large() -> SdkError {
    crate::SdkError::api_failure(1001, "developer response exceeds 10 MiB".into())
}

/// Maps network and timeout failures without disclosing the request URL or credentials.
#[cfg(not(target_arch = "wasm32"))]
fn transport_failure(error: reqwest::Error) -> SdkError {
    if error.is_timeout() {
        return timeout_error();
    }
    unreachable_error()
}

/// Canonical developer request connection error.
fn unreachable_error() -> SdkError {
    crate::SdkError::api_failure(9001, "developer server is unreachable".into())
}

/// Canonical developer request deadline error.
pub(crate) fn timeout_error() -> SdkError {
    crate::SdkError::api_failure(9002, "developer request timed out".into())
}

/// Applies the same network contract to the platform requests that obtain the bearer.
pub(crate) fn map_platform_failure(error: SdkError) -> SdkError {
    match error {
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::NetworkError(_),
            ..
        } => unreachable_error(),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::Timeout,
            ..
        } => timeout_error(),
        error => error,
    }
}

/// Response returned by a developer server.
#[derive(Debug)]
pub struct TrustedResponse {
    /// HTTP status, including non-success statuses returned by the developer.
    pub status_code: u16,
    /// HTTP response headers.
    pub headers: HeaderMap,
    /// Response payload capped at 10 MiB.
    pub body: Vec<u8>,
}

impl TrustedResponse {
    /// Checks for the precise Bearer invalid-token challenge on an unauthorized response.
    fn invalid_token(&self) -> bool {
        self.status_code == 401
            && self
                .headers
                .get_all(WWW_AUTHENTICATE)
                .into_iter()
                .filter_map(|value| value.to_str().ok())
                .any(invalid_token_challenge)
    }
}

/// Reads Bearer parameters and ignores comma-separated text inside a quoted value.
fn invalid_token_challenge(value: &str) -> bool {
    let Some((scheme, parameters)) = value.trim_start().split_once(char::is_whitespace) else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return false;
    }
    let mut quoted = false;
    let mut escaped = false;
    parameters
        .split(|character| {
            if std::mem::take(&mut escaped) {
                return false;
            }
            match character {
                '\\' if quoted => escaped = true,
                '"' => quoted = !quoted,
                ',' if !quoted => return true,
                _ => {}
            }
            false
        })
        .map_while(|parameter| {
            let (key, value) = parameter.split_once('=')?;
            let key = key.trim();
            (!key.contains(char::is_whitespace)).then_some((key, value))
        })
        .any(|(key, value)| {
            key.eq_ignore_ascii_case("error")
                && matches!(value.trim(), "\"invalid_token\"" | "invalid_token")
        })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A retry requires the Bearer error parameter itself, outside any quoted descriptions.
    #[test]
    fn should_refresh_only_for_the_bearer_invalid_token_challenge() {
        // given
        let valid = r#"bearer realm="developer", error="invalid_token""#;
        let unrelated = [
            r#"Bearer realm="developer", error_description="bad, error=invalid_token, hint""#,
            r#"Bearer realm="developer", Basic realm="another", error=invalid_token"#,
            r#"Basic error="invalid_token""#,
            r#"Bearer error="insufficient_scope""#,
        ];

        // when / then
        assert!(invalid_token_challenge(valid));
        for challenge in unrelated {
            assert!(!invalid_token_challenge(challenge), "{challenge}");
        }
    }

    /// Launch policies match exact hosts, HTTPS ports and single-label wildcard entries.
    #[test]
    fn should_fail_closed_outside_the_exact_https_domain_policy() {
        // given
        let domains = vec![
            "api.example.test".into(),
            "*.service.example.test:8443".into(),
        ];

        // when
        let prepare = |url: &str, domains: &[String]| {
            TrustedRequest {
                url: url.to_owned(),
                method: Method::POST,
                headers: HeaderMap::new(),
                body: None,
                timeout: Duration::from_secs(2),
            }
            .prepare(domains)
        };

        // then
        assert!(prepare("https://API.EXAMPLE.TEST/v1", &domains).is_ok());
        assert!(prepare("https://west.service.example.test:8443/v1", &domains).is_ok());
        assert!(matches!(
            prepare("https://api.example.test/v1", &[]),
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::Api { code: 3416, .. },
                ..
            }),
        ));
        for url in [
            "http://api.example.test/",
            "https://api.example.test.evil.test/",
            "https://api.example.test:8443/",
            "https://api.example.test@outside.example.test/",
            "https://user@api.example.test/",
            "https://service.example.test:8443/",
            "https://deep.west.service.example.test:8443/",
            "https://west.service.example.test/",
        ] {
            assert!(
                matches!(
                    prepare(url, &domains),
                    Err(crate::SdkError {
                        diagnostic: crate::SdkErrorKind::Api { code: 3416, .. },
                        ..
                    }),
                ),
                "{url}"
            );
        }
    }

    /// A failed request is terminal even when its destination starts listening again.
    #[tokio::test]
    async fn should_return_9001_without_queue_when_offline() {
        // given
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let request = PreparedRequest {
            url: Url::parse(&format!("http://{address}/one-shot")).unwrap(),
            method: Method::POST,
            headers: HeaderMap::new(),
            body: Some(b"once".to_vec()),
            timeout: Duration::from_secs(2),
        };

        // when
        let client = DeveloperClient::new().unwrap();
        let error = request.send(&client, None).await.unwrap_err();
        let listener = tokio::net::TcpListener::bind(address).await.unwrap();

        // then
        assert_eq!(error.error_code(), 9001);
        assert!(error.is_retryable());
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
        let server = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut received = [0_u8; 4];
            let mut prelude = Vec::new();
            while !prelude.ends_with(b"\r\n\r\n") {
                prelude.push(stream.read_u8().await.unwrap());
            }
            assert!(prelude.starts_with(b"POST /one-shot HTTP/1.1\r\n"));
            stream.read_exact(&mut received).await.unwrap();
            assert_eq!(&received, b"once");
            stream
                .write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\nOK")
                .await
                .unwrap();
        };
        let (response, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(request.send(&client, None), server)
        })
        .await
        .unwrap();
        let response = response.unwrap();
        assert_eq!(response.status_code, 201);
        assert_eq!(response.body, b"OK");
    }
}

#[cfg(target_arch = "wasm32")]
mod browser;
