//! Creates tenant-scoped multipart upload sessions.

use std::sync::Arc;

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::{AppError, ErrorCode},
    repository::{
        diesel_impl::upload_session::{NewUploadSession, UploadPurpose, UploadSessionRepository},
        RepositoryError,
    },
    storage::{ObjectKey, PresignedUrl, StorageBackend, MAX_MULTIPART_PARTS},
};

const MIB: u64 = 1024 * 1024;
const DEFAULT_PART_SIZE: u64 = 8 * MIB;
const MIN_PART_SIZE: u64 = 5 * MIB;
const MAX_PART_SIZE: u64 = 64 * MIB;
const MAX_PACKAGE_SIZE: u64 = 100_000_000;
const SESSION_TTL: TimeDelta = TimeDelta::hours(24);
const PART_URL_TTL_SECONDS: u64 = 60 * 60;

/// One upload and the size policy selected by the caller for its purpose.
pub struct CreateUploadSession {
    pub miniapp_id: Uuid,
    pub user_id: Option<Uuid>,
    pub file_id: Option<Uuid>,
    pub purpose: UploadPurpose,
    pub bucket: String,
    pub key: ObjectKey,
    pub content_type: Option<String>,
    pub total_size: u64,
    pub part_size: Option<u64>,
    /// Limit supplied by the trusted caller from the applicable plan or purpose policy.
    pub max_total_size: u64,
    pub sha256: Option<[u8; 32]>,
    pub meta: Map<String, Value>,
}

/// A signed PUT capability for one numbered part.
pub struct UploadPartUrl {
    pub part_number: i32,
    pub transfer: PresignedUrl,
}

/// The persisted session and its short-lived part URLs.
pub struct CreatedUploadSession {
    pub id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub parts: Vec<UploadPartUrl>,
}

/// Coordinates the multipart backend and PostgreSQL session repository.
#[derive(Clone)]
pub struct UploadSessionService {
    pool: DbPool,
    storage: Arc<dyn StorageBackend>,
}

impl UploadSessionService {
    /// Uses a shared storage backend and a database pool.
    pub fn new(pool: DbPool, storage: Arc<dyn StorageBackend>) -> Self {
        Self { pool, storage }
    }

    /// Starts the multipart upload and persists an open session.
    pub async fn create(
        &self,
        tenant_id: Uuid,
        mut request: CreateUploadSession,
    ) -> Result<CreatedUploadSession, AppError> {
        let part_size = request.part_size.unwrap_or(DEFAULT_PART_SIZE);
        if !(MIN_PART_SIZE..=MAX_PART_SIZE).contains(&part_size) {
            return Err(AppError::with_message(
                ErrorCode::InvalidParams,
                "part_size must be between 5 and 64 MiB",
            ));
        }
        if request.purpose == UploadPurpose::Package && request.total_size > MAX_PACKAGE_SIZE {
            return Err(AppError::with_message(
                ErrorCode::FileTooLarge,
                "package must not exceed 100 MB",
            ));
        }
        if request.total_size > request.max_total_size {
            let code = match request.purpose {
                UploadPurpose::Package => ErrorCode::PackageTooLarge,
                UploadPurpose::UserFile => ErrorCode::FileTooLargeForPlan,
                UploadPurpose::Sticker | UploadPurpose::Export => ErrorCode::FileTooLarge,
            };
            return Err(AppError::new(code));
        }
        let part_count = request.total_size.div_ceil(part_size);
        if part_count == 0 || !request.matches_scope(tenant_id) {
            return Err(AppError::new(ErrorCode::InvalidParams));
        }
        if part_count > MAX_MULTIPART_PARTS as u64 {
            return Err(AppError::new(ErrorCode::FileTooLarge));
        }

        tracing::debug!(target: "storage.upload_session", purpose = ?request.purpose,
            part_count, part_size, "starting multipart session");
        let service = self.clone();
        tokio::spawn(async move {
            let upload_id = service
                .storage
                .init_multipart(
                    &request.bucket,
                    request.key.as_str(),
                    request.content_type.as_deref(),
                )
                .await
                .map_err(|_| unavailable("init"))?;
            let created = service
                .sign_and_persist(
                    tenant_id,
                    &mut request,
                    part_size as i32,
                    part_count as i32,
                    &upload_id,
                )
                .await;
            if created.is_err()
                && service.storage.abort_multipart(&request.bucket, request.key.as_str(), &upload_id)
                    .await.is_err()
            {
                tracing::warn!(target: "storage.upload_session", "failed to abort an unpublished multipart session");
            }
            created
        })
        .await
        .map_err(|_| unavailable("create_task"))?
    }

    /// Signs every numbered part before publishing its database record.
    async fn sign_and_persist(
        &self,
        tenant_id: Uuid,
        request: &mut CreateUploadSession,
        part_size: i32,
        part_count: i32,
        upload_id: &str,
    ) -> Result<CreatedUploadSession, AppError> {
        let mut parts = Vec::with_capacity(part_count as usize);
        for part_number in 1..=part_count {
            let transfer = self
                .storage
                .generate_presigned_part_url(
                    &request.bucket,
                    request.key.as_str(),
                    upload_id,
                    part_number,
                    PART_URL_TTL_SECONDS,
                )
                .await
                .map_err(|_| unavailable("sign"))?;
            parts.push(UploadPartUrl {
                part_number,
                transfer,
            });
        }
        let mut meta = std::mem::take(&mut request.meta);
        meta.insert("bucket".into(), request.bucket.as_str().into());
        meta.insert("storage_key".into(), request.key.as_str().into());
        let draft = NewUploadSession {
            miniapp_id: request.miniapp_id,
            user_id: request.user_id,
            file_id: request.file_id,
            purpose: request.purpose,
            meta: Value::Object(meta),
            storage_upload_id: Some(upload_id.to_owned()),
            part_size,
            total_size: request.total_size as i64,
            sha256: request.sha256,
            expires_at: Utc::now() + SESSION_TTL,
        };
        let pool = self.pool.clone();
        let session = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            UploadSessionRepository::create(&mut conn, tenant_id, &draft)
        })
        .await
        .map_err(|_| unavailable("persist_task"))?
        .map_err(|_: RepositoryError| unavailable("persist"))?;
        tracing::debug!(target: "storage.upload_session", session_id = %session.id, part_count,
            "created multipart session");
        Ok(CreatedUploadSession {
            id: session.id,
            expires_at: session.data.expires_at,
            parts,
        })
    }
}

impl CreateUploadSession {
    /// Checks that a constructed object key belongs to the request's tenant and purpose.
    fn matches_scope(&self, tenant_id: Uuid) -> bool {
        let mut segments = self.key.as_str().split('/');
        let layout = match self.purpose {
            UploadPurpose::Package => "packages",
            UploadPurpose::UserFile | UploadPurpose::Sticker => "files",
            UploadPurpose::Export => "tmp",
        };
        segments.next() == Some(layout)
            && segments.next() == Some(tenant_id.to_string().as_str())
            && (self.purpose == UploadPurpose::Export
                || segments.next() == Some(self.miniapp_id.to_string().as_str()))
    }
}

/// Records the failed phase without writing signed URLs or provider credentials to logs.
fn unavailable(phase: &'static str) -> AppError {
    tracing::warn!(target: "storage.upload_session", phase, "multipart creation failed");
    AppError::new(ErrorCode::ServiceUnavailable)
}
