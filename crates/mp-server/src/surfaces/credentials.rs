//! Credential slots of the public-facing surfaces (`services/mp-server.md` §5, f2 task 5.10).
//!
//! Dist, OAuth and open API pick the credential per method (HostSignature or ManifestToken on
//! dist; OAuthClientAuth, DeviceSession or HostSignature on OAuth; OAuthBearer on open API), and
//! actix scope middleware runs before route matching, so credentials are checked by the handler
//! decorator [`WithCredential`]: it rejects a request that carries no credential of the expected
//! kind with that kind's code, then asks the injected [`CredentialVerifier`]. f3 / MVP3 supply
//! the real verifiers; f2 ships the slots and test doubles. [`RequireScope`] then enforces the
//! open API scope (3419).

use crate::errors::{ErrorCode, JsonApiError};
use actix_web::{http::header, HttpMessage, HttpRequest};
use futures_util::future::LocalBoxFuture;
use mp_contract::server::Handle;
use mp_contract::MethodSpec;
use std::collections::BTreeSet;
use std::sync::Arc;
use uuid::Uuid;

/// Credential kinds of the dist / OAuth / open API chains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CredentialKind {
    /// `X-Host-Key` / `X-Host-Ts` / `X-Host-Sign` headers, or `host` / `ts` / `sign` query.
    HostSignature,
    /// Manifest token `mt=mpmt_…` query parameter (`mp-dist.md` §4.1).
    ManifestToken,
    /// `Authorization: Basic …` (client_secret_basic) or a form body (client_secret_post).
    OAuthClientAuth,
    /// `Authorization: Device mpdv_…`.
    DeviceSession,
    /// `Authorization: Bearer …` (`mpat_` user token or client token).
    OAuthBearer,
}

impl CredentialKind {
    /// Code returned when the request carries no credential of this kind.
    pub fn missing_code(self) -> ErrorCode {
        match self {
            CredentialKind::HostSignature => ErrorCode::SignatureInvalid,
            CredentialKind::ManifestToken => ErrorCode::ManifestTokenInvalid,
            CredentialKind::OAuthClientAuth => ErrorCode::OAuthClientAuthRequired,
            CredentialKind::DeviceSession | CredentialKind::OAuthBearer => ErrorCode::TokenInvalid,
        }
    }

    /// Whether `req` carries this kind of credential at all (validity is the verifier's job).
    pub fn is_present(self, req: &HttpRequest) -> bool {
        let auth = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let query = query_keys(req);
        match self {
            CredentialKind::HostSignature => {
                ["x-host-key", "x-host-ts", "x-host-sign"]
                    .iter()
                    .all(|h| req.headers().contains_key(*h))
                    || ["host", "ts", "sign"].iter().all(|k| query.contains(*k))
            }
            CredentialKind::ManifestToken => query.contains("mt"),
            CredentialKind::OAuthClientAuth => {
                auth.starts_with("Basic ")
                    || req
                        .content_type()
                        .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            }
            CredentialKind::DeviceSession => auth.starts_with("Device "),
            CredentialKind::OAuthBearer => auth.starts_with("Bearer "),
        }
    }
}

fn query_keys(req: &HttpRequest) -> BTreeSet<String> {
    req.query_string()
        .split('&')
        .filter_map(|kv| kv.split('=').next())
        .filter(|k| !k.is_empty())
        .map(str::to_owned)
        .collect()
}

/// What a verified credential grants; inserted into the request extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential {
    pub kind: CredentialKind,
    /// Tenant derived from the credential (host app, OAuth client or token).
    pub tenant_id: Option<Uuid>,
    /// Stable subject reference (host key id, client id, `u:{id}` …), for logs and audit.
    pub subject: String,
    /// Granted OAuth scopes (open API).
    pub scopes: BTreeSet<String>,
}

/// Verifies one credential kind; f3 / MVP3 provide implementations.
pub trait CredentialVerifier: Send + Sync + 'static {
    fn kind(&self) -> CredentialKind;
    /// `Err` carries the code to return (for example 3400 unknown host key, 3414 revoked).
    fn verify(&self, req: &HttpRequest) -> LocalBoxFuture<'static, Result<Credential, ErrorCode>>;
}

/// Handler decorator: credential presence check, verification, then the inner handler.
#[derive(Clone)]
pub struct WithCredential<H> {
    inner: H,
    verifier: Arc<dyn CredentialVerifier>,
}

impl<H> WithCredential<H> {
    pub fn new(inner: H, verifier: Arc<dyn CredentialVerifier>) -> Self {
        Self { inner, verifier }
    }
}

impl<M, H> Handle<M> for WithCredential<H>
where
    M: MethodSpec + 'static,
    H: Handle<M, Error = JsonApiError>,
{
    type Error = JsonApiError;

    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: M::Req,
    ) -> Result<M::Resp, JsonApiError> {
        let kind = self.verifier.kind();
        if !kind.is_present(&req) {
            tracing::debug!(?kind, method = M::ID, "credential missing");
            return Err(JsonApiError::new(kind.missing_code()));
        }
        let credential = self.verifier.verify(&req).await.map_err(|code| {
            tracing::debug!(
                ?kind,
                method = M::ID,
                code = code.code(),
                "credential rejected"
            );
            JsonApiError::new(code)
        })?;
        tracing::debug!(?kind, method = M::ID, subject = %credential.subject, "credential accepted");
        req.extensions_mut().insert(credential);
        self.inner.handle(req, path, body).await
    }
}

/// Handler decorator: the verified credential must grant `scope`, else 3419.
#[derive(Clone)]
pub struct RequireScope<H> {
    inner: H,
    scope: &'static str,
}

impl<H> RequireScope<H> {
    pub fn new(inner: H, scope: &'static str) -> Self {
        Self { inner, scope }
    }
}

impl<M, H> Handle<M> for RequireScope<H>
where
    M: MethodSpec + 'static,
    H: Handle<M, Error = JsonApiError>,
{
    type Error = JsonApiError;

    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: M::Req,
    ) -> Result<M::Resp, JsonApiError> {
        let granted = req
            .extensions()
            .get::<Credential>()
            .is_some_and(|c| c.scopes.contains(self.scope));
        if !granted {
            tracing::debug!(scope = self.scope, method = M::ID, "scope missing");
            return Err(JsonApiError::new(ErrorCode::OAuthInsufficientScope)
                .with_details(serde_json::json!({ "scope": self.scope })));
        }
        self.inner.handle(req, path, body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::test::TestRequest;

    #[test]
    fn host_signature_presence_by_headers_or_query() {
        let req = TestRequest::default()
            .insert_header(("X-Host-Key", "k"))
            .insert_header(("X-Host-Ts", "1"))
            .insert_header(("X-Host-Sign", "s"))
            .to_http_request();
        assert!(CredentialKind::HostSignature.is_present(&req));
        let req = TestRequest::with_uri("/x?host=k&ts=1&sign=s").to_http_request();
        assert!(CredentialKind::HostSignature.is_present(&req));
        let req = TestRequest::with_uri("/x?host=k&ts=1").to_http_request();
        assert!(!CredentialKind::HostSignature.is_present(&req));
    }

    #[test]
    fn authorization_schemes_select_kind() {
        let req = TestRequest::default()
            .insert_header(("Authorization", "Device mpdv_x"))
            .to_http_request();
        assert!(CredentialKind::DeviceSession.is_present(&req));
        assert!(!CredentialKind::OAuthBearer.is_present(&req));
        assert!(!CredentialKind::OAuthClientAuth.is_present(&req));
        let req = TestRequest::with_uri("/m?mt=mpmt_x").to_http_request();
        assert!(CredentialKind::ManifestToken.is_present(&req));
    }

    #[test]
    fn missing_codes() {
        assert_eq!(
            CredentialKind::HostSignature.missing_code(),
            ErrorCode::SignatureInvalid
        );
        assert_eq!(
            CredentialKind::OAuthClientAuth.missing_code(),
            ErrorCode::OAuthClientAuthRequired
        );
    }
}
