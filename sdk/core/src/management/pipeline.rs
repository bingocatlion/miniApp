//! Management request pipeline (`console-sdk.md` §4), minimal f6 task 2.7 version.
//!
//! Implemented here: URL assembly (`base_url` + surface prefix + path with positional path
//! arguments), `Accept-Language` / `X-SDK-Version`, a UUID v7 `X-Request-Id` on mutations,
//! `Authorization: Bearer`, `X-Tenant-Id` on the admin (ops) surface, GET / DELETE inputs as
//! query string and other inputs as JSON body, and envelope parsing (`code == 0` → `data`,
//! with `pagination` folded into the result object; otherwise [`ManagementError::Api`]).
//!
//! Expired console sessions use a single-flight rotation followed by one replay, preserving
//! the original request ID. Revision checks, R2–R4 handling and rate observations are separate.

use mp_contract::{HttpMethod, MethodSpec, Surface, Transport};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Request, RequestCredentials, RequestInit, Response};
use zeroize::Zeroizing;

use super::credentials::{
    Credential, ManagementCredentialProvider, RefreshCredential, RotatedTokens,
};
use crate::platform_http::{parse_origin, PlatformOrigin};

const REFRESH_METHOD: &str = "auth.refresh";

/// Static configuration of a [`ManagementPipeline`].
#[derive(Debug, Clone)]
pub struct PipelineConfig {
    /// Server origin with an optional gateway path prefix.
    pub base_url: String,
    /// `Accept-Language` value.
    pub accept_language: Option<String>,
}

/// Errors of a management call.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ManagementError {
    /// The server answered with a non-zero envelope `code`.
    #[error("api error {code} ({error_key:?}): {message}")]
    Api {
        /// Error code (`error-codes.md`).
        code: i32,
        /// Stable error key.
        error_key: Option<String>,
        /// Localized message (display only).
        message: String,
        /// Structured details.
        details: Option<serde_json::Value>,
        /// Server request id.
        request_id: Option<String>,
    },
    /// The request could not be built or sent.
    #[error("network error: {0}")]
    Network(String),
    /// The response body is not a valid envelope or `data` does not match the method.
    #[error("invalid response: {0}")]
    InvalidResponse(String),
    /// Path arguments do not match the method's path parameters.
    #[error("invalid input: {0}")]
    InvalidInput(String),
}

#[derive(Deserialize)]
struct Envelope {
    code: i32,
    #[serde(default)]
    message: String,
    #[serde(default)]
    error_key: Option<String>,
    #[serde(default)]
    details: Option<serde_json::Value>,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    data: serde_json::Value,
    #[serde(default)]
    pagination: Option<serde_json::Value>,
}

/// Routing data derived from one generated catalog operation.
pub struct BrowserRoute {
    surface: Surface,
    method: HttpMethod,
    path: &'static str,
    params: &'static [&'static str],
}

impl BrowserRoute {
    /// Reads the same compile-time route as the typed management transport.
    pub const fn from_method<M: MethodSpec>() -> Self {
        Self {
            surface: M::SURFACE,
            method: M::METHOD,
            path: M::PATH,
            params: M::PATH_PARAMS,
        }
    }
}

/// HTTP transport for the generated management methods.
#[derive(Clone)]
pub struct ManagementPipeline {
    config: PipelineConfig,
    http: reqwest::Client,
    credentials: ManagementCredentialProvider,
    tenant_id: Rc<RefCell<Option<String>>>,
}

impl ManagementPipeline {
    /// Creates a pipeline with no credentials.
    pub fn new(config: PipelineConfig) -> Self {
        Self {
            config,
            http: reqwest::Client::new(),
            credentials: ManagementCredentialProvider::default(),
            tenant_id: Rc::default(),
        }
    }

    /// Creates a browser client for an HTTPS gateway or local loopback development.
    pub fn for_origin(config: PipelineConfig) -> Result<Self, ManagementError> {
        parse_gateway(&config.base_url)?;
        Ok(Self::new(config))
    }

    /// Sends a catalog operation for a JS host that owns authentication and response policy.
    /// The route and verb are selected in Rust. Browser request options retain the host's body and abort signal.
    pub async fn exchange_browser(
        &self,
        route: BrowserRoute,
        args: &[String],
        options: RequestInit,
        query: Option<&str>,
    ) -> Result<Response, JsValue> {
        if args.len() != route.params.len() {
            return Err(JsValue::from_str("invalid management path arguments"));
        }
        let mut path = route.path.to_owned();
        for (param, value) in route.params.iter().zip(args) {
            let encoded = String::from(js_sys::encode_uri_component(value));
            path = path.replace(&format!("{{{param}}}"), &encoded);
        }
        let prefix = console_prefix(route.surface)
            .map_err(|_| JsValue::from_str("console surface unavailable"))?;
        let mut url = url::Url::parse(&format!(
            "{}{prefix}{path}",
            self.config.base_url.trim_end_matches('/')
        ))
        .map_err(|_| JsValue::from_str("invalid management request URL"))?;
        url.set_query(query.map(|query| query.strip_prefix('?').unwrap_or(query)));
        options.set_method(match route.method {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Delete => "DELETE",
        });
        options.set_credentials(RequestCredentials::Omit);
        let request = Request::new_with_str_and_init(url.as_str(), &options)?;
        if route.surface == Surface::Public {
            request.headers().delete("Authorization")?;
            request.headers().delete("X-Tenant-Id")?;
        }
        let window = web_sys::window().ok_or_else(|| JsValue::from_str("window unavailable"))?;
        JsFuture::from(window.fetch_with_request(&request))
            .await?
            .dyn_into()
    }

    /// Sets (or clears) the Bearer access token.
    pub fn set_access_token(&self, token: Option<String>) {
        self.credentials.replace(token.map(Zeroizing::new), None);
    }

    /// Installs a refreshable console session for the selected management surface.
    pub fn set_credentials(
        &self,
        surface: Surface,
        access_token: String,
        refresh_token: String,
    ) -> Result<(), ManagementError> {
        let access_token = Zeroizing::new(access_token);
        let refresh_token = Zeroizing::new(refresh_token);
        let path = match surface {
            #[cfg(feature = "management-dev")]
            Surface::Dev => mp_contract::AuthRefreshDev::PATH,
            #[cfg(feature = "management-tenant")]
            Surface::Tenant => mp_contract::AuthRefreshTenant::PATH,
            #[cfg(feature = "management-ops")]
            Surface::Admin => mp_contract::AuthRefreshAdmin::PATH,
            _ => {
                return Err(ManagementError::InvalidInput(
                    "console surface unavailable".into(),
                ))
            }
        };
        if !valid_token(&access_token) || !valid_token(&refresh_token) {
            return Err(ManagementError::InvalidInput(
                "invalid console credentials".into(),
            ));
        }
        let prefix = console_prefix(surface)?;
        let mut url = parse_gateway(&self.config.base_url)?;
        url.set_path(&format!(
            "{}{prefix}{path}",
            url.path().trim_end_matches('/')
        ));
        self.credentials.replace(
            Some(access_token),
            Some(RefreshCredential {
                surface,
                url,
                token: refresh_token,
            }),
        );
        Ok(())
    }

    /// Sets (or clears) the default `X-Tenant-Id` sent on the admin (ops) surface.
    pub fn set_tenant_id(&self, tenant_id: Option<String>) {
        *self.tenant_id.borrow_mut() = tenant_id;
    }
}

/// Allows a gateway prefix while applying the same transport and credential restrictions as platform origins.
fn parse_gateway(input: &str) -> Result<url::Url, ManagementError> {
    let invalid = || ManagementError::InvalidInput("invalid console origin".into());
    let url = url::Url::parse(input).map_err(|_| invalid())?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    parse_origin(&url.origin().ascii_serialization()).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "https" | "http") {
        return Err(invalid());
    }
    Ok(url)
}

/// Only embeds HTTP prefixes for management surfaces selected at compilation.
fn console_prefix(surface: Surface) -> Result<&'static str, ManagementError> {
    match surface {
        Surface::Public => Ok(const { Surface::Public.prefix() }),
        #[cfg(feature = "management-dev")]
        Surface::Dev => Ok(const { Surface::Dev.prefix() }),
        #[cfg(feature = "management-tenant")]
        Surface::Tenant => Ok(const { Surface::Tenant.prefix() }),
        #[cfg(feature = "management-ops")]
        Surface::Admin => Ok(const { Surface::Admin.prefix() }),
        _ => Err(ManagementError::InvalidInput(
            "console surface unavailable".into(),
        )),
    }
}

/// Checks for nonempty, header-safe opaque credentials.
fn valid_token(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_graphic())
}

#[derive(Serialize)]
struct RefreshRequest<'a> {
    refresh_token: &'a str,
}

#[derive(Deserialize)]
struct RefreshResponse {
    access_token: String,
    refresh_token: String,
}

/// Rotates with a separate cookie-free request that cannot follow a redirect or refresh itself.
async fn refresh_console(
    rejected: Rc<Credential>,
    language: Option<String>,
) -> Option<RotatedTokens> {
    let refresh = rejected.refresh.as_ref()?;
    let body = Zeroizing::new(
        serde_json::to_vec(&RefreshRequest {
            refresh_token: &refresh.token,
        })
        .ok()?,
    );
    let request_id = uuid::Uuid::now_v7().to_string();
    let mut headers = vec![
        ("Content-Type", "application/json"),
        ("X-Request-Id", request_id.as_str()),
        ("X-SDK-Version", env!("CARGO_PKG_VERSION")),
    ];
    if let Some(language) = language.as_deref() {
        headers.push(("Accept-Language", language));
    }
    let origin = PlatformOrigin::new(refresh.url.clone(), None).ok()?;
    let reply = origin
        .post(refresh.url.clone(), &headers, body)
        .await
        .ok()?;
    tracing::debug!(surface = ?refresh.surface, status = reply.status, "console credential refresh");
    if !(200..300).contains(&reply.status) {
        return None;
    }
    let response: RefreshResponse = decode_envelope(&reply.body).ok()?;
    let tokens = RotatedTokens {
        access_token: Zeroizing::new(response.access_token),
        refresh_token: Zeroizing::new(response.refresh_token),
    };
    (valid_token(&tokens.access_token) && valid_token(&tokens.refresh_token)).then_some(tokens)
}

/// Sends a prepared request and preserves its HTTP status for credential renewal.
async fn send<T: for<'de> Deserialize<'de>>(
    mut request: reqwest::RequestBuilder,
    credential: Option<&Credential>,
) -> Result<(u16, Result<T, ManagementError>), ManagementError> {
    if let Some(credential) = credential {
        request = request.bearer_auth(credential.access_token.as_str());
    }
    let response = request
        .fetch_credentials_omit()
        .send()
        .await
        .map_err(|e| ManagementError::Network(e.to_string()))?;
    let status = response.status().as_u16();
    let raw = response
        .bytes()
        .await
        .map_err(|e| ManagementError::Network(e.to_string()))?;
    Ok((status, decode_envelope(&raw)))
}

/// Replaces each `{param}` of `path` with the matching percent-encoded argument, in order.
pub fn fill_path(path: &str, params: &[&str], args: &[&str]) -> Result<String, ManagementError> {
    if params.len() != args.len() {
        return Err(ManagementError::InvalidInput(format!(
            "expected {} path arguments, got {}",
            params.len(),
            args.len()
        )));
    }
    let mut out = path.to_string();
    for (name, value) in params.iter().zip(args) {
        if value.is_empty() {
            return Err(ManagementError::InvalidInput(format!(
                "path argument `{name}` is empty"
            )));
        }
        let encoded: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
        out = out.replace(&format!("{{{name}}}"), &encoded);
    }
    Ok(out)
}

/// Converts a JSON object into query pairs (scalars as text, others as JSON text).
fn query_pairs(body: &serde_json::Value) -> Vec<(String, String)> {
    let Some(map) = body.as_object() else {
        return Vec::new();
    };
    map.iter()
        .filter(|(_, v)| !v.is_null())
        .map(|(k, v)| {
            let text = match v {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            (k.clone(), text)
        })
        .collect()
}

/// Turns an envelope into the method's response type.
fn decode_envelope<T: for<'de> Deserialize<'de>>(raw: &[u8]) -> Result<T, ManagementError> {
    let envelope: Envelope =
        serde_json::from_slice(raw).map_err(|e| ManagementError::InvalidResponse(e.to_string()))?;
    if envelope.code != 0 {
        return Err(ManagementError::Api {
            code: envelope.code,
            error_key: envelope.error_key,
            message: envelope.message,
            details: envelope.details,
            request_id: envelope.request_id,
        });
    }
    let data = match (envelope.pagination, envelope.data) {
        (Some(pagination), serde_json::Value::Object(mut data))
            if data.get("items").is_some_and(serde_json::Value::is_array) =>
        {
            data.insert("pagination".into(), pagination);
            serde_json::Value::Object(data)
        }
        (Some(pagination), data) => serde_json::json!({ "items": data, "pagination": pagination }),
        (None, data) => data,
    };
    serde_json::from_value(data).map_err(|e| ManagementError::InvalidResponse(e.to_string()))
}

impl Transport for ManagementPipeline {
    type Error = ManagementError;

    async fn call<M: MethodSpec>(
        &self,
        path_args: &[&str],
        body: M::Req,
    ) -> Result<M::Resp, Self::Error> {
        let path = fill_path(M::PATH, M::PATH_PARAMS, path_args)?;
        let url = format!(
            "{}{}{}",
            self.config.base_url.trim_end_matches('/'),
            console_prefix(M::SURFACE)?,
            path
        );
        let body = serde_json::to_value(&body)
            .map_err(|e| ManagementError::InvalidInput(e.to_string()))?;
        let is_mutation = !matches!(M::METHOD, HttpMethod::Get);
        tracing::debug!(method = M::ID, %url, is_mutation, "management call");
        let mut request = match M::METHOD {
            HttpMethod::Get => self.http.get(&url),
            HttpMethod::Post => self.http.post(&url),
            HttpMethod::Put => self.http.put(&url),
            HttpMethod::Patch => self.http.patch(&url),
            HttpMethod::Delete => self.http.delete(&url),
        };
        request = if matches!(M::METHOD, HttpMethod::Get | HttpMethod::Delete) {
            request.query(&query_pairs(&body))
        } else {
            request.json(&body)
        };
        request = request.header("X-SDK-Version", env!("CARGO_PKG_VERSION"));
        if let Some(lang) = &self.config.accept_language {
            request = request.header("Accept-Language", lang);
        }
        if is_mutation {
            request = request.header("X-Request-Id", uuid::Uuid::now_v7().to_string());
        }
        if M::SURFACE == mp_contract::Surface::Admin {
            if let Some(tenant) = self.tenant_id.borrow().as_deref() {
                request = request.header("X-Tenant-Id", tenant);
            }
        }
        let current = self.credentials.current();
        let refresh = current
            .as_ref()
            .and_then(|credential| credential.refresh.as_ref());
        if refresh.is_some_and(|session| session.surface != M::SURFACE) {
            return Err(ManagementError::InvalidInput(
                "credential belongs to another console surface".into(),
            ));
        }
        let replay = if M::ID != REFRESH_METHOD && refresh.is_some() {
            request.try_clone()
        } else {
            None
        };
        let (status, result) = send::<M::Resp>(request, current.as_deref()).await?;
        let result = match (status, result, replay, current) {
            (
                401,
                Err(error @ ManagementError::Api { code: 1101, .. }),
                Some(replay),
                Some(rejected),
            ) => {
                let renewed = self
                    .credentials
                    .rotate(
                        &rejected,
                        refresh_console(rejected.clone(), self.config.accept_language.clone()),
                    )
                    .await;
                match renewed {
                    Some(renewed) => send(replay, Some(&renewed)).await?.1,
                    None => Err(error),
                }
            }
            (_, result, _, _) => result,
        };
        tracing::debug!(method = M::ID, ok = result.is_ok(), "management call done");
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn should_fill_path_params_in_order_and_encode() {
        let path = fill_path("/apps/{app}/v/{ver}", &["app", "ver"], &["a b", "1"]).unwrap();
        assert_eq!(path, "/apps/a+b/v/1");
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn should_reject_wrong_or_empty_path_args() {
        assert!(fill_path("/apps/{app}", &["app"], &[]).is_err());
        assert!(fill_path("/apps/{app}", &["app"], &[""]).is_err());
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn should_decode_data_and_fold_pagination() {
        let v: serde_json::Value =
            decode_envelope(br#"{"code":0,"message":"ok","data":{"id":1}}"#).unwrap();
        assert_eq!(v["id"], 1);
        let page: serde_json::Value = decode_envelope(
            br#"{"code":0,"data":[1],"pagination":{"page":1,"page_size":20,"total":1,"total_pages":1}}"#,
        )
        .unwrap();
        assert_eq!(page["items"][0], 1);
        assert_eq!(page["pagination"]["total"], 1);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn should_decode_the_search_page_with_fallback_metadata() {
        let page: mp_contract::DevSearchResponse = decode_envelope(
            br#"{"code":0,"data":{"items":[{"kind":"app","app_id":"mp_app_01K4K37TAQFPTC7Z4H18K12EZV","name":"Weather","highlight":[]}],"fallback":true},"pagination":{"page":2,"page_size":20,"total":21,"total_pages":2}}"#,
        )
        .unwrap();
        assert!(page.fallback);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.pagination.page, 2);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn should_map_non_zero_code_to_api_error() {
        let err = decode_envelope::<serde_json::Value>(
            br#"{"code":3901,"error_key":"error.revision.conflict","message":"x","request_id":"req_1"}"#,
        )
        .unwrap_err();
        match err {
            ManagementError::Api {
                code,
                error_key,
                request_id,
                ..
            } => {
                assert_eq!(code, 3901);
                assert_eq!(error_key.as_deref(), Some("error.revision.conflict"));
                assert_eq!(request_id.as_deref(), Some("req_1"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn should_turn_body_object_into_query_pairs_without_nulls() {
        let pairs = query_pairs(&serde_json::json!({"page": 2, "q": "x", "none": null}));
        assert!(pairs.contains(&("page".to_string(), "2".to_string())));
        assert!(pairs.contains(&("q".to_string(), "x".to_string())));
        assert_eq!(pairs.len(), 2);
    }
}
