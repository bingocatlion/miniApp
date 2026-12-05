//! OAuth-authorized HTTP file transfers using the platform Open API.

mod checkpoint;
#[cfg(feature = "updates")]
mod queue;
#[cfg(feature = "updates")]
mod read;

pub use checkpoint::OpenFileUploadCheckpoint;
#[cfg(feature = "updates")]
pub use queue::OpenFileQueue;
#[cfg(feature = "updates")]
pub(crate) use queue::OpenUploadRegistry;
#[cfg(feature = "updates")]
pub use read::OpenFileMetadata;

use bytes::Bytes;
use mp_contract::{
    MethodSpec, OpenFilesCompleteRequest, OpenFilesPresign, OpenFilesPresignRequest,
    OpenFilesPresignResponse,
};
use mp_kernel::ids::PublicIdKind;
use serde_json::value::RawValue;
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::{
    platform_error::{read_envelope, EnvelopeError},
    platform_http::{parse_origin, PlatformOrigin, PlatformReply},
    SdkError, SdkResult,
};

// The Open presign contract uses the server's default multipart size.
const PART_SIZE: usize = 8 * 1024 * 1024;
const MAX_PARTS: usize = 10_000;
const OPEN_PREFIX: &str = "/v1/open";
const COMPLETE_PREFIX: &str = "/v1/open/files/";
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// Transfers files through the platform Open API and a separate object storage transport.
pub struct OpenFileClient {
    issuer: PlatformOrigin,
    #[cfg(not(target_arch = "wasm32"))]
    storage: reqwest::Client,
}

#[cfg(feature = "updates")]
impl crate::app_session::AppSession {
    /// Checks whether this launch can open the application file interface.
    pub fn check_file_capability(&self) -> SdkResult<()> {
        self.require_capability("file").map(|_| ())
    }

    /// Uploads a platform file with the bound application's file.write grant.
    pub async fn upload_file(
        &self,
        filename: &str,
        content_type: &str,
        data: Bytes,
    ) -> SdkResult<String> {
        let sdk = self.require_capability("file")?;
        let lifetime = self.lifetime(&sdk)?;
        let client = OpenFileClient::new(sdk.auth_issuer().as_str())?;
        let operation = client.upload_with(
            filename,
            content_type,
            data,
            #[cfg(not(target_arch = "wasm32"))]
            sdk.runtime(),
            async |path, body| {
                let request_id = uuid::Uuid::now_v7().to_string();
                self.post_open_file(path, &request_id, body).await
            },
        );
        tokio::select! {
            biased;
            () = lifetime.ended() => lifetime.check().and(Err(SdkError::not_initialized())),
            result = operation => result,
        }
    }

    /// Runs a file request under the launch's current grant, including one credential refresh.
    async fn post_open_file(
        &self,
        path: &str,
        request_id: &str,
        body: Zeroizing<Vec<u8>>,
    ) -> SdkResult<Option<Box<RawValue>>> {
        self.with_app_access(&["file.write"], path, None, |sdk, url, bearer| {
            let body = body.clone();
            async move {
                let headers = [
                    ("authorization", bearer.as_str()),
                    ("content-type", "application/json"),
                    ("x-request-id", request_id),
                ];
                #[cfg(not(target_arch = "wasm32"))]
                let reply = sdk.auth().post(url, &headers, body, sdk.runtime()).await?;
                #[cfg(target_arch = "wasm32")]
                let reply = sdk.auth().post(url, &headers, body).await?;
                response_data(reply)
            }
        })
        .await
    }
}

impl OpenFileClient {
    /// Configures the Open API issuer and the redirect-free object transport.
    pub fn new(issuer: &str) -> SdkResult<Self> {
        let issuer = PlatformOrigin::new(parse_origin(issuer)?, None)?;
        #[cfg(not(target_arch = "wasm32"))]
        let storage = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .build()
            .map_err(|_| SdkError::config("could not configure object transfer transport"))?;
        Ok(Self {
            issuer,
            #[cfg(not(target_arch = "wasm32"))]
            storage,
        })
    }

    /// Uploads bytes with a file.write bearer and returns the completed platform file reference.
    pub async fn upload(
        &self,
        bearer: &str,
        filename: &str,
        content_type: &str,
        data: Bytes,
    ) -> SdkResult<String> {
        let authorization = authorization(bearer)?;
        #[cfg(not(target_arch = "wasm32"))]
        let runtime = current_runtime()?;
        self.upload_with(
            filename,
            content_type,
            data,
            #[cfg(not(target_arch = "wasm32"))]
            &runtime,
            async |path, body| {
                let request_id = uuid::Uuid::now_v7().to_string();
                self.authorized_post(
                    &authorization,
                    path,
                    &request_id,
                    body,
                    #[cfg(not(target_arch = "wasm32"))]
                    &runtime,
                )
                .await
            },
        )
        .await
    }

    /// Sends a platform request with an explicit, retry-stable request ID.
    async fn authorized_post(
        &self,
        authorization: &str,
        path: &str,
        request_id: &str,
        body: Zeroizing<Vec<u8>>,
        #[cfg(not(target_arch = "wasm32"))] runtime: &tokio::runtime::Handle,
    ) -> SdkResult<Option<Box<RawValue>>> {
        let mut url = self.issuer.url().clone();
        url.set_path(path);
        let headers = [
            ("authorization", authorization),
            ("content-type", "application/json"),
            ("x-request-id", request_id),
        ];
        #[cfg(not(target_arch = "wasm32"))]
        let reply = self.issuer.post(url, &headers, body, runtime).await?;
        #[cfg(target_arch = "wasm32")]
        let reply = self.issuer.post(url, &headers, body).await?;
        response_data(reply)
    }

    /// Presigns once, sends parts in receipt order, and completes only with a full receipt set.
    async fn upload_with(
        &self,
        filename: &str,
        content_type: &str,
        data: Bytes,
        #[cfg(not(target_arch = "wasm32"))] runtime: &tokio::runtime::Handle,
        mut post: impl AsyncFnMut(&str, Zeroizing<Vec<u8>>) -> SdkResult<Option<Box<RawValue>>>,
    ) -> SdkResult<String> {
        let (request, part_count) = file_request(filename, content_type, data.len())?;
        let presign = post(
            &format!("{OPEN_PREFIX}{}", OpenFilesPresign::PATH),
            encode(&request)?,
        )
        .await?;
        let plan: OpenFilesPresignResponse =
            serde_json::from_str(presign.ok_or_else(invalid_plan)?.get())
                .map_err(|_| invalid_plan())?;
        let file = complete_file_ref(&plan.complete_url)?;
        let part_urls = ordered_part_urls(plan.parts, part_count)?;
        let mut etags = Vec::with_capacity(part_count);
        for (index, url) in part_urls.into_iter().enumerate() {
            etags.push(
                self.put_part(
                    url,
                    part_bytes(&data, index),
                    #[cfg(not(target_arch = "wasm32"))]
                    runtime,
                )
                .await?,
            );
        }
        post(
            &plan.complete_url,
            encode(&OpenFilesCompleteRequest { etags })?,
        )
        .await?;
        tracing::debug!(parts = part_count, "completed Open API file upload");
        Ok(file.into())
    }

    /// Sends a signed part without the application bearer and reads its object receipt.
    #[cfg(not(target_arch = "wasm32"))]
    async fn put_part(
        &self,
        url: Url,
        data: Bytes,
        runtime: &tokio::runtime::Handle,
    ) -> SdkResult<String> {
        use tokio_util::task::AbortOnDropHandle;

        let request = self.storage.put(url).body(data);
        AbortOnDropHandle::new(runtime.spawn(async move {
            let reply = request
                .send()
                .await
                .map_err(|_| SdkError::network("object upload transport failed"))?;
            if !reply.status().is_success() {
                return Err(part_rejected());
            }
            let etag = reply
                .headers()
                .get(reqwest::header::ETAG)
                .and_then(|value| value.to_str().ok());
            part_receipt(etag)
        }))
        .await
        .map_err(|_| SdkError::network("object upload task stopped"))?
    }

    /// Sends a signed part with redirect and ambient browser credentials disabled.
    #[cfg(target_arch = "wasm32")]
    async fn put_part(&self, url: Url, data: Bytes) -> SdkResult<String> {
        use wasm_bindgen::JsCast;
        use wasm_bindgen_futures::JsFuture;
        use web_sys::{
            AbortController, ReferrerPolicy, Request, RequestCredentials, RequestInit,
            RequestRedirect, Response,
        };

        let abort = ObjectUploadAbort(AbortController::new().map_err(|_| part_rejected())?);
        let options = RequestInit::new();
        options.set_method("PUT");
        options.set_redirect(RequestRedirect::Error);
        options.set_credentials(RequestCredentials::Omit);
        options.set_referrer_policy(ReferrerPolicy::NoReferrer);
        options.set_signal(Some(&abort.0.signal()));
        let payload = js_sys::Uint8Array::from(data.as_ref());
        options.set_body(payload.as_ref());
        let request =
            Request::new_with_str_and_init(url.as_str(), &options).map_err(|_| part_rejected())?;
        let window = web_sys::window().ok_or_else(part_rejected)?;
        let reply = crate::time::timeout(
            REQUEST_TIMEOUT,
            JsFuture::from(window.fetch_with_request(&request)),
        )
        .await
        .map_err(|_| SdkError::timeout())?
        .map_err(|_| SdkError::network("object upload transport failed"))?
        .dyn_into::<Response>()
        .map_err(|_| part_rejected())?;
        if !reply.ok() {
            return Err(part_rejected());
        }
        part_receipt(reply.headers().get("etag").ok().flatten().as_deref())
    }
}

/// Validates upload source metadata and builds the original allocation request.
fn file_request(
    filename: &str,
    content_type: &str,
    size: usize,
) -> SdkResult<(OpenFilesPresignRequest, usize)> {
    let part_count = size.div_ceil(PART_SIZE);
    if filename.trim().is_empty()
        || filename.chars().any(char::is_control)
        || content_type.trim().is_empty()
        || content_type.chars().any(char::is_control)
        || !(1..=MAX_PARTS).contains(&part_count)
    {
        return Err(SdkError::invalid_input("invalid Open API file upload"));
    }
    Ok((
        OpenFilesPresignRequest {
            content_type: content_type.into(),
            filename: filename.into(),
            sha256: None,
            size: size as i64,
            upload_session_ref: None,
        },
        part_count,
    ))
}

/// Returns the declared bytes for a zero-based part of the plan.
fn part_bytes(data: &Bytes, index: usize) -> Bytes {
    let start = index * PART_SIZE;
    let end = start + (data.len() - start).min(PART_SIZE);
    data.slice(start..end)
}

/// Validates a bearer and keeps its transport representation in zeroizing memory.
fn authorization(bearer: &str) -> SdkResult<Zeroizing<String>> {
    if bearer.is_empty() || bearer.bytes().any(|byte| !byte.is_ascii_graphic()) {
        return Err(SdkError::auth("invalid file access bearer"));
    }
    Ok(Zeroizing::new(format!("Bearer {bearer}")))
}

/// Finds the runtime used by a standalone native file client.
#[cfg(not(target_arch = "wasm32"))]
fn current_runtime() -> SdkResult<tokio::runtime::Handle> {
    tokio::runtime::Handle::try_current()
        .map_err(|_| SdkError::config("open file upload requires a Tokio runtime"))
}

#[cfg(target_arch = "wasm32")]
struct ObjectUploadAbort(web_sys::AbortController);

#[cfg(target_arch = "wasm32")]
impl Drop for ObjectUploadAbort {
    /// Stops the browser request when its upload future is dropped.
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Encodes a generated request DTO for the platform JSON transport.
fn encode(request: &impl serde::Serialize) -> SdkResult<Zeroizing<Vec<u8>>> {
    serde_json::to_vec(request)
        .map(Zeroizing::new)
        .map_err(|_| SdkError::serialization("could not encode Open API file request"))
}

/// Retains the platform's rejection record and checks HTTP success before returning the payload.
fn response_data(reply: PlatformReply) -> SdkResult<Option<Box<RawValue>>> {
    match read_envelope(&reply.body, false) {
        Err(EnvelopeError::Rejected(record)) => Err(record.into()),
        Ok(data) if (200..300).contains(&reply.status) => Ok(data.map(ToOwned::to_owned)),
        _ => Err(SdkError::serialization("invalid Open API file response")),
    }
}

/// Accepts only a completion route on the configured issuer with a canonical file reference.
fn complete_file_ref(path: &str) -> SdkResult<&str> {
    let file = path
        .strip_prefix(COMPLETE_PREFIX)
        .and_then(|suffix| suffix.strip_suffix(":complete"))
        .ok_or_else(invalid_plan)?;
    PublicIdKind::File
        .decode(file)
        .map(|_| file)
        .ok_or_else(invalid_plan)
}

/// Rejects missing, duplicated or unsafe part URLs before handing off any object data.
fn ordered_part_urls(
    mut parts: Vec<mp_contract::OpenFilesPresignResponseParts>,
    count: usize,
) -> SdkResult<Vec<Url>> {
    if parts.len() != count {
        return Err(invalid_plan());
    }
    parts.sort_unstable_by_key(|part| part.n);
    parts
        .into_iter()
        .enumerate()
        .map(|(index, part)| {
            if part.n != (index + 1) as i64 {
                return Err(invalid_plan());
            }
            signed_part_url(&part.url)
        })
        .collect()
}

/// Validates an upload capability according to the shared object transport policy.
fn signed_part_url(value: &str) -> SdkResult<Url> {
    signed_object_url(value).ok_or_else(invalid_plan)
}

/// Allows HTTPS or loopback HTTP without embedded authentication or fragments.
fn signed_object_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    let loopback = match url.host() {
        Some(Host::Domain("localhost")) => true,
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https" || url.scheme() == "http" && loopback)
    {
        return None;
    }
    Some(url)
}

/// An unusable upload plan. Its signed URLs are kept out of error text.
fn invalid_plan() -> SdkError {
    SdkError::serialization("invalid Open API file upload plan")
}

/// An object upload failure without the signed URL or storage response body.
fn part_rejected() -> SdkError {
    SdkError::file_operation("object storage rejected the upload part")
}

/// Preserves the opaque part receipt as required by the completion endpoint.
fn part_receipt(value: Option<&str>) -> SdkResult<String> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| SdkError::file_operation("object storage did not return a part receipt"))
}
