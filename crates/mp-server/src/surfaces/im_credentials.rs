//! HTTP entry point for platform IM credentials.

use actix_web::{
    http::header::CACHE_CONTROL, middleware::DefaultHeaders, web, HttpMessage, HttpRequest,
};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    OauthImCredentials, OauthImCredentialsRequest, OauthImCredentialsResponse,
};

use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::device_session::DeviceSessionBinding,
    services::im_credentials::{ImCredentialService, Wire2DeviceProof},
};

use super::{
    credentials::{CredentialKind, WithCredential},
    device_session::{session_digest, DeviceSessionVerifier},
    Envelope,
};

/// Mounts the generated route with credential responses excluded from caches.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OauthImCredentials, _, _, _>(
        cfg,
        prefix,
        DeviceEndpoint,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
}

#[derive(Clone, Copy)]
struct DeviceEndpoint;

impl Handle<OauthImCredentials> for DeviceEndpoint {
    type Error = JsonApiError;

    /// Validates the device bearer through the common OAuth credential chain.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: OauthImCredentialsRequest,
    ) -> Result<OauthImCredentialsResponse, Self::Error> {
        let kind = CredentialKind::DeviceSession;
        if !kind.is_present(&request) {
            return Err(JsonApiError::new(kind.missing_code()));
        }
        let verifier = request
            .app_data::<web::Data<DeviceSessionVerifier>>()
            .cloned()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        let digest = session_digest(&request);
        let result = WithCredential::new(Issue, verifier.clone().into_inner())
            .handle(request, path, body)
            .await;
        if let (Err(error), Some(digest)) = (&result, digest) {
            if error.code == ErrorCode::OAuthTokenRevoked
                && verifier.im_tenant_suspended(digest).await?
            {
                return Err(JsonApiError::new(ErrorCode::TenantSuspended));
            }
        }
        result
    }
}

#[derive(Clone, Copy)]
struct Issue;

impl Handle<OauthImCredentials> for Issue {
    type Error = JsonApiError;

    /// Uses only the tenant, host and device authority installed by the credential verifier.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        _body: OauthImCredentialsRequest,
    ) -> Result<OauthImCredentialsResponse, Self::Error> {
        let binding = request
            .extensions()
            .get::<DeviceSessionBinding>()
            .copied()
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let digest = session_digest(&request)
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let service = request
            .app_data::<web::Data<ImCredentialService>>()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        let proof = read_hex_header::<32>(&request, crate::api::auth::WIRE2_DEVICE_KEY_HEADER)
            .zip(read_hex_header::<64>(&request, "X-Wire2-Device-Proof"))
            .map(|(public_key, signature)| Wire2DeviceProof {
                public_key,
                signature,
            });
        service.issue(binding, digest, proof).await
    }
}

/// Accepts one fixed-length hexadecimal header, rejecting duplicated or oversized input.
fn read_hex_header<const N: usize>(request: &HttpRequest, name: &'static str) -> Option<[u8; N]> {
    let mut values = request.headers().get_all(name);
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() || value.len() != N * 2 {
        return None;
    }
    let mut bytes = [0; N];
    hex::decode_to_slice(value, &mut bytes).ok()?;
    Some(bytes)
}
