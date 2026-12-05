//! Authorized presigning for the Open API's user and client file uploads.

use std::sync::Arc;

use diesel::{
    sql_types::{BigInt, Bool, Integer, Jsonb, Nullable, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_contract::{
    OpenFilesPresignRequest, OpenFilesPresignResponse, OpenFilesPresignResponseParts,
};
use mp_kernel::ids::PublicIdKind;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::{
            sdk_token::userinfo::{active_issuer, load_file_access, FileAccessDenial},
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
    upload_session::{CreateUploadSession, UploadSessionService},
};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// Applies the live authorization and plan to a platform file upload.
pub struct OpenFileUploadService {
    pool: DbPool,
    uploads: UploadSessionService,
    bucket: String,
    keys: Arc<TenantKeyService>,
    clock: Arc<dyn Clock>,
    base_domain: Option<String>,
}

struct UploadGrant {
    tenant: Uuid,
    app: Uuid,
    user: Option<Uuid>,
    openid: Option<String>,
    max_size: u64,
}

impl OpenFileUploadService {
    /// Configures the authority, tenant key and private storage selected by the serving process.
    pub fn new(
        pool: DbPool,
        storage: Arc<dyn StorageBackend>,
        bucket: String,
        keys: Arc<TenantKeyService>,
        clock: Arc<dyn Clock>,
        base_domain: Option<String>,
    ) -> Self {
        Self {
            uploads: UploadSessionService::new(pool.clone(), storage),
            pool,
            bucket,
            keys,
            clock,
            base_domain,
        }
    }

    /// Returns the multipart plan after checking the issuer, grant and request limits.
    pub async fn presign(
        &self,
        host: &str,
        digest: [u8; 32],
        input: OpenFilesPresignRequest,
    ) -> Result<OpenFilesPresignResponse, JsonApiError> {
        let (size, sha256) = validate_input(&input)?;
        let mut grant = self
            .authorize(host, digest, &input.content_type, size, None)
            .await?;
        if grant.user.is_some() {
            let key = self
                .keys
                .get_or_init(grant.tenant)
                .await
                .map_err(|_| unavailable())?;
            grant = self
                .authorize(
                    host,
                    digest,
                    &input.content_type,
                    size,
                    Some((grant.tenant, key)),
                )
                .await?;
        }
        let owner = match (grant.user, grant.openid.as_deref()) {
            (None, _) => "_app",
            (Some(_), Some(openid)) => openid,
            (Some(_), None) => return Err(unavailable()),
        };
        let id = Uuid::now_v7();
        let reference = PublicIdKind::File.encode(id.as_u128());
        let object_key = ObjectKey::user_file(grant.tenant, grant.app, owner, &reference)
            .map_err(|_| unavailable())?;
        let upload = self
            .uploads
            .create(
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
            )
            .await
            .map_err(|error| JsonApiError::new(error.code))?;

        Ok(OpenFilesPresignResponse {
            upload_session_ref: upload.id.to_string(),
            parts: upload
                .parts
                .into_iter()
                .map(|part| OpenFilesPresignResponseParts {
                    n: i64::from(part.part_number),
                    url: part.transfer.url,
                })
                .collect(),
            complete_url: format!("/v1/open/files/{reference}:complete"),
        })
    }

    /// Rechecks the grant in the same tenant transaction as any pairwise subject allocation.
    async fn authorize(
        &self,
        host: &str,
        digest: [u8; 32],
        content_type: &str,
        size: u64,
        identity_key: Option<(Uuid, TenantDerivationKey)>,
    ) -> Result<UploadGrant, JsonApiError> {
        let pool = self.pool.clone();
        let host = host.to_owned();
        let base_domain = self.base_domain.clone();
        let content_type = content_type.to_owned();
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
                let access = match load_file_access(conn, tenant, &digest, clock.now())? {
                    Ok(access) => access,
                    Err(denial) => return Ok(Err(access_error(denial))),
                };
                let limits = match UploadPolicy::load(conn, tenant, access.app)?
                    .check(&content_type, size) {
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
                Ok(Ok(UploadGrant { tenant, app: access.app, user: access.user, openid, max_size: limits }))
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
    fn check(self, content_type: &str, size: u64) -> Result<u64, JsonApiError> {
        if !self.scope_available {
            return Err(JsonApiError::new(ErrorCode::OAuthInsufficientScope));
        }
        let max_size = u64::try_from(self.max_file_mb).map_err(|_| unavailable())? * MIB;
        if size > max_size {
            return Err(JsonApiError::new(ErrorCode::FileTooLargeForPlan));
        }
        let allowed: Vec<String> =
            serde_json::from_value(self.content_types.ok_or_else(unavailable)?)
                .map_err(|_| unavailable())?;
        if !allowed
            .iter()
            .any(|mime| mime.eq_ignore_ascii_case(content_type))
        {
            return Err(JsonApiError::new(ErrorCode::FileTypeNotAllowed));
        }
        let limit = u64::try_from(self.file_quota_gb).map_err(|_| unavailable())? * GIB;
        let used = u64::try_from(self.used_bytes).map_err(|_| unavailable())?;
        let left = limit.saturating_sub(used);
        if size > left {
            return Err(JsonApiError::new(ErrorCode::FileQuotaExceeded)
                .with_details(json!({"left_bytes": left})));
        }
        Ok(max_size)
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
