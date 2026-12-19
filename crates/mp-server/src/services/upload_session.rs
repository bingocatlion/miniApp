//! Creates tenant-scoped multipart upload sessions.

use std::sync::Arc;

use chrono::{DateTime, TimeDelta, Utc};
use diesel::{Connection, PgConnection};
use mp_kernel::ids::PublicIdKind;
use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::runtime::Handle;
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::{AppError, ErrorCode, JsonApiError},
    idempotency::{store, IdempotencyCtx, TxOutcome},
    repository::{
        diesel_impl::upload_session::{
            NewUploadSession, UploadPurpose, UploadSession, UploadSessionRepository,
            UploadSessionState, COMPLETION_INTENT,
        },
        diesel_impl::TenantTx,
        RepositoryError,
    },
    services::file_quota::FileQuota,
    storage::{
        ObjectKey, PartInfo, PresignedUrl, StorageBackend, StorageError, MAX_MULTIPART_PARTS,
    },
};

const MIB: u64 = 1024 * 1024;
const DEFAULT_PART_SIZE: u64 = 8 * MIB;
const MIN_PART_SIZE: u64 = 5 * MIB;
const MAX_PART_SIZE: u64 = 64 * MIB;
const MAX_PACKAGE_SIZE: u64 = 100_000_000;
const SESSION_TTL: TimeDelta = TimeDelta::hours(24);
const PART_URL_TTL_SECONDS: u64 = 60 * 60;
const COMPLETION_REPLY: &str = "_mp_completion_reply";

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
#[derive(Serialize)]
pub struct UploadPartUrl {
    pub part_number: i32,
    pub transfer: PresignedUrl,
}

/// The persisted session and its short-lived part URLs.
#[derive(Serialize)]
pub struct CreatedUploadSession {
    pub id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub parts: Vec<UploadPartUrl>,
}

/// The application and optional user authorized to operate on a stored session.
#[derive(Clone, Copy)]
pub struct UploadSessionScope {
    pub tenant_id: Uuid,
    pub miniapp_id: Uuid,
    pub purpose: UploadPurpose,
    /// When set, only the file's owning user can operate on the session.
    pub user_id: Option<Uuid>,
}

/// The immutable metadata a caller must repeat when renewing its part URLs.
#[cfg(feature = "miniapp-sdk-oauth")]
pub(super) struct RenewUploadSession {
    pub id: Uuid,
    pub filename: String,
    pub content_type: String,
    pub total_size: u64,
    pub sha256: Option<[u8; 32]>,
}

/// The existing upload identity, fresh PUT capabilities and verified storage receipts.
#[cfg(feature = "miniapp-sdk-oauth")]
pub(super) struct RenewedUploadSession {
    pub id: Uuid,
    pub file_id: Uuid,
    pub parts: Vec<UploadPartUrl>,
    pub uploaded_parts: Vec<PartInfo>,
}

/// The verified object passed to the caller's transactional completion hook.
pub struct CompletedUpload {
    pub bucket: String,
    pub key: String,
    pub size: u64,
    pub etag: Option<String>,
}

/// Coordinates the multipart backend and PostgreSQL session repository.
#[derive(Clone)]
pub struct UploadSessionService {
    pool: DbPool,
    storage: Arc<dyn StorageBackend>,
}

/// The identifier used to lock a session before each phase of a storage operation.
#[derive(Clone, Copy)]
enum SessionLocator {
    Session(Uuid),
    File(Uuid),
}

impl SessionLocator {
    /// Parses the public address without accepting a session reference in its place.
    fn from_file_ref(reference: &str) -> Result<Self, JsonApiError> {
        PublicIdKind::File
            .decode(reference)
            .map(Uuid::from_u128)
            .map(Self::File)
            .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))
    }
}

impl UploadSessionService {
    /// Uses a shared storage backend and a database pool.
    pub fn new(pool: DbPool, storage: Arc<dyn StorageBackend>) -> Self {
        Self { pool, storage }
    }

    /// Completes an upload using the file reference returned to the Open API caller.
    pub async fn complete_file_by_ref<F>(
        &self,
        scope: UploadSessionScope,
        file_ref: &str,
        etags: Vec<String>,
        limit_bytes: u64,
        publish: F,
    ) -> Result<Value, JsonApiError>
    where
        F: FnOnce(
                &mut PgConnection,
                &UploadSession,
                &CompletedUpload,
            ) -> Result<Value, JsonApiError>
            + Send
            + 'static,
    {
        let locator = SessionLocator::from_file_ref(file_ref)?;
        self.complete_metered_file(scope, locator, etags, limit_bytes, publish)
            .await
    }

    /// Lets the Open service enforce both live quotas inside its publication savepoint.
    #[cfg(feature = "miniapp-sdk-oauth")]
    pub(super) async fn publish_file_by_ref<F>(
        &self,
        scope: UploadSessionScope,
        file_ref: &str,
        etags: Vec<String>,
        context: Option<IdempotencyCtx>,
        publish: F,
    ) -> Result<TxOutcome<Value>, JsonApiError>
    where
        F: FnOnce(
                &mut PgConnection,
                &UploadSession,
                &CompletedUpload,
            ) -> Result<Value, JsonApiError>
            + Send
            + 'static,
    {
        let locator = SessionLocator::from_file_ref(file_ref)?;
        self.complete_with_reply(scope, locator, etags, context, publish)
            .await
    }

    /// Completes a user file and meters the verified size against the caller's plan limit.
    pub async fn complete_file<F>(
        &self,
        scope: UploadSessionScope,
        id: Uuid,
        etags: Vec<String>,
        limit_bytes: u64,
        publish: F,
    ) -> Result<Value, JsonApiError>
    where
        F: FnOnce(
                &mut PgConnection,
                &UploadSession,
                &CompletedUpload,
            ) -> Result<Value, JsonApiError>
            + Send
            + 'static,
    {
        self.complete_metered_file(
            scope,
            SessionLocator::Session(id),
            etags,
            limit_bytes,
            publish,
        )
        .await
    }

    /// Applies the same file quota reservation to both completion entry points.
    async fn complete_metered_file<F>(
        &self,
        scope: UploadSessionScope,
        locator: SessionLocator,
        etags: Vec<String>,
        limit_bytes: u64,
        publish: F,
    ) -> Result<Value, JsonApiError>
    where
        F: FnOnce(
                &mut PgConnection,
                &UploadSession,
                &CompletedUpload,
            ) -> Result<Value, JsonApiError>
            + Send
            + 'static,
    {
        if scope.purpose != UploadPurpose::UserFile {
            return Err(JsonApiError::new(ErrorCode::InvalidParams));
        }
        self.complete_scoped(scope, locator, etags, move |conn, session, object| {
            FileQuota::reserve(
                conn,
                scope.tenant_id,
                scope.miniapp_id,
                object.size,
                limit_bytes,
            )?;
            publish(conn, session, object)
        })
        .await
    }

    /// Completes an upload and commits its business response with the terminal state.
    pub async fn complete<F>(
        &self,
        scope: UploadSessionScope,
        id: Uuid,
        etags: Vec<String>,
        publish: F,
    ) -> Result<Value, JsonApiError>
    where
        F: FnOnce(
                &mut PgConnection,
                &UploadSession,
                &CompletedUpload,
            ) -> Result<Value, JsonApiError>
            + Send
            + 'static,
    {
        self.complete_scoped(scope, SessionLocator::Session(id), etags, publish)
            .await
    }

    /// Looks up the same scoped session when preparing and finalizing the backend merge.
    async fn complete_scoped<F>(
        &self,
        scope: UploadSessionScope,
        locator: SessionLocator,
        etags: Vec<String>,
        publish: F,
    ) -> Result<Value, JsonApiError>
    where
        F: FnOnce(
                &mut PgConnection,
                &UploadSession,
                &CompletedUpload,
            ) -> Result<Value, JsonApiError>
            + Send
            + 'static,
    {
        match self
            .complete_with_reply(scope, locator, etags, None, publish)
            .await?
        {
            TxOutcome::Done(data) => Ok(data),
            _ => Err(operation_unavailable("unexpected_completion_replay")),
        }
    }

    /// Finalizes the provider merge under both the upload lock and the optional HTTP request lock.
    async fn complete_with_reply<F>(
        &self,
        scope: UploadSessionScope,
        locator: SessionLocator,
        etags: Vec<String>,
        context: Option<IdempotencyCtx>,
        publish: F,
    ) -> Result<TxOutcome<Value>, JsonApiError>
    where
        F: FnOnce(
                &mut PgConnection,
                &UploadSession,
                &CompletedUpload,
            ) -> Result<Value, JsonApiError>
            + Send
            + 'static,
    {
        let preparation_tags = etags.clone();
        let prepared = self
            .with_locked_session(scope, locator, move |service, rt, conn, session| {
                service.prepare_completion(rt, conn, session, &preparation_tags)
            })
            .await?;
        if let Some(reply) = prepared.filter(|_| context.is_none()) {
            return Ok(TxOutcome::Done(reply));
        }
        self.with_locked_session(scope, locator, move |service, rt, conn, session| {
            if let Some(outcome) = lock_replay(conn, context.as_ref())? {
                return Ok(Ok(outcome));
            }
            match service.finish_completion(rt, conn, session, &etags, publish)? {
                Ok(reply) => {
                    save_reply(conn, context.as_ref(), &reply)?;
                    Ok(Ok(TxOutcome::Done(reply)))
                }
                Err(error) => Ok(Err(error)),
            }
        })
        .await?
    }

    /// Reads the current part receipts and renews the missing PUTs under the session lock.
    #[cfg(feature = "miniapp-sdk-oauth")]
    pub(super) async fn renew_with_reply<T, F>(
        &self,
        scope: UploadSessionScope,
        request: RenewUploadSession,
        context: Option<IdempotencyCtx>,
        reply: F,
    ) -> Result<TxOutcome<T>, JsonApiError>
    where
        T: Serialize + Send + 'static,
        F: FnOnce(RenewedUploadSession) -> T + Send + 'static,
    {
        self.with_locked_session(
            scope,
            SessionLocator::Session(request.id),
            move |service, rt, conn, session| {
                if let Some(outcome) = lock_replay(conn, context.as_ref())? {
                    return Ok(outcome);
                }
                let response = reply(rt.block_on(service.renew_parts(&session, &request))?);
                save_reply(conn, context.as_ref(), &response)?;
                Ok(TxOutcome::Done(response))
            },
        )
        .await
    }

    /// Reuses the original storage upload and accepts only receipts for full planned parts.
    #[cfg(feature = "miniapp-sdk-oauth")]
    async fn renew_parts(
        &self,
        session: &UploadSession,
        request: &RenewUploadSession,
    ) -> Result<RenewedUploadSession, JsonApiError> {
        require_open(session)?;
        let data = &session.data;
        if u64::try_from(data.total_size).ok() != Some(request.total_size)
            || data.sha256 != request.sha256
            || data.meta["filename"].as_str() != Some(request.filename.as_str())
            || data.meta["content_type"].as_str() != Some(request.content_type.as_str())
        {
            return Err(JsonApiError::invalid_fields(&[(
                "upload_session_ref",
                "metadata_mismatch",
            )]));
        }
        let file_id = data
            .file_id
            .ok_or_else(|| operation_unavailable("file_id"))?;
        let part_size = u64::try_from(data.part_size)
            .ok()
            .filter(|size| *size > 0)
            .ok_or_else(|| operation_unavailable("part_size"))?;
        let part_count = request.total_size.div_ceil(part_size);
        if !(1..=MAX_MULTIPART_PARTS as u64).contains(&part_count) {
            return Err(operation_unavailable("part_count"));
        }
        let target = UploadTarget::from_session(session)?;
        let mut receipts = std::collections::HashMap::new();
        for part in self
            .storage
            .list_parts(target.bucket, target.key, target.upload_id)
            .await
            .map_err(completion_storage_error)?
        {
            if !(1..=part_count as i32).contains(&part.part_number)
                || receipts.insert(part.part_number, part).is_some()
            {
                return Err(operation_unavailable("invalid_part_list"));
            }
        }

        let mut renewed = RenewedUploadSession {
            id: session.id,
            file_id,
            parts: Vec::new(),
            uploaded_parts: Vec::new(),
        };
        for index in 0..part_count {
            let number = index as i32 + 1;
            let expected_size = (request.total_size - index * part_size).min(part_size);
            if let Some(part) = receipts.remove(&number).filter(|part| {
                part.size == expected_size && !part.etag.trim_matches('"').is_empty()
            }) {
                renewed.uploaded_parts.push(part);
                continue;
            }
            let ttl = (data.expires_at - Utc::now()).num_seconds();
            if ttl <= 0 {
                return Err(session_not_open());
            }
            let transfer = self
                .storage
                .generate_presigned_part_url(
                    target.bucket,
                    target.key,
                    target.upload_id,
                    number,
                    (ttl as u64).min(PART_URL_TTL_SECONDS),
                )
                .await
                .map_err(|_| operation_unavailable("refresh_part"))?;
            if transfer.expires_at > data.expires_at.timestamp() {
                return Err(operation_unavailable("part_expiry"));
            }
            renewed.parts.push(UploadPartUrl {
                part_number: number,
                transfer,
            });
        }
        require_open(session)?;
        tracing::debug!(target: "storage.upload_session", session_id = %session.id,
            pending_parts = renewed.parts.len(), present_parts = renewed.uploaded_parts.len(),
            "renewed multipart plan");
        Ok(renewed)
    }

    /// Cancels the backend upload and records the aborted state.
    pub async fn abort(&self, scope: UploadSessionScope, id: Uuid) -> Result<(), JsonApiError> {
        self.with_locked_session(scope, SessionLocator::Session(id), |service, runtime, conn, mut session| {
            match session.state {
                UploadSessionState::Aborted => return Ok(()),
                UploadSessionState::Open => {}
                _ => return Err(session_not_open().into()),
            }
            runtime.block_on(discard_open_upload(service.storage.as_ref(), &session))?;
            clear_completion_intent(&mut session);
            session.state = UploadSessionState::Aborted;
            UploadSessionRepository::save_locked(conn, &session)?;
            tracing::debug!(target: "storage.upload_session", session_id = %session.id, "aborted multipart session");
            Ok(())
        })
        .await
    }

    /// Runs a scoped operation against a row locked until its transaction concludes.
    async fn with_locked_session<T, F>(
        &self,
        scope: UploadSessionScope,
        locator: SessionLocator,
        operate: F,
    ) -> Result<T, JsonApiError>
    where
        T: Send + 'static,
        F: FnOnce(
                &Self,
                &Handle,
                &mut PgConnection,
                UploadSession,
            ) -> Result<T, UploadOperationError>
            + Send
            + 'static,
    {
        let service = self.clone();
        let runtime = Handle::current();
        tokio::task::spawn_blocking(move || {
            let mut conn = service
                .pool
                .get()
                .map_err(|_| UploadOperationError::Database)?;
            TenantTx::run_with(&mut conn, scope.tenant_id, |conn| {
                let row = match locator {
                    SessionLocator::Session(id) => {
                        UploadSessionRepository::find_locked(conn, scope.tenant_id, id)?
                    }
                    SessionLocator::File(id) => UploadSessionRepository::find_file_locked(
                        conn,
                        scope.tenant_id,
                        scope.miniapp_id,
                        id,
                    )?,
                };
                operate(&service, &runtime, conn, scope.authorize(row)?)
            })
        })
        .await
        .map_err(|_| operation_unavailable("locked_task"))?
        .map_err(UploadOperationError::into_api)
    }

    /// Saves the validated part receipts before any external merge can take place.
    fn prepare_completion(
        &self,
        runtime: &Handle,
        conn: &mut PgConnection,
        mut session: UploadSession,
        etags: &[String],
    ) -> Result<Option<Value>, UploadOperationError> {
        if let Some(reply) = completed_reply(&session)? {
            return Ok(Some(reply));
        }
        require_open(&session)?;
        let target = UploadTarget::from_session(&session)?;
        if let Some(parts) = completion_intent(&session)? {
            if runtime.block_on(self.object_exists(&target))? {
                validate_parts(&session, &parts, etags)?;
                return Ok(None);
            }
        } else if UploadSessionRepository::destination_reserved(
            conn,
            &session,
            target.bucket,
            target.key,
        )? || runtime.block_on(self.object_exists(&target))?
        {
            return Err(JsonApiError::new(ErrorCode::RequestConflict).into());
        }
        let parts = runtime.block_on(self.inspect_parts(&session, &target, etags))?;
        session.parts_done = parts.iter().map(|part| part.part_number).collect();
        session.data.meta[COMPLETION_INTENT] =
            serde_json::to_value(parts).map_err(|_| operation_unavailable("encode_intent"))?;
        UploadSessionRepository::save_locked(conn, &session)?;
        Ok(None)
    }

    /// Reconciles a prepared merge, runs business writes, and commits the replay response.
    fn finish_completion<F>(
        &self,
        runtime: &Handle,
        conn: &mut PgConnection,
        mut session: UploadSession,
        etags: &[String],
        publish: F,
    ) -> Result<Result<Value, JsonApiError>, UploadOperationError>
    where
        F: FnOnce(
            &mut PgConnection,
            &UploadSession,
            &CompletedUpload,
        ) -> Result<Value, JsonApiError>,
    {
        if let Some(reply) = completed_reply(&session)? {
            return Ok(Ok(reply));
        }
        require_open(&session)?;
        let target = UploadTarget::from_session(&session)?;
        let parts = completion_intent(&session)?
            .ok_or_else(|| JsonApiError::new(ErrorCode::FileUploadIncomplete))?;
        validate_parts(&session, &parts, etags)?;
        let parts_done = parts.iter().map(|part| part.part_number).collect();
        if !runtime.block_on(self.object_exists(&target))? {
            runtime
                .block_on(self.storage.complete_multipart(
                    target.bucket,
                    target.key,
                    target.upload_id,
                    parts,
                ))
                .map_err(completion_storage_error)?;
        }
        let object = match runtime.block_on(self.verify_completed_object(&session, &target)) {
            Ok(object) => object,
            Err(error)
                if matches!(
                    error.code,
                    ErrorCode::InvalidParams | ErrorCode::FileUploadIncomplete
                ) =>
            {
                clear_completion_intent(&mut session);
                UploadSessionRepository::save_locked(conn, &session)?;
                return Ok(Err(error));
            }
            Err(error) => return Err(error.into()),
        };
        let publication = if session.data.purpose == UploadPurpose::UserFile {
            // A quota rejection can commit cleanup only after undoing all publication writes.
            conn.transaction(|conn| {
                publish(conn, &session, &object).map_err(UploadOperationError::from)
            })
        } else {
            Ok(publish(conn, &session, &object)?)
        };
        let reply = match publication {
            Ok(reply) => reply,
            Err(UploadOperationError::Client(error))
                if matches!(
                    error.code,
                    ErrorCode::FileQuotaExceeded | ErrorCode::TenantQuotaExceeded
                ) =>
            {
                runtime.block_on(discard_object(self.storage.as_ref(), &target))?;
                clear_completion_intent(&mut session);
                session.state = UploadSessionState::Aborted;
                UploadSessionRepository::save_locked(conn, &session)?;
                return Ok(Err(error));
            }
            Err(error) => return Err(error),
        };
        clear_completion_intent(&mut session);
        session.data.meta[COMPLETION_REPLY] = reply.clone();
        session.parts_done = parts_done;
        session.state = UploadSessionState::Completed;
        UploadSessionRepository::save_locked(conn, &session)?;
        tracing::debug!(target: "storage.upload_session", session_id = %session.id, "completed multipart session");
        Ok(Ok(reply))
    }

    /// Checks whether the reserved object is visible to the backend.
    async fn object_exists(&self, target: &UploadTarget<'_>) -> Result<bool, JsonApiError> {
        self.storage
            .exists(target.bucket, target.key)
            .await
            .map_err(|_| operation_unavailable("check_destination"))
    }

    /// Looks up the provider's actual parts and checks the ordered receipt and declared size.
    async fn inspect_parts(
        &self,
        session: &UploadSession,
        target: &UploadTarget<'_>,
        etags: &[String],
    ) -> Result<Vec<PartInfo>, JsonApiError> {
        let mut parts = self
            .storage
            .list_parts(target.bucket, target.key, target.upload_id)
            .await
            .map_err(completion_storage_error)?;
        parts.sort_unstable_by_key(|part| part.part_number);
        validate_parts(session, &parts, etags)?;
        Ok(parts)
    }

    /// Verifies the merged object and discards it if size or the expected checksum differs.
    async fn verify_completed_object(
        &self,
        session: &UploadSession,
        target: &UploadTarget<'_>,
    ) -> Result<CompletedUpload, JsonApiError> {
        let metadata = self
            .storage
            .get_metadata(target.bucket, target.key)
            .await
            .map_err(|_| operation_unavailable("completed_metadata"))?;
        if Some(metadata.size) != u64::try_from(session.data.total_size).ok() {
            discard_object(self.storage.as_ref(), target).await?;
            return Err(JsonApiError::new(ErrorCode::FileUploadIncomplete));
        }
        if let Some(expected) = session.data.sha256 {
            let mut stream = self
                .storage
                .download_stream(target.bucket, target.key)
                .await
                .map_err(|_| operation_unavailable("download_checksum"))?;
            let mut digest = Sha256::new();
            let mut buffer = vec![0_u8; 64 * 1024];
            loop {
                let read = stream
                    .read(&mut buffer)
                    .await
                    .map_err(|_| operation_unavailable("read_checksum"))?;
                if read == 0 {
                    break;
                }
                digest.update(&buffer[..read]);
            }
            let actual: [u8; 32] = digest.finalize().into();
            if actual != expected {
                discard_object(self.storage.as_ref(), target).await?;
                return Err(JsonApiError::new(ErrorCode::InvalidParams)
                    .with_details(serde_json::json!({"reason":"sha256_mismatch"})));
            }
        }
        Ok(CompletedUpload {
            bucket: target.bucket.to_owned(),
            key: target.key.to_owned(),
            size: metadata.size,
            etag: metadata.etag,
        })
    }

    /// Starts the multipart upload and persists an open session.
    pub async fn create(
        &self,
        tenant_id: Uuid,
        request: CreateUploadSession,
    ) -> Result<CreatedUploadSession, AppError> {
        match self
            .create_with_reply(tenant_id, request, None, |session| session)
            .await?
        {
            TxOutcome::Done(session) => Ok(session),
            _ => Err(unavailable("unexpected_create_replay")),
        }
    }

    /// Commits a presign receipt with its session, and cancels any losing multipart allocation.
    pub(super) async fn create_with_reply<T, F>(
        &self,
        tenant_id: Uuid,
        mut request: CreateUploadSession,
        context: Option<IdempotencyCtx>,
        reply: F,
    ) -> Result<TxOutcome<T>, AppError>
    where
        T: Serialize + Send + 'static,
        F: FnOnce(CreatedUploadSession) -> T + Send + 'static,
    {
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
                    part_count as i32,
                    &upload_id,
                    context,
                    reply,
                )
                .await;
            if !matches!(&created, Ok(TxOutcome::Done(_)))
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
    async fn sign_and_persist<T, F>(
        &self,
        tenant_id: Uuid,
        request: &mut CreateUploadSession,
        part_count: i32,
        upload_id: &str,
        context: Option<IdempotencyCtx>,
        reply: F,
    ) -> Result<TxOutcome<T>, AppError>
    where
        T: Serialize + Send + 'static,
        F: FnOnce(CreatedUploadSession) -> T + Send + 'static,
    {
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
        meta.remove(COMPLETION_INTENT);
        meta.remove(COMPLETION_REPLY);
        meta.insert("bucket".into(), request.bucket.as_str().into());
        meta.insert("storage_key".into(), request.key.as_str().into());
        let draft = NewUploadSession {
            miniapp_id: request.miniapp_id,
            user_id: request.user_id,
            file_id: request.file_id,
            purpose: request.purpose,
            meta: Value::Object(meta),
            storage_upload_id: Some(upload_id.to_owned()),
            part_size: request.part_size.unwrap_or(DEFAULT_PART_SIZE) as i32,
            total_size: request.total_size as i64,
            sha256: request.sha256,
            expires_at: Utc::now() + SESSION_TTL,
        };
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            TenantTx::run_with(&mut conn, tenant_id, |conn| {
                if let Some(outcome) = lock_replay(conn, context.as_ref())? {
                    return Ok(outcome);
                }
                let session = UploadSessionRepository::create(conn, tenant_id, &draft)?;
                tracing::debug!(target: "storage.upload_session", session_id = %session.id, part_count,
                    "created multipart session");
                let data = reply(CreatedUploadSession { id: session.id, expires_at: session.data.expires_at, parts });
                save_reply(conn, context.as_ref(), &data)?;
                Ok(TxOutcome::Done(data))
            })
        })
        .await
        .map_err(|_| unavailable("persist_task"))?
        .map_err(|error: UploadOperationError| AppError::new(error.into_api().code))
    }
}

/// Locks the HTTP key only for upload callers that carry a request fingerprint.
fn lock_replay<T>(
    conn: &mut PgConnection,
    context: Option<&IdempotencyCtx>,
) -> Result<Option<TxOutcome<T>>, UploadOperationError> {
    let Some(context) = context else {
        return Ok(None);
    };
    Ok(store::lock_request(conn, context)?)
}

/// Saves the receipt before the tenant transaction commits its upload side effects.
fn save_reply<T: Serialize>(
    conn: &mut PgConnection,
    context: Option<&IdempotencyCtx>,
    value: &T,
) -> Result<(), UploadOperationError> {
    let Some(context) = context else {
        return Ok(());
    };
    if store::save_success(conn, context, value)? == store::InsertOutcome::Conflict {
        return Err(JsonApiError::new(ErrorCode::RequestConflict).into());
    }
    Ok(())
}

/// Separates API errors from database failures while the tenant transaction rolls back.
enum UploadOperationError {
    Client(JsonApiError),
    Database,
}

impl From<JsonApiError> for UploadOperationError {
    /// Preserves the action's response and any structured details.
    fn from(error: JsonApiError) -> Self {
        Self::Client(error)
    }
}

impl From<RepositoryError> for UploadOperationError {
    /// Keeps raw database errors out of the public response.
    fn from(_: RepositoryError) -> Self {
        Self::Database
    }
}

impl From<diesel::result::Error> for UploadOperationError {
    /// Handles transaction and commit failures through the same sanitized error.
    fn from(_: diesel::result::Error) -> Self {
        Self::Database
    }
}

impl UploadOperationError {
    /// Returns the error safe to use from an API handler.
    fn into_api(self) -> JsonApiError {
        match self {
            Self::Client(error) => error,
            Self::Database => operation_unavailable("locked_database"),
        }
    }
}

/// Reads a stored replay response without re-running business work.
fn completed_reply(session: &UploadSession) -> Result<Option<Value>, JsonApiError> {
    if session.state != UploadSessionState::Completed {
        return Ok(None);
    }
    session
        .data
        .meta
        .get(COMPLETION_REPLY)
        .filter(|_| !session.parts_done.is_empty())
        .cloned()
        .map(Some)
        .ok_or_else(|| operation_unavailable("missing_completion_reply"))
}

/// Retrieves the validated part receipts retained across a merge and commit.
fn completion_intent(session: &UploadSession) -> Result<Option<Vec<PartInfo>>, JsonApiError> {
    let Some(value) = session
        .data
        .meta
        .get(COMPLETION_INTENT)
        .filter(|_| !session.parts_done.is_empty())
    else {
        return Ok(None);
    };
    let parts: Vec<PartInfo> = serde_json::from_value(value.clone())
        .map_err(|_| operation_unavailable("decode_intent"))?;
    if parts
        .iter()
        .map(|part| part.part_number)
        .ne(session.parts_done.iter().copied())
    {
        return Err(operation_unavailable("invalid_intent"));
    }
    Ok(Some(parts))
}

/// Releases the destination after a known invalid or published object.
pub(crate) fn clear_completion_intent(session: &mut UploadSession) {
    if let Some(meta) = session.data.meta.as_object_mut() {
        meta.remove(COMPLETION_INTENT);
    }
    session.parts_done.clear();
}

/// Aborts the native upload and cleans up a merged object reserved by this open session.
pub(crate) async fn discard_open_upload(
    storage: &dyn StorageBackend,
    session: &UploadSession,
) -> Result<(), JsonApiError> {
    let owns_destination = completion_intent(session)?.is_some();
    if session.data.storage_upload_id.is_none() && !owns_destination {
        return Ok(());
    }
    let target = UploadTarget::from_session(session)?;
    storage
        .abort_multipart(target.bucket, target.key, target.upload_id)
        .await
        .map_err(|_| operation_unavailable("abort"))?;
    if owns_destination {
        discard_object(storage, &target).await?;
    }
    Ok(())
}

/// Deletes an object owned by the operation, allowing retries after successful deletion.
async fn discard_object(
    storage: &dyn StorageBackend,
    target: &UploadTarget<'_>,
) -> Result<(), JsonApiError> {
    match storage.delete(target.bucket, target.key).await {
        Ok(()) | Err(StorageError::NotFound(_)) => Ok(()),
        Err(_) => Err(operation_unavailable("discard_object")),
    }
}

impl UploadSessionScope {
    /// Resolves only sessions within the caller's application, purpose, and ownership scope.
    fn authorize(self, session: Option<UploadSession>) -> Result<UploadSession, JsonApiError> {
        session
            .filter(|session| {
                session.data.miniapp_id == self.miniapp_id
                    && session.data.purpose == self.purpose
                    && self
                        .user_id
                        .is_none_or(|user| session.data.user_id == Some(user))
            })
            .ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))
    }
}

/// The backend location and upload ID persisted at creation.
struct UploadTarget<'a> {
    bucket: &'a str,
    key: &'a str,
    upload_id: &'a str,
}

impl<'a> UploadTarget<'a> {
    /// Reads the backend identity from the trusted session row.
    fn from_session(session: &'a UploadSession) -> Result<Self, JsonApiError> {
        let meta = &session.data.meta;
        let (Some(bucket), Some(key), Some(upload_id)) = (
            meta["bucket"].as_str(),
            meta["storage_key"].as_str(),
            session.data.storage_upload_id.as_deref(),
        ) else {
            return Err(operation_unavailable("target"));
        };
        Ok(Self {
            bucket,
            key,
            upload_id,
        })
    }
}

/// Rejects operations on terminal or elapsed sessions.
fn require_open(session: &UploadSession) -> Result<(), JsonApiError> {
    if session.state == UploadSessionState::Open && Utc::now() < session.data.expires_at {
        Ok(())
    } else {
        Err(session_not_open())
    }
}

/// Matches the completed-upload contract for a terminal or elapsed session.
fn session_not_open() -> JsonApiError {
    JsonApiError::new(ErrorCode::InvalidParams)
        .with_details(serde_json::json!({"reason":"session_not_open"}))
}

/// Requires a contiguous part sequence, matching receipts, and the exact declared size.
fn validate_parts(
    session: &UploadSession,
    parts: &[PartInfo],
    etags: &[String],
) -> Result<(), JsonApiError> {
    let part_size = u64::try_from(session.data.part_size)
        .ok()
        .filter(|size| *size > 0)
        .ok_or_else(|| operation_unavailable("part_size"))?;
    let total = u64::try_from(session.data.total_size)
        .ok()
        .filter(|size| *size > 0)
        .ok_or_else(|| operation_unavailable("total_size"))?;
    let count = total.div_ceil(part_size);
    let part_total = parts
        .iter()
        .try_fold(0_u64, |sum, part| sum.checked_add(part.size));
    if parts.len() as u64 != count
        || parts.len() != etags.len()
        || part_total != Some(total)
        || parts
            .iter()
            .zip(etags)
            .enumerate()
            .any(|(index, (part, etag))| {
                part.part_number != index as i32 + 1
                    || part.etag.is_empty()
                    || part.etag.trim_matches('"') != etag.trim_matches('"')
            })
    {
        return Err(JsonApiError::new(ErrorCode::FileUploadIncomplete));
    }
    Ok(())
}

/// Keeps missing parts distinct from infrastructure errors without exposing provider details.
fn completion_storage_error(error: StorageError) -> JsonApiError {
    match error {
        StorageError::MultipartError(_)
        | StorageError::PartNotFound { .. }
        | StorageError::IncompleteParts { .. }
        | StorageError::PartReceiptMismatch
        | StorageError::NotFound(_) => JsonApiError::new(ErrorCode::FileUploadIncomplete),
        _ => operation_unavailable("storage"),
    }
}

/// Reports the failing phase without logging credentials, paths, or signed URLs.
fn operation_unavailable(phase: &'static str) -> JsonApiError {
    tracing::warn!(target: "storage.upload_session", phase, "multipart session operation failed");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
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
