//! Scoped PostgreSQL staging for Wire2 chunks below the S3 multipart minimum.

use diesel::{
    pg::PgConnection,
    sql_types::{BigInt, Binary, Bool, Integer, Nullable, Text, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use im_protocol::ProtocolResult;
use uuid::Uuid;

use crate::{
    envelope::{rpc::PgPool, sync::with_envelope_scope, EnvelopeStorageError},
    protocol::auth_scope::AuthSessionScope,
};

use super::super::{catalog::invalid, catalog_error, error, storage_unavailable};

pub(super) struct UploadKey {
    pub id: Uuid,
    upload_id: Uuid,
}

impl UploadKey {
    /// Accepts opaque IDs only and leaves ownership resolution to the scoped row lock.
    pub(super) fn parse(id: &str, upload_id: &str) -> ProtocolResult<Self> {
        let invalid = || error(400, "ATTACHMENT_ID_INVALID");
        Ok(Self {
            id: Uuid::parse_str(id).map_err(|_| invalid())?,
            upload_id: Uuid::parse_str(upload_id).map_err(|_| invalid())?,
        })
    }
}

#[derive(QueryableByName)]
pub(super) struct Session {
    #[diesel(sql_type = BigInt)]
    pub byte_size: i64,
    #[diesel(sql_type = Binary)]
    pub sha256: Vec<u8>,
    #[diesel(sql_type = Nullable<Text>)]
    pub md5: Option<String>,
    #[diesel(sql_type = Bool)]
    pub aborted: bool,
    #[diesel(sql_type = Bool)]
    pub ready: bool,
    #[diesel(sql_type = Text)]
    pub mime_type: String,
    #[diesel(sql_type = Bool)]
    pub direct_upload: bool,
    #[diesel(sql_type = Nullable<Text>)]
    pub s3_multipart_upload_id: Option<String>,
    #[diesel(sql_type = BigInt)]
    pub expires_at: i64,
}

#[derive(QueryableByName)]
pub(super) struct Part {
    #[diesel(sql_type = Integer)]
    pub part_number: i32,
    #[diesel(sql_type = Integer)]
    pub byte_size: i32,
    #[diesel(sql_type = Binary)]
    pub sha256: Vec<u8>,
    #[diesel(sql_type = Nullable<Binary>)]
    pub part_data: Option<Vec<u8>>,
}

/// Checks the full uploader scope and holds the same row lock used by message and expiry operations.
pub(super) fn with_upload<T>(
    pool: &PgPool,
    scope: &AuthSessionScope,
    upload: &UploadKey,
    direct: Option<bool>,
    operation: impl FnOnce(&mut PgConnection, Session) -> Result<T, EnvelopeStorageError>,
) -> ProtocolResult<T> {
    let mut conn = pool.get().map_err(|_| storage_unavailable())?;
    with_envelope_scope(&mut conn, scope, |tx| {
        let session = diesel::sql_query(
            "SELECT byte_size,expected_sha256::bytea AS sha256,multipart_md5 AS md5,
                    multipart_aborted AS aborted,verified_at IS NOT NULL AS ready,mime_type,direct_multipart AS direct_upload,
                    s3_multipart_upload_id,floor(extract(epoch from stage_expires_at))::bigint AS expires_at
             FROM ab_im.im_attachment_objects
             WHERE tenant_id=$1 AND app_id=$2 AND id=$3 AND uploader_user_id=$4
               AND multipart_upload_id=$5 AND stage_expires_at>clock_timestamp()
               AND ($6 IS NULL OR direct_multipart=$6)
             FOR UPDATE",
        )
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<SqlUuid, _>(upload.id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<SqlUuid, _>(upload.upload_id)
        .bind::<Nullable<Bool>, _>(direct)
        .get_result::<Session>(tx)
        .optional()?
        .ok_or_else(|| invalid("ATTACHMENT_NOT_AVAILABLE"))?;
        operation(tx, session)
    })
    .map_err(catalog_error)
}

/// Persists the provider handle while the scoped upload row is locked.
pub(super) fn record_storage_upload(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    id: Uuid,
    storage_upload: &str,
) -> Result<(), EnvelopeStorageError> {
    diesel::sql_query(
        "UPDATE ab_im.im_attachment_objects SET s3_multipart_upload_id=$4
         WHERE tenant_id=$1 AND app_id=$2 AND id=$3 AND direct_multipart",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<SqlUuid, _>(id)
    .bind::<Text, _>(storage_upload)
    .execute(tx)?;
    Ok(())
}

/// Loads a stored chunk receipt without reading any staged bytes.
pub(super) fn get_part(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    id: Uuid,
    number: i32,
) -> Result<Option<Part>, EnvelopeStorageError> {
    diesel::sql_query(
        "SELECT part_number,byte_size,sha256::bytea,NULL::bytea AS part_data
         FROM ab_im.im_attachment_parts
         WHERE tenant_id=$1 AND app_id=$2 AND attachment_id=$3 AND part_number=$4",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<SqlUuid, _>(id)
    .bind::<Integer, _>(number)
    .get_result(tx)
    .optional()
    .map_err(Into::into)
}

/// Loads one ordered manifest and the finite chunk data still needed to assemble it.
pub(super) fn get_parts(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    id: Uuid,
) -> Result<Vec<Part>, EnvelopeStorageError> {
    diesel::sql_query(
        "SELECT part_number,byte_size,sha256::bytea,part_data FROM ab_im.im_attachment_parts
         WHERE tenant_id=$1 AND app_id=$2 AND attachment_id=$3 ORDER BY part_number",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<SqlUuid, _>(id)
    .load(tx)
    .map_err(Into::into)
}

/// Commits one chunk with its exact digest under the parent upload lock.
pub(super) fn insert_part(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    id: Uuid,
    number: i32,
    bytes: &[u8],
    digest: &[u8; 32],
) -> Result<(), EnvelopeStorageError> {
    diesel::sql_query(
        "INSERT INTO ab_im.im_attachment_parts
         (tenant_id,app_id,attachment_id,part_number,byte_size,sha256,part_data)
         VALUES ($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<SqlUuid, _>(id)
    .bind::<Integer, _>(number)
    .bind::<Integer, _>(bytes.len() as i32)
    .bind::<Binary, _>(digest.as_slice())
    .bind::<Binary, _>(bytes)
    .execute(tx)?;
    Ok(())
}

/// Publishes verified metadata and releases chunk data while retaining receipts for retries.
pub(super) fn confirm(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    id: Uuid,
    mime: &str,
) -> Result<(), EnvelopeStorageError> {
    let changed = diesel::sql_query(
        "UPDATE ab_im.im_attachment_objects
         SET verified_at=statement_timestamp(),sha256=expected_sha256,mime_type=$4
         WHERE tenant_id=$1 AND app_id=$2 AND id=$3 AND NOT multipart_aborted
           AND stage_expires_at>statement_timestamp()",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<SqlUuid, _>(id)
    .bind::<Text, _>(mime)
    .execute(tx)?;
    if changed != 1 {
        return Err(invalid("ATTACHMENT_NOT_AVAILABLE"));
    }
    diesel::sql_query(
        "UPDATE ab_im.im_attachment_parts SET part_data=NULL
         WHERE tenant_id=$1 AND app_id=$2 AND attachment_id=$3",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<SqlUuid, _>(id)
    .execute(tx)?;
    Ok(())
}

/// Cancels and drops all chunks. The expiry worker handles any unconfirmed final object.
pub(super) fn abort(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    id: Uuid,
) -> Result<(), EnvelopeStorageError> {
    diesel::sql_query(
        "UPDATE ab_im.im_attachment_objects SET multipart_aborted=true
         WHERE tenant_id=$1 AND app_id=$2 AND id=$3 AND verified_at IS NULL",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<SqlUuid, _>(id)
    .execute(tx)?;
    diesel::sql_query(
        "DELETE FROM ab_im.im_attachment_parts WHERE tenant_id=$1 AND app_id=$2 AND attachment_id=$3",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<SqlUuid, _>(id)
    .execute(tx)?;
    Ok(())
}
