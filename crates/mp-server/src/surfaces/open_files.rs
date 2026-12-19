//! OAuth-authorized file methods on the Open HTTP surface.

use actix_web::{
    http::header::{HeaderValue, CACHE_CONTROL, LOCATION, REFERRER_POLICY},
    middleware::DefaultHeaders,
    web, HttpRequest, HttpResponse,
};
use mp_contract::{
    server::{mount_scoped_http_response, mount_scoped_resource, Handle},
    OpenFilesComplete, OpenFilesCompleteRequest, OpenFilesCompleteResponse, OpenFilesDownload,
    OpenFilesGet, OpenFilesGetRequest, OpenFilesGetResponse, OpenFilesPresign,
    OpenFilesPresignRequest, OpenFilesPresignResponse,
};

use crate::{
    errors::{ErrorCode, JsonApiError},
    services::open_file_upload::{OpenFileRequest, OpenFileUploadService},
};

use super::{
    idempotent::{self, IdempotencySlot},
    issuer_host::request_host,
    sdk_token::userinfo::bearer_digest,
    Envelope,
};

/// Installs file methods with private responses on the standard Open scope.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OpenFilesPresign, _, _, _>(
        cfg,
        prefix,
        Presign,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
    mount_scoped_resource::<OpenFilesComplete, _, _, _>(
        cfg,
        prefix,
        Complete,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
    mount_scoped_http_response::<OpenFilesDownload, _, _, _>(cfg, prefix, download, |resource| {
        resource.wrap(
            DefaultHeaders::new()
                .add((CACHE_CONTROL, "no-store"))
                .add((REFERRER_POLICY, "no-referrer")),
        )
    });
    mount_scoped_resource::<OpenFilesGet, _, _, _>(cfg, prefix, Get, Envelope, |resource| {
        resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
    });
}

#[derive(Clone, Copy)]
struct Presign;

#[derive(Clone, Copy)]
struct Complete;

#[derive(Clone, Copy)]
struct Get;

impl Handle<OpenFilesGet> for Get {
    type Error = JsonApiError;

    /// Reads the application file's public metadata.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        _: OpenFilesGetRequest,
    ) -> Result<OpenFilesGetResponse, Self::Error> {
        let context = request_context(&request)?;
        let file = path
            .first()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))?;
        context
            .service
            .metadata(&context.host, context.digest, file)
            .await
    }
}

/// Redirects the authorized bearer to a signed object without embedding the URL in JSON.
async fn download(request: HttpRequest) -> Result<HttpResponse, JsonApiError> {
    let context = request_context(&request)?;
    let file = request
        .match_info()
        .get("file")
        .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))?;
    let url = context
        .service
        .download_url(&context.host, context.digest, file)
        .await?;
    let location = HeaderValue::from_str(&url)
        .map_err(|_| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
    Ok(HttpResponse::Found()
        .insert_header((LOCATION, location))
        .finish())
}

impl Handle<OpenFilesPresign> for Presign {
    type Error = JsonApiError;

    /// Returns the signed part plan for the currently authorized caller.
    async fn handle(
        &self,
        request: HttpRequest,
        _: Vec<String>,
        body: OpenFilesPresignRequest,
    ) -> Result<OpenFilesPresignResponse, Self::Error> {
        let context = request_context(&request)?;
        let result = context
            .service
            .presign_with_request(&context.host, context.digest, body, context.identity)
            .await?;
        idempotent::settle(&request, result)
    }
}

impl Handle<OpenFilesComplete> for Complete {
    type Error = JsonApiError;

    /// Publishes the verified file and returns its durable completion receipt.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: OpenFilesCompleteRequest,
    ) -> Result<OpenFilesCompleteResponse, Self::Error> {
        let context = request_context(&request)?;
        let file = path
            .first()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))?;
        let result = context
            .service
            .complete_with_request(&context.host, context.digest, file, body, context.identity)
            .await?;
        idempotent::settle(&request, result)
    }
}

struct RequestContext<'a> {
    service: &'a OpenFileUploadService,
    host: String,
    digest: [u8; 32],
    identity: Option<OpenFileRequest>,
}

/// Reads the configured issuer, the sole bearer, and the scope's request fingerprint.
fn request_context(request: &HttpRequest) -> Result<RequestContext<'_>, JsonApiError> {
    let digest =
        bearer_digest(request).ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
    let host =
        request_host(request).ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
    let runtime = request
        .app_data::<web::Data<OpenFileUploadService>>()
        .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
    let identity = IdempotencySlot::of(request).map(|slot| OpenFileRequest {
        fingerprint: slot.fingerprint(),
        message: super::success_message(),
    });
    Ok(RequestContext {
        service: runtime.get_ref(),
        host,
        digest,
        identity,
    })
}
