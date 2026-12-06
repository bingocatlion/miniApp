//! Reads published files through the bound application's Open API grants.

use mp_contract::{MethodSpec, OpenFilesGet};
use mp_kernel::ids::PublicIdKind;

use crate::{
    app_session::AppSession, facade::MpSdk, platform_http::PlatformReply, SdkError, SdkResult,
};

use super::{response_data, OPEN_PREFIX};
use std::sync::Arc;
use zeroize::Zeroizing;

#[cfg(not(target_arch = "wasm32"))]
use mp_contract::OpenFilesDownload;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use tokio::io::AsyncWriteExt;

#[cfg(not(target_arch = "wasm32"))]
use super::{signed_object_url, OpenFileClient};

/// Metadata for a published file visible to the current app.
#[derive(Debug, PartialEq, Eq, serde::Deserialize)]
pub struct OpenFileMetadata {
    pub file_ref: String,
    pub filename: String,
    pub size: u64,
    pub content_type: String,
    pub created_at: String,
}

impl AppSession {
    /// Reads file metadata with the current app's file.read grant.
    pub async fn file_metadata(&self, file_ref: &str) -> SdkResult<OpenFileMetadata> {
        self.require_capability("file")?;
        let path = file_read_path::<OpenFilesGet>(file_ref)?;
        let metadata = self
            .with_app_access(&["file.read"], &path, None, get_file_metadata)
            .await?;
        if metadata.file_ref != file_ref {
            return Err(invalid_metadata());
        }
        Ok(metadata)
    }

    /// Downloads a complete object to a private sibling of the host's destination,
    /// then atomically replaces the destination. The parent directory must exist.
    #[cfg(not(target_arch = "wasm32"))]
    #[expect(
        clippy::manual_async_fn,
        reason = "The public signature explicitly promises a Send future"
    )]
    pub fn download_file_to_path<'a>(
        &'a self,
        file_ref: &'a str,
        destination: &'a Path,
    ) -> impl std::future::Future<Output = SdkResult<OpenFileMetadata>> + Send + 'a {
        async move {
            use tokio_util::task::AbortOnDropHandle;

            let sdk = self.require_capability("file")?;
            let lifetime = self.lifetime(&sdk)?;
            let parent = destination
                .parent()
                .filter(|_| destination.file_name().is_some())
                .ok_or_else(destination_error)?;
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            let metadata = self.file_metadata(file_ref).await?;
            let url = self.signed_download_url(file_ref).await?;
            let client = OpenFileClient::new(sdk.auth_issuer().as_str())?;
            let request = client.storage.get(url);
            let parent = parent.to_owned();
            let size = metadata.size;
            let transfer = AbortOnDropHandle::new(
                sdk.runtime()
                    .spawn(async move { stage_download(request, &parent, size).await }),
            );
            let staged = tokio::select! {
                biased;
                () = lifetime.ended() => return lifetime.check().and(Err(SdkError::not_initialized())),
                result = transfer => result.map_err(|_| download_transport_error())??,
            };
            lifetime.check()?;
            staged
                .persist(destination)
                .map_err(|_| destination_error())?;
            tracing::debug!(bytes = metadata.size, "published Open API file download");
            Ok(metadata)
        }
    }

    /// Obtains one validated object capability without allowing the issuer client to follow it.
    #[cfg(not(target_arch = "wasm32"))]
    async fn signed_download_url(&self, file_ref: &str) -> SdkResult<url::Url> {
        let path = file_read_path::<OpenFilesDownload>(file_ref)?;
        self.with_app_access(&["file.read"], &path, None, get_file_download)
            .await
    }
}

/// Decodes file metadata inside the credential retry boundary.
async fn get_file_metadata(
    sdk: Arc<MpSdk>,
    url: url::Url,
    bearer: Zeroizing<String>,
) -> SdkResult<OpenFileMetadata> {
    let reply = get_file_response(sdk, url, bearer).await?;
    let data = response_data(reply)?.ok_or_else(invalid_metadata)?;
    serde_json::from_str(data.get()).map_err(|_| invalid_metadata())
}

/// Decodes one signed redirect while still allowing an expired bearer to refresh once.
#[cfg(not(target_arch = "wasm32"))]
async fn get_file_download(
    sdk: Arc<MpSdk>,
    url: url::Url,
    bearer: Zeroizing<String>,
) -> SdkResult<url::Url> {
    let reply = get_file_response(sdk, url, bearer).await?;
    if reply.status != 302 {
        response_data(reply)?;
        return Err(invalid_redirect());
    }
    reply
        .location
        .as_ref()
        .and_then(|location| signed_object_url(location))
        .ok_or_else(invalid_redirect)
}

/// Reads from the configured issuer using the current application bearer.
async fn get_file_response(
    sdk: Arc<MpSdk>,
    url: url::Url,
    bearer: Zeroizing<String>,
) -> SdkResult<PlatformReply> {
    let headers = [("authorization", bearer.as_str())];
    #[cfg(not(target_arch = "wasm32"))]
    return sdk.auth().get(url, &headers, sdk.runtime()).await;
    #[cfg(target_arch = "wasm32")]
    sdk.auth().get(url, &headers).await
}

/// Substitutes a canonical file reference into the declared Open API route.
fn file_read_path<M: MethodSpec>(file_ref: &str) -> SdkResult<String> {
    PublicIdKind::File
        .decode(file_ref)
        .ok_or_else(|| SdkError::invalid_input("invalid Open file reference"))?;
    Ok(format!(
        "{OPEN_PREFIX}{}",
        M::PATH.replace("{file}", file_ref)
    ))
}

/// Streams the exact advertised object length into an automatically cleaned staging file.
#[cfg(not(target_arch = "wasm32"))]
async fn stage_download(
    request: reqwest::RequestBuilder,
    parent: &Path,
    mut remaining: u64,
) -> SdkResult<tempfile::TempPath> {
    let mut reply = request
        .send()
        .await
        .map_err(|_| download_transport_error())?;
    if reply.status() != reqwest::StatusCode::OK {
        return Err(SdkError::file_operation(
            "object storage rejected the download",
        ));
    }
    if reply
        .content_length()
        .is_some_and(|length| length != remaining)
    {
        return Err(length_mismatch());
    }
    let parent = parent.to_owned();
    let (file, path) = tokio::task::spawn_blocking(move || tempfile::NamedTempFile::new_in(parent))
        .await
        .map_err(|_| destination_error())?
        .map_err(|_| destination_error())?
        .into_parts();
    let mut file = tokio::fs::File::from_std(file);
    while let Some(chunk) = reply
        .chunk()
        .await
        .map_err(|_| download_transport_error())?
    {
        remaining = remaining
            .checked_sub(chunk.len() as u64)
            .ok_or_else(length_mismatch)?;
        file.write_all(&chunk)
            .await
            .map_err(|_| destination_error())?;
    }
    if remaining != 0 {
        return Err(length_mismatch());
    }
    file.sync_all().await.map_err(|_| destination_error())?;
    drop(file);
    Ok(path)
}

/// Reports malformed metadata without copying the response into diagnostics.
fn invalid_metadata() -> SdkError {
    SdkError::serialization("invalid Open API file metadata")
}

/// Reports an invalid object redirect without exposing its capability URL.
#[cfg(not(target_arch = "wasm32"))]
fn invalid_redirect() -> SdkError {
    SdkError::serialization("invalid Open API file download redirect")
}

/// Reports an inaccessible local destination without exposing its path.
#[cfg(not(target_arch = "wasm32"))]
fn destination_error() -> SdkError {
    SdkError::file_operation("could not write Open API file download to destination")
}

/// Reports object transport failures without exposing the signed URL.
#[cfg(not(target_arch = "wasm32"))]
fn download_transport_error() -> SdkError {
    SdkError::network("object download transport failed")
}

/// Reports an incomplete or oversized object before publication.
#[cfg(not(target_arch = "wasm32"))]
fn length_mismatch() -> SdkError {
    SdkError::file_operation("object size did not match Open API file metadata")
}
