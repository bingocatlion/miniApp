//! Launch-authorized developer HTTP for native hosts.

use std::{sync::Arc, time::Duration};

use mp_sdk_core::{
    app_session::AppSession as CoreAppSession,
    trusted_request::{TrustedRequest, TrustedResponse},
};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue},
    Method,
};

use crate::{error::FfiResult, runtime::InstanceRuntime, SdkError};

use super::AppSession;

/// A method supported by the developer request transport.
pub enum TrustedRequestMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl From<TrustedRequestMethod> for Method {
    /// Uses the canonical HTTP method without interpreting caller-supplied text.
    fn from(method: TrustedRequestMethod) -> Self {
        match method {
            TrustedRequestMethod::Get => Self::GET,
            TrustedRequestMethod::Post => Self::POST,
            TrustedRequestMethod::Put => Self::PUT,
            TrustedRequestMethod::Patch => Self::PATCH,
            TrustedRequestMethod::Delete => Self::DELETE,
        }
    }
}

/// A header field with its original value bytes. Repeated field names are allowed.
pub struct TrustedRequestHeader {
    pub name: String,
    pub value: Vec<u8>,
}

/// Request options supplied by a native host.
pub struct TrustedRequestOptions {
    pub url: String,
    pub method: TrustedRequestMethod,
    pub headers: Vec<TrustedRequestHeader>,
    pub body: Option<Vec<u8>>,
    pub timeout_ms: u64,
    /// Approved scopes for an SDK bearer. Omit for an anonymous request.
    pub token_scopes: Option<Vec<String>>,
}

/// The developer server's status, headers and response body.
pub struct TrustedRequestResponse {
    pub status_code: u16,
    pub headers: Vec<TrustedRequestHeader>,
    pub body: Vec<u8>,
}

impl From<TrustedResponse> for TrustedRequestResponse {
    /// Keeps the status and repeated response headers intact across the native ABI.
    fn from(response: TrustedResponse) -> Self {
        let headers = response
            .headers
            .iter()
            .map(|(name, value)| TrustedRequestHeader {
                name: name.as_str().to_owned(),
                value: value.as_bytes().to_vec(),
            })
            .collect();
        Self {
            status_code: response.status_code,
            headers,
            body: response.body,
        }
    }
}

/// Developer HTTP tied to the application's current binding and launch ticket.
pub struct RequestClient {
    app: CoreAppSession,
    runtime: InstanceRuntime,
}

impl AppSession {
    /// Opens a developer request handle for this launch.
    pub fn request(&self) -> FfiResult<Arc<RequestClient>> {
        self.core.user_ref()?;
        Ok(Arc::new(RequestClient {
            app: self.core.clone(),
            runtime: self.runtime.clone(),
        }))
    }
}

impl RequestClient {
    /// Sends a request under the launch's capability, domain and OAuth policy.
    pub async fn send(&self, options: TrustedRequestOptions) -> FfiResult<TrustedRequestResponse> {
        let app = self.app.clone();
        self.runtime
            .run_local(move || async move {
                let mut headers = HeaderMap::new();
                for field in options.headers {
                    let name = HeaderName::from_bytes(field.name.as_bytes())
                        .map_err(|_| invalid_header())?;
                    let value =
                        HeaderValue::from_bytes(&field.value).map_err(|_| invalid_header())?;
                    headers
                        .try_append(name, value)
                        .map_err(|_| invalid_header())?;
                }
                let request = TrustedRequest {
                    url: options.url,
                    method: options.method.into(),
                    headers,
                    body: options.body,
                    timeout: Duration::from_millis(options.timeout_ms),
                };
                let scopes = options
                    .token_scopes
                    .as_ref()
                    .map(|scopes| scopes.iter().map(String::as_str).collect::<Vec<_>>());
                let response = app.trusted_request(request, scopes.as_deref()).await?;
                Ok(response.into())
            })
            .await?
    }
}

/// Reports malformed input without echoing user-supplied header bytes.
fn invalid_header() -> SdkError {
    mp_sdk_core::SdkError::api_failure(1001, "invalid developer request header".into()).into()
}
