//! Selects a file backend and mounts the signed data plane for local and proxy modes.

use super::{
    create_storage_backend_with_signer,
    signing::{TransferClaims, TransferOperation, TransferSigner, TRANSFER_PATH},
    StorageBackend, StorageError,
};
use crate::config::{FileSystemConfig, StorageTransferConfig};
use actix_web::{error, http::header, web, Error, HttpResponse};
use futures_util::StreamExt;
use serde::Deserialize;
use std::sync::Arc;
use tokio_util::io::ReaderStream;

/// File backend and its HTTP transfer registration.
#[derive(Clone)]
pub struct FileStorage {
    backend: Arc<dyn StorageBackend>,
    signer: Option<Arc<TransferSigner>>,
    max_upload_bytes: u64,
}

impl FileStorage {
    /// Creates the selected backend with signed transfers when configured.
    pub fn new(
        filesystem: &FileSystemConfig,
        config: &StorageTransferConfig,
    ) -> Result<Self, StorageError> {
        let signer = TransferSigner::configured(config, filesystem)?.map(Arc::new);
        let backend = create_storage_backend_with_signer(filesystem, signer.clone());
        Ok(Self {
            backend,
            signer,
            max_upload_bytes: filesystem.upload.max_file_size,
        })
    }

    /// Returns the backend shared with file services and the transfer route.
    pub fn backend(&self) -> Arc<dyn StorageBackend> {
        self.backend.clone()
    }

    /// Mounts the signed data plane only when mp-server serves these links.
    pub fn configure_transfer(&self, cfg: &mut web::ServiceConfig) {
        if let Some(signer) = &self.signer {
            cfg.service(
                web::resource(TRANSFER_PATH)
                    .app_data(web::Data::new(TransferState {
                        signer: signer.clone(),
                        backend: self.backend.clone(),
                        max_upload_bytes: self.max_upload_bytes,
                    }))
                    .route(web::get().to(download))
                    .route(web::put().to(upload)),
            );
        }
    }
}

struct TransferState {
    signer: Arc<TransferSigner>,
    backend: Arc<dyn StorageBackend>,
    max_upload_bytes: u64,
}

#[derive(Deserialize)]
struct TransferQuery {
    ticket: Option<String>,
}

impl TransferState {
    /// Reads a verified capability scoped to the requested verb.
    fn authorize(&self, query: TransferQuery, method: &str) -> Result<TransferClaims, Error> {
        query
            .ticket
            .and_then(|ticket| self.signer.verify(&ticket, method))
            .ok_or_else(|| error::ErrorForbidden("invalid or expired storage transfer"))
    }
}

/// Streams a signed object as an attachment.
async fn download(
    state: web::Data<TransferState>,
    query: web::Query<TransferQuery>,
) -> Result<HttpResponse, Error> {
    let claim = state.authorize(query.into_inner(), "GET")?;
    let reader = state
        .backend
        .download_stream(&claim.bucket, &claim.key)
        .await
        .map_err(storage_error)?;
    tracing::debug!(target: "storage.transfer", "signed download stream opened");
    Ok(HttpResponse::Ok()
        .content_type("application/octet-stream")
        .insert_header((header::CONTENT_DISPOSITION, "attachment"))
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .insert_header(("x-content-type-options", "nosniff"))
        .streaming(ReaderStream::new(reader)))
}

/// Verifies the capability before consuming any upload bytes.
async fn upload(
    state: web::Data<TransferState>,
    query: web::Query<TransferQuery>,
    mut payload: web::Payload,
) -> Result<HttpResponse, Error> {
    let claim = state.authorize(query.into_inner(), "PUT")?;
    let mut data = Vec::new();
    while let Some(chunk) = payload.next().await {
        let chunk = chunk?;
        if data.len().saturating_add(chunk.len()) as u64 > state.max_upload_bytes {
            return Err(error::ErrorPayloadTooLarge(
                "storage transfer exceeds the upload limit",
            ));
        }
        data.extend_from_slice(&chunk);
    }

    let size = data.len();
    let mut response = HttpResponse::Ok();
    match claim.operation {
        TransferOperation::Upload => {
            state
                .backend
                .upload(&claim.bucket, &claim.key, data, None)
                .await
                .map_err(storage_error)?;
        }
        TransferOperation::Part { upload_id, number } => {
            let part = state
                .backend
                .upload_part(&claim.bucket, &claim.key, &upload_id, number, data)
                .await
                .map_err(storage_error)?;
            response.insert_header((header::ETAG, format!("\"{}\"", part.etag)));
        }
        TransferOperation::Download => {
            return Err(error::ErrorForbidden("invalid storage transfer"))
        }
    }
    tracing::debug!(target: "storage.transfer", size, "signed upload stored");
    Ok(response
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .finish())
}

/// Exposes only the protocol status for failed storage operations.
fn storage_error(error: StorageError) -> Error {
    match error {
        StorageError::NotFound(_) | StorageError::BucketNotFound(_) => {
            error::ErrorNotFound("storage object not found")
        }
        StorageError::PermissionDenied(_) => error::ErrorForbidden("storage transfer denied"),
        StorageError::ValidationError(_) => error::ErrorBadRequest("invalid storage transfer"),
        StorageError::MultipartError(_) | StorageError::PartNotFound { .. } => {
            error::ErrorConflict("multipart upload is unavailable")
        }
        _ => error::ErrorServiceUnavailable("storage transfer unavailable"),
    }
}
