//! Tenant-scoped updates to the developer console's mini-app metadata.

use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::RepositoryError,
    revision::check_revision,
};
use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
};
use image::{ImageFormat, ImageReader};
use mp_contract::generated::{DevAppsUpdateRequest, DevAppsUpdateResponse};
use std::io::Cursor;
use uuid::Uuid;

/// Maximum size of a mini-app icon, including its encoded header.
pub const APP_ICON_MAX_BYTES: usize = 512 * 1024;
const APP_ICON_MIN_SIDE: u32 = 144;

/// Business rejection or database failure during a metadata write.
#[derive(Debug)]
pub enum AppMetadataError {
    /// An HTTP contract rejection with no committed mutation.
    Rejected(JsonApiError),
    /// An internal database failure for the caller to log and mask.
    Database(RepositoryError),
}

impl From<diesel::result::Error> for AppMetadataError {
    /// Preserves database errors for the transaction runner.
    fn from(error: diesel::result::Error) -> Self {
        Self::Database(error.into())
    }
}

impl From<JsonApiError> for AppMetadataError {
    /// Preserves the public error and its details through transaction rollback.
    fn from(error: JsonApiError) -> Self {
        Self::Rejected(error)
    }
}

impl From<RepositoryError> for AppMetadataError {
    /// Carries transactional audit, outbox and pool errors to the response boundary.
    fn from(error: RepositoryError) -> Self {
        Self::Database(error)
    }
}

#[derive(QueryableByName)]
struct AuthorizedApp {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(embed)]
    metadata: MetadataRow,
    #[diesel(sql_type = Text)]
    org_state: String,
    #[diesel(sql_type = Text)]
    role: String,
}

/// Current metadata of an authorized app locked on the caller's connection.
pub(crate) struct LockedApp {
    pub id: Uuid,
    pub before: DevAppsUpdateResponse,
}

#[derive(QueryableByName)]
struct MetadataRow {
    #[diesel(sql_type = Text)]
    app_id: String,
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Nullable<Text>)]
    description: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    icon_file_id: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    category: Option<String>,
    #[diesel(sql_type = BigInt)]
    revision: i64,
}

/// Tenant-scoped object that must be read before a new icon can be attached.
#[derive(Debug, PartialEq, Eq, QueryableByName)]
pub struct AppIconSource {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Text)]
    bucket: String,
    #[diesel(sql_type = Text)]
    file_id: String,
    #[diesel(sql_type = Text)]
    mime_type: String,
    #[diesel(sql_type = BigInt)]
    file_size: i64,
    #[diesel(sql_type = Text)]
    storage_path: String,
    #[diesel(sql_type = Text)]
    storage_mode: String,
    #[diesel(sql_type = Text)]
    md5_hash: String,
    #[diesel(sql_type = Timestamptz)]
    updated_at: DateTime<Utc>,
}

/// Proof that the icon object passed image header validation.
#[derive(Debug)]
pub struct VerifiedAppIcon(AppIconSource);

impl AppIconSource {
    /// Logical bucket used by the existing platform storage service.
    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    /// Public file ID used as the object key by the storage service.
    pub fn file_id(&self) -> &str {
        &self.file_id
    }

    /// Validates the declared upload size and MIME before reading its bytes.
    fn declared_format(&self) -> Result<ImageFormat, JsonApiError> {
        if self.file_size > APP_ICON_MAX_BYTES as i64 {
            return Err(JsonApiError::new(ErrorCode::FileTooLarge));
        }
        if self.file_size <= 0 {
            return Err(JsonApiError::invalid_fields(&[(
                "icon_file_id",
                "empty_file",
            )]));
        }
        match self.mime_type.as_str() {
            "image/png" => Ok(ImageFormat::Png),
            "image/jpeg" => Ok(ImageFormat::Jpeg),
            _ => Err(JsonApiError::new(ErrorCode::FileTypeNotAllowed)),
        }
    }

    /// Checks the uploaded object's encoded header.
    pub fn verify(self, bytes: &[u8]) -> Result<VerifiedAppIcon, AppMetadataError> {
        let format = self.declared_format()?;
        if bytes.len() > APP_ICON_MAX_BYTES {
            return Err(JsonApiError::new(ErrorCode::FileTooLarge).into());
        }
        if bytes.len() != self.file_size as usize {
            return Err(JsonApiError::invalid_fields(&[("icon_file_id", "size_mismatch")]).into());
        }
        if image::guess_format(bytes).ok() != Some(format) {
            return Err(JsonApiError::new(ErrorCode::FileTypeNotAllowed).into());
        }
        let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
            .into_dimensions()
            .map_err(|_| JsonApiError::new(ErrorCode::FileTypeNotAllowed))?;
        if width != height || width < APP_ICON_MIN_SIDE {
            return Err(
                JsonApiError::invalid_fields(&[("icon_file_id", "invalid_dimensions")]).into(),
            );
        }
        Ok(VerifiedAppIcon(self))
    }
}

/// Resolves an icon in a short tenant transaction before reading from object storage.
pub fn prepare_icon_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    actor: i64,
    app_ref: &str,
    request: &DevAppsUpdateRequest,
) -> Result<AppIconSource, AppMetadataError> {
    let app = authorized_app_in(conn, tenant, actor, app_ref, false)?;
    check_revision(request.expected_revision, app.metadata.revision)?;
    let file_ref = request
        .icon_file_id
        .as_deref()
        .ok_or_else(|| JsonApiError::invalid_fields(&[("icon_file_id", "required")]))?;
    load_icon_in(conn, tenant, file_ref)
}

/// Finds only completed, readable uploads in the authenticated tenant.
fn load_icon_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    file_ref: &str,
) -> Result<AppIconSource, AppMetadataError> {
    let row = diesel::sql_query(
        "SELECT f.id, f.file_id, f.bucket, COALESCE(f.mime_type, '') AS mime_type, f.file_size,
                f.storage_mode::text AS storage_mode, f.storage_path, f.md5_hash, f.updated_at
           FROM public.files f
          WHERE f.tenant_id = $1 AND (f.file_id = $2 OR f.id = $3)
            AND f.deleted_at IS NULL AND f.upload_status = 'completed' AND f.encrypt_type = 'none'
          ORDER BY (f.id = $3) DESC NULLS LAST LIMIT 1",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(file_ref)
    .bind::<Nullable<SqlUuid>, _>(Uuid::parse_str(file_ref).ok())
    .get_result::<AppIconSource>(conn)
    .optional()?
    .ok_or_else(|| JsonApiError::new(ErrorCode::FileNotFound))?;
    row.declared_format()?;
    Ok(row)
}

impl From<MetadataRow> for DevAppsUpdateResponse {
    /// Projects the updated values into the generated console contract.
    fn from(row: MetadataRow) -> Self {
        Self {
            app_id: row.app_id,
            name: row.name,
            description: row.description,
            icon_file_id: row.icon_file_id,
            category: row.category,
            revision: row.revision,
        }
    }
}

/// Reads the current membership and optionally locks the app for modification.
fn authorized_app_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    actor: i64,
    app_ref: &str,
    lock: bool,
) -> Result<AuthorizedApp, AppMetadataError> {
    let alias = (!app_ref.starts_with("mp_app_")).then_some(app_ref);
    let lock_clause = if lock { " FOR UPDATE OF app" } else { "" };
    let app = diesel::sql_query(format!(
        "SELECT app.id, app.app_id, app.name, app.description, app.category, app.revision,
                org.state AS org_state, member.role,
                (SELECT f.file_id::text FROM public.files f
                  WHERE f.tenant_id = $1 AND f.id = app.icon_file_id AND f.deleted_at IS NULL) AS icon_file_id
           FROM mp_miniapp.miniapp app
           JOIN mp_developer.developer_org org ON org.id = app.org_id AND org.tenant_id = app.tenant_id
           JOIN mp_developer.developer_member member ON member.org_id = org.id
                AND member.user_id = $4 AND member.state = 'active'
          WHERE app.tenant_id = $1 AND (app.app_id = $2 OR app.app_alias = $3)
            AND app.state <> 'tombstoned'
          ORDER BY (app.app_id = $2) DESC LIMIT 1{lock_clause}"
    ))
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(app_ref)
    .bind::<Nullable<Text>, _>(alias)
    .bind::<BigInt, _>(actor)
    .get_result::<AuthorizedApp>(conn)
    .optional()?
    .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?;
    if app.org_state != "active" || !matches!(app.role.as_str(), "owner" | "admin" | "editor") {
        return Err(JsonApiError::new(ErrorCode::PermissionDenied).into());
    }
    Ok(app)
}

/// Locks the target after checking current tenant and organization membership.
pub(crate) fn lock_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    actor: i64,
    app_ref: &str,
) -> Result<LockedApp, AppMetadataError> {
    let app = authorized_app_in(conn, tenant, actor, app_ref, true)?;
    Ok(LockedApp {
        id: app.id,
        before: app.metadata.into(),
    })
}

/// Updates the app under the caller's tenant transaction, using a proof for any new icon.
pub fn update_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    actor: i64,
    app_ref: &str,
    request: &DevAppsUpdateRequest,
    icon: Option<&VerifiedAppIcon>,
) -> Result<DevAppsUpdateResponse, AppMetadataError> {
    let app = lock_in(conn, tenant, actor, app_ref)?;
    update_locked_in(conn, tenant, actor, &app, request, icon)
}

/// Updates the app already locked on this tenant transaction.
pub(crate) fn update_locked_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    actor: i64,
    app: &LockedApp,
    request: &DevAppsUpdateRequest,
    icon: Option<&VerifiedAppIcon>,
) -> Result<DevAppsUpdateResponse, AppMetadataError> {
    tracing::debug!(tenant_id = %tenant, app_id = %app.id, expected_revision = request.expected_revision, "checking mini-app metadata update");
    check_revision(request.expected_revision, app.before.revision)?;
    if request
        .name
        .as_deref()
        .is_some_and(|name| name.trim().is_empty())
    {
        return Err(JsonApiError::invalid_fields(&[("name", "required")]).into());
    }
    if request.name.is_none()
        && request.description.is_none()
        && request.category.is_none()
        && request.icon_file_id.is_none()
    {
        return Err(JsonApiError::invalid_fields(&[("metadata", "empty_patch")]).into());
    }
    if let Some(category) = request.category.as_deref() {
        validate_category(conn, category)?;
    }
    let icon_id = match request.icon_file_id.as_deref() {
        Some(file_ref) => {
            let live = load_icon_in(conn, tenant, file_ref)?;
            if !icon.is_some_and(|proof| proof.0 == live) {
                return Err(
                    JsonApiError::invalid_fields(&[("icon_file_id", "unverified_upload")]).into(),
                );
            }
            Some(live.id)
        }
        None => None,
    };

    // Recheck membership at the write boundary in case access changed after the row was read.
    let updated = diesel::sql_query(
        "UPDATE mp_miniapp.miniapp app
            SET name = COALESCE($3, app.name),
                description = COALESCE($4, app.description),
                category = COALESCE($6, app.category),
                icon_file_id = COALESCE($7, app.icon_file_id),
                revision = app.revision + 1, updated_at = now()
          WHERE app.tenant_id = $1 AND app.id = $2
            AND EXISTS (
                SELECT 1
                  FROM mp_developer.developer_org org
                  JOIN mp_developer.developer_member member ON member.org_id = org.id
                 WHERE org.id = app.org_id AND org.tenant_id = $1 AND org.state = 'active'
                   AND member.user_id = $5 AND member.state = 'active'
                   AND member.role IN ('owner', 'admin', 'editor')
            )
          RETURNING app.app_id, app.name, app.description, app.category, app.revision,
            (SELECT f.file_id::text FROM public.files f
              WHERE f.tenant_id = $1 AND f.id = app.icon_file_id AND f.deleted_at IS NULL) AS icon_file_id",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app.id)
    .bind::<Nullable<Text>, _>(request.name.as_deref())
    .bind::<Nullable<Text>, _>(request.description.as_deref())
    .bind::<BigInt, _>(actor)
    .bind::<Nullable<Text>, _>(request.category.as_deref())
    .bind::<Nullable<SqlUuid>, _>(icon_id)
    .get_result::<MetadataRow>(conn)
    .optional()
    .map_err(metadata_write_error)?
    .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
    tracing::debug!(tenant_id = %tenant, app_id = %app.id, revision = updated.revision, "mini-app metadata updated");
    Ok(updated.into())
}

#[derive(QueryableByName)]
struct CategoryCheck {
    #[diesel(sql_type = Bool)]
    allowed: bool,
}

/// Checks the platform's category catalog without disclosing any other settings.
fn validate_category(conn: &mut PgConnection, category: &str) -> Result<(), AppMetadataError> {
    let result = diesel::sql_query("SELECT mp_miniapp.category_is_allowed($1) AS allowed")
        .bind::<Text, _>(category)
        .get_result::<CategoryCheck>(conn)?;
    if !result.allowed {
        return Err(JsonApiError::invalid_fields(&[("category", "unknown_category")]).into());
    }
    Ok(())
}

/// Maps only the mini-app name constraint to its public duplicate-name response.
fn metadata_write_error(error: diesel::result::Error) -> AppMetadataError {
    use diesel::result::{DatabaseErrorKind, Error};
    if matches!(
        &error,
        Error::DatabaseError(DatabaseErrorKind::UniqueViolation, info)
            if info.constraint_name() == Some("miniapp_tenant_id_name_key")
    ) {
        return JsonApiError::new(ErrorCode::MiniAppNameTaken).into();
    }
    error.into()
}
