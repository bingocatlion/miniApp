//! Authorized presigning for the Open API's user and client file uploads.

mod publication;
mod read;

use std::sync::Arc;

use diesel::{
    sql_types::{BigInt, Bool, Integer, Jsonb, Nullable, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_contract::{
    OpenFilesCompleteRequest, OpenFilesCompleteResponse, OpenFilesPresignRequest,
    OpenFilesPresignResponse, OpenFilesPresignResponseParts, OpenFilesPresignResponseUploadedParts,
};
use mp_kernel::ids::PublicIdKind;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    config::StorageModeConfig,
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    idempotency::{
        lookup::decide, store, Decision, Fingerprint, IdempotencyCtx, IdempotencyKey, TxOutcome,
    },
    repository::{
        diesel_impl::{
            sdk_token::userinfo::{
                active_issuer, load_file_access, FileAccessDenial, FileAccessScope,
            },
            subject_mapping::{SubjectMappingRepository, SubjectTarget},
            upload_session::UploadPurpose,
            TenantTx,
        },
        RepositoryError,
    },
    storage::{ObjectKey, StorageBackend},
    worker::Clock,
};

use super::{
    tenant_key::{TenantDerivationKey, TenantKeyService},
    upload_session::{
        CreateUploadSession, RenewUploadSession, UploadPartUrl, UploadSessionScope,
        UploadSessionService,
    },
};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// Applies the live authorization and plan to a platform file upload.
pub struct OpenFileUploadService {
    pool: DbPool,
    uploads: UploadSessionService,
    storage: Arc<dyn StorageBackend>,
    bucket: String,
    mode: StorageModeConfig,
    keys: Arc<TenantKeyService>,
    clock: Arc<dyn Clock>,
    base_domain: Option<String>,
}

struct UploadGrant {
    tenant: Uuid,
    app: Uuid,
    user: Option<Uuid>,
    principal: String,
    openid: Option<String>,
    max_size: u64,
}

impl UploadGrant {
    /// Targets only files the authorized principal can manage.
    fn session_scope(&self) -> UploadSessionScope {
        UploadSessionScope {
            tenant_id: self.tenant,
            miniapp_id: self.app,
            purpose: UploadPurpose::UserFile,
            user_id: self.user,
        }
    }

    /// Rejects any change in principal during authorization and HTTP replay lookup.
    fn require_identity(&self, context: Option<&IdempotencyCtx>) -> Result<(), JsonApiError> {
        if context.is_some_and(|context| {
            context.key.tenant_id != self.tenant || context.key.principal != self.principal
        }) {
            return Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
        }
        Ok(())
    }
}

/// The HTTP scope's normalized request identity and selected response locale.
pub(crate) struct OpenFileRequest {
    pub(crate) fingerprint: Fingerprint,
    pub(crate) message: String,
}

impl OpenFileRequest {
    /// Binds the HTTP key to the live OAuth application and principal.
    fn bind(self, grant: &UploadGrant) -> IdempotencyCtx {
        IdempotencyCtx {
            key: IdempotencyKey {
                tenant_id: grant.tenant,
                surface: "open".into(),
                principal: grant.principal.clone(),
                request_id: self.fingerprint.request_id,
            },
            request_hash: self.fingerprint.request_hash.to_vec(),
            message: self.message,
        }
    }
}

impl OpenFileUploadService {
    /// Configures the authority, tenant key and private storage selected by the serving process.
    pub fn new(
        pool: DbPool,
        storage: Arc<dyn StorageBackend>,
        bucket: String,
        mode: StorageModeConfig,
        keys: Arc<TenantKeyService>,
        clock: Arc<dyn Clock>,
        base_domain: Option<String>,
    ) -> Self {
        Self {
            uploads: UploadSessionService::new(pool.clone(), storage.clone()),
            pool,
            storage,
            bucket,
            mode,
            keys,
            clock,
            base_domain,
        }
    }

    /// Completes and publishes a file for the active Open API grant.
    pub async fn complete(
        &self,
        host: &str,
        digest: [u8; 32],
        file_ref: &str,
        request: OpenFilesCompleteRequest,
    ) -> Result<OpenFilesCompleteResponse, JsonApiError> {
        untracked(
            self.complete_with_request(host, digest, file_ref, request, None)
                .await?,
        )
    }

    /// Completes the upload with an optional HTTP idempotency record.
    pub(crate) async fn complete_with_request(
        &self,
        host: &str,
        digest: [u8; 32],
        file_ref: &str,
        request: OpenFilesCompleteRequest,
        identity: Option<OpenFileRequest>,
    ) -> Result<TxOutcome<OpenFilesCompleteResponse>, JsonApiError> {
        let grant = self.authorize(host, digest, None, None).await?;
        let context = identity.map(|identity| identity.bind(&grant));
        if let Some(outcome) = self.replay(context.as_ref()).await? {
            return Ok(outcome);
        }
        let mode = self.mode.clone();
        let clock = self.clock.clone();
        self.uploads
            .publish_file_by_ref(
                grant.session_scope(),
                file_ref,
                request.etags,
                context,
                move |conn, session, object| {
                    let verified = load_file_access(
                        conn,
                        grant.tenant,
                        &digest,
                        clock.now(),
                        FileAccessScope::Write,
                    )
                    .map_err(|_| unavailable())?
                    .map_err(access_error)?;
                    if verified.app != grant.app || verified.user != grant.user {
                        return Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
                    }
                    publication::publish(conn, session, object, mode)
                },
            )
            .await
    }

    /// Returns the multipart plan after checking the issuer, grant and request limits.
    pub async fn presign(
        &self,
        host: &str,
        digest: [u8; 32],
        input: OpenFilesPresignRequest,
    ) -> Result<OpenFilesPresignResponse, JsonApiError> {
        untracked(self.presign_with_request(host, digest, input, None).await?)
    }

    /// Presigns a file and binds the response to the verified HTTP request identity.
    pub(crate) async fn presign_with_request(
        &self,
        host: &str,
        digest: [u8; 32],
        input: OpenFilesPresignRequest,
        identity: Option<OpenFileRequest>,
    ) -> Result<TxOutcome<OpenFilesPresignResponse>, JsonApiError> {
        let context = if let Some(identity) = identity {
            let grant = self.authorize(host, digest, None, None).await?;
            let context = identity.bind(&grant);
            if let Some(outcome) = self.replay(Some(&context)).await? {
                return Ok(outcome);
            }
            Some(context)
        } else {
            None
        };
        let (size, sha256) = validate_input(&input)?;
        if let Some(reference) = input.upload_session_ref {
            let id = Uuid::parse_str(&reference)
                .ok()
                .filter(|id| id.to_string() == reference)
                .ok_or_else(|| {
                    JsonApiError::invalid_fields(&[("upload_session_ref", "invalid_value")])
                })?;
            let grant = self.authorize(host, digest, None, None).await?;
            grant.require_identity(context.as_ref())?;
            return self
                .uploads
                .renew_with_reply(
                    grant.session_scope(),
                    RenewUploadSession {
                        id,
                        filename: input.filename,
                        content_type: input.content_type,
                        total_size: size,
                        sha256,
                    },
                    context,
                    |upload| {
                        let reference = PublicIdKind::File.encode(upload.file_id.as_u128());
                        OpenFilesPresignResponse {
                            upload_session_ref: upload.id.to_string(),
                            parts: response_parts(upload.parts),
                            complete_url: complete_url(&reference),
                            uploaded_parts: Some(
                                upload
                                    .uploaded_parts
                                    .into_iter()
                                    .map(|part| OpenFilesPresignResponseUploadedParts {
                                        n: i64::from(part.part_number),
                                        etag: part.etag,
                                    })
                                    .collect(),
                            ),
                        }
                    },
                )
                .await;
        }
        let requested = Some((input.content_type.as_str(), size));
        let mut grant = self.authorize(host, digest, requested, None).await?;
        if grant.user.is_some() {
            let key = self
                .keys
                .get_or_init(grant.tenant)
                .await
                .map_err(|_| unavailable())?;
            grant = self
                .authorize(host, digest, requested, Some((grant.tenant, key)))
                .await?;
        }
        grant.require_identity(context.as_ref())?;
        let owner = match (grant.user, grant.openid.as_deref()) {
            (None, _) => "_app",
            (Some(_), Some(openid)) => openid,
            (Some(_), None) => return Err(unavailable()),
        };
        let id = Uuid::now_v7();
        let reference = PublicIdKind::File.encode(id.as_u128());
        let object_key = ObjectKey::user_file(grant.tenant, grant.app, owner, &reference)
            .map_err(|_| unavailable())?;
        self.uploads
            .create_with_reply(
                grant.tenant,
                CreateUploadSession {
                    miniapp_id: grant.app,
                    user_id: grant.user,
                    file_id: Some(id),
                    purpose: UploadPurpose::UserFile,
                    bucket: self.bucket.clone(),
                    key: object_key,
                    content_type: Some(input.content_type.clone()),
                    total_size: size,
                    part_size: None,
                    max_total_size: grant.max_size,
                    sha256,
                    meta: [
                        ("filename".into(), input.filename.into()),
                        ("content_type".into(), input.content_type.into()),
                    ]
                    .into_iter()
                    .collect(),
                },
                context,
                move |upload| OpenFilesPresignResponse {
                    upload_session_ref: upload.id.to_string(),
                    parts: response_parts(upload.parts),
                    complete_url: complete_url(&reference),
                    uploaded_parts: None,
                },
            )
            .await
            .map_err(|error| JsonApiError::new(error.code))
    }

    /// Replays a committed response before allocating storage, after live authorization.
    async fn replay<T: Send + 'static>(
        &self,
        context: Option<&IdempotencyCtx>,
    ) -> Result<Option<TxOutcome<T>>, JsonApiError> {
        let Some(context) = context.cloned() else {
            return Ok(None);
        };
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            TenantTx::run(&mut conn, context.key.tenant_id, |conn| {
                let stored = store::find(conn, &context.key, chrono::Utc::now())?;
                Ok(match decide(stored, &context.request_hash) {
                    Decision::Execute => None,
                    Decision::Conflict => Some(TxOutcome::Conflict),
                    Decision::Replay(stored) => Some(TxOutcome::Replay(stored)),
                })
            })
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())
    }

    /// Rechecks the grant in the same tenant transaction as any pairwise subject allocation.
    async fn authorize(
        &self,
        host: &str,
        digest: [u8; 32],
        requested: Option<(&str, u64)>,
        identity_key: Option<(Uuid, TenantDerivationKey)>,
    ) -> Result<UploadGrant, JsonApiError> {
        let pool = self.pool.clone();
        let host = host.to_owned();
        let base_domain = self.base_domain.clone();
        let requested = requested.map(|(content_type, size)| (content_type.to_owned(), size));
        let clock = self.clock.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            let Some(tenant) = active_issuer(&mut conn, &host, base_domain.as_deref())? else {
                return Ok(Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked)));
            };
            if identity_key.as_ref().is_some_and(|(id, _)| *id != tenant) {
                return Ok(Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked)));
            }
            TenantTx::run(&mut conn, tenant, |conn| {
                let access = match load_file_access(conn, tenant, &digest, clock.now(), FileAccessScope::Write)? {
                    Ok(access) => access,
                    Err(denial) => return Ok(Err(access_error(denial))),
                };
                let policy = UploadPolicy::load(conn, tenant, access.app)?;
                let limits = match policy.check_scope().and_then(|()| match requested {
                    Some((content_type, size)) => policy.check(&content_type, size),
                    None => policy.file_size_limit(),
                }) {
                    Ok(max_size) => max_size,
                    Err(error) => return Ok(Err(error)),
                };
                let openid = if let (Some(user), Some((_, key))) = (access.user, identity_key) {
                    Some(SubjectMappingRepository::get_or_create(
                        conn, tenant, user, SubjectTarget::Miniapp(access.app), key.expose(),
                    )?)
                } else {
                    None
                };
                let principal = match access.user {
                    Some(user) => format!("u:{}:{user}", access.app),
                    None => format!("c:{}:{}", access.app, access.client_id),
                };
                Ok(Ok(UploadGrant { tenant, app: access.app, user: access.user, principal, openid, max_size: limits }))
            })
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|error: RepositoryError| {
            tracing::warn!(kind = ?std::mem::discriminant(&error), "Open file upload authority unavailable");
            unavailable()
        })?
    }
}

/// Maps storage capabilities to the public numbered PUT plan.
fn response_parts(parts: Vec<UploadPartUrl>) -> Vec<OpenFilesPresignResponseParts> {
    parts
        .into_iter()
        .map(|part| OpenFilesPresignResponseParts {
            n: i64::from(part.part_number),
            url: part.transfer.url,
        })
        .collect()
}

/// Builds the completion URL using the original public file reference.
fn complete_url(reference: &str) -> String {
    format!("/v1/open/files/{reference}:complete")
}

/// An in-process caller has no HTTP replay record.
fn untracked<T>(outcome: TxOutcome<T>) -> Result<T, JsonApiError> {
    match outcome {
        TxOutcome::Done(value) => Ok(value),
        _ => Err(unavailable()),
    }
}

#[derive(QueryableByName)]
struct UploadPolicy {
    #[diesel(sql_type = Integer)]
    max_file_mb: i32,
    #[diesel(sql_type = Integer)]
    file_quota_gb: i32,
    #[diesel(sql_type = BigInt)]
    used_bytes: i64,
    #[diesel(sql_type = Nullable<Jsonb>)]
    content_types: Option<Value>,
    #[diesel(sql_type = Bool)]
    scope_available: bool,
}

impl UploadPolicy {
    /// Reads the restricted app file policy within the authenticated tenant transaction.
    fn load(conn: &mut PgConnection, tenant: Uuid, app: Uuid) -> Result<Self, RepositoryError> {
        diesel::sql_query("SELECT * FROM mp_file.open_upload_policy($1,$2)")
            .bind::<SqlUuid, _>(tenant)
            .bind::<SqlUuid, _>(app)
            .get_result(conn)
            .optional()?
            .ok_or_else(|| RepositoryError::NotFound("active tenant file upload policy".into()))
    }

    /// Checks plan, MIME type and advisory budget before allocating any object storage state.
    fn check(&self, content_type: &str, size: u64) -> Result<u64, JsonApiError> {
        let max_size = self.file_size_limit()?;
        if size > max_size {
            return Err(JsonApiError::new(ErrorCode::FileTooLargeForPlan));
        }
        let allowed = self
            .content_types
            .as_ref()
            .and_then(Value::as_array)
            .ok_or_else(unavailable)?;
        if !allowed.iter().all(Value::is_string) {
            return Err(unavailable());
        }
        if !allowed.iter().any(|mime| {
            mime.as_str()
                .is_some_and(|allowed| allowed.eq_ignore_ascii_case(content_type))
        }) {
            return Err(JsonApiError::new(ErrorCode::FileTypeNotAllowed));
        }
        let limit = self.app_quota_limit()?;
        let used = u64::try_from(self.used_bytes).map_err(|_| unavailable())?;
        let left = limit.saturating_sub(used);
        if size > left {
            return Err(JsonApiError::new(ErrorCode::FileQuotaExceeded)
                .with_details(json!({"left_bytes": left})));
        }
        Ok(max_size)
    }

    /// Checks the plan and scope catalog for file-write access.
    fn check_scope(&self) -> Result<(), JsonApiError> {
        self.scope_available
            .then_some(())
            .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthInsufficientScope))
    }

    /// Converts the plan's file size ceiling into bytes.
    fn file_size_limit(&self) -> Result<u64, JsonApiError> {
        u64::try_from(self.max_file_mb)
            .map(|size| size * MIB)
            .map_err(|_| unavailable())
    }

    /// Converts the plan's per-application storage quota into bytes.
    fn app_quota_limit(&self) -> Result<u64, JsonApiError> {
        u64::try_from(self.file_quota_gb)
            .map(|size| size * GIB)
            .map_err(|_| unavailable())
    }
}

/// Checks the storage metadata widths and decodes the optional SHA-256 value.
fn validate_input(
    input: &OpenFilesPresignRequest,
) -> Result<(u64, Option<[u8; 32]>), JsonApiError> {
    let size = u64::try_from(input.size)
        .ok()
        .filter(|size| *size > 0)
        .ok_or_else(|| JsonApiError::invalid_fields(&[("size", "invalid_value")]))?;
    if input.filename.trim().is_empty()
        || input.filename.chars().count() > 255
        || input.filename.chars().any(char::is_control)
    {
        return Err(JsonApiError::invalid_fields(&[(
            "filename",
            "invalid_value",
        )]));
    }
    if input.content_type.is_empty()
        || input.content_type.len() > 100
        || !input
            .content_type
            .bytes()
            .all(|byte| byte.is_ascii_graphic())
    {
        return Err(JsonApiError::new(ErrorCode::FileTypeNotAllowed));
    }
    let sha256 = input
        .sha256
        .as_deref()
        .map(|text| {
            let mut bytes = [0; 32];
            hex::decode_to_slice(text, &mut bytes)
                .map_err(|_| JsonApiError::invalid_fields(&[("sha256", "invalid_value")]))?;
            Ok(bytes)
        })
        .transpose()?;
    Ok((size, sha256))
}

/// Maps OAuth failures to the platform error fields used by SDK retry handling.
fn access_error(error: FileAccessDenial) -> JsonApiError {
    JsonApiError::new(match error {
        FileAccessDenial::Revoked => ErrorCode::OAuthTokenRevoked,
        FileAccessDenial::Expired => ErrorCode::TokenExpired,
        FileAccessDenial::Scope => ErrorCode::OAuthInsufficientScope,
    })
}

/// Reports failed policy dependencies without exposing credentials or storage endpoints.
fn unavailable() -> JsonApiError {
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
