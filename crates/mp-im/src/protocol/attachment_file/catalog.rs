//! Upload intent, confirmation and immutable attachment receipts.

use diesel::{
    sql_types::{BigInt, Binary, Bool, Nullable, Text, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use im_protocol::{protocol::ConversationRef, ProtocolResult};
use uuid::Uuid;

use crate::envelope::{
    rpc::PgPool, send::authorize_attachment_target, sync::with_envelope_scope, EnvelopeStorageError,
};
use crate::protocol::auth_scope::AuthSessionScope;

use super::{catalog_error, storage_unavailable};

pub(super) struct UploadIntent<'a> {
    pub request_id: Uuid,
    pub target: &'a ConversationRef,
    pub filename: &'a str,
    pub mime: &'static str,
    pub size: i64,
    pub fingerprint: [u8; 32],
    pub multipart: Option<MultipartIntent<'a>>,
    pub direct: Option<DirectIntent<'a>>,
}

pub(super) struct MultipartIntent<'a> {
    pub md5: Option<&'a str>,
}

pub(super) struct DirectIntent<'a> {
    pub md5: Option<&'a str>,
}

pub(super) struct Reservation {
    pub id: Uuid,
    pub upload_id: Option<Uuid>,
    pub expires_at: i64,
}

#[derive(QueryableByName)]
struct ReservedObject {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Text)]
    conversation_id: String,
    #[diesel(sql_type = Text)]
    original_name: String,
    #[diesel(sql_type = BigInt)]
    byte_size: i64,
    #[diesel(sql_type = Nullable<Binary>)]
    expected_sha256: Option<Vec<u8>>,
    #[diesel(sql_type = Bool)]
    active: bool,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    multipart_upload_id: Option<Uuid>,
    #[diesel(sql_type = Nullable<Text>)]
    multipart_md5: Option<String>,
    #[diesel(sql_type = Bool)]
    multipart_aborted: bool,
    #[diesel(sql_type = Bool)]
    direct_upload: bool,
    #[diesel(sql_type = Nullable<Text>)]
    direct_md5: Option<String>,
    #[diesel(sql_type = BigInt)]
    expires_at: i64,
}

#[derive(QueryableByName)]
struct Verification {
    #[diesel(sql_type = Bool)]
    ready: bool,
    #[diesel(sql_type = Text)]
    mime_type: String,
}

/// Persists the expected bytes and scope before an object-store write can take place.
pub(super) fn reserve(
    pool: &PgPool,
    scope: &AuthSessionScope,
    intent: &UploadIntent<'_>,
) -> ProtocolResult<Reservation> {
    let mut conn = pool.get().map_err(|_| storage_unavailable())?;
    with_envelope_scope(&mut conn, scope, |tx| {
        let conversation = authorize_attachment_target(tx, scope, intent.target)?;
        diesel::sql_query(
            "INSERT INTO ab_im.im_attachment_objects
                (tenant_id,app_id,id,uploader_user_id,conversation_id,byte_size,mime_type,original_name,
                 stage_expires_at,expected_sha256,upload_request_id,multipart_upload_id,multipart_md5,
                 direct_upload,direct_md5,direct_multipart)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,now()+interval '15 minutes',$9,$10,$11,$12,$13,$14,$15)
             ON CONFLICT (tenant_id,app_id,upload_request_id)
             WHERE upload_request_id IS NOT NULL DO NOTHING",
        )
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<SqlUuid, _>(Uuid::new_v4())
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Text, _>(&conversation)
        .bind::<BigInt, _>(intent.size)
        .bind::<Text, _>(intent.mime)
        .bind::<Text, _>(intent.filename)
        .bind::<Binary, _>(intent.fingerprint.as_slice())
        .bind::<SqlUuid, _>(intent.request_id)
        .bind::<Nullable<SqlUuid>, _>(intent.multipart.as_ref().map(|_| Uuid::new_v4()))
        .bind::<Nullable<Text>, _>(intent.multipart.as_ref().and_then(|upload| upload.md5))
        .bind::<Bool, _>(intent.direct.is_some() && intent.multipart.is_none())
        .bind::<Nullable<Text>, _>(intent.direct.as_ref().and_then(|upload| upload.md5))
        .bind::<Bool, _>(intent.direct.is_some() && intent.multipart.is_some())
        .execute(tx)?;
        let reserved: Option<ReservedObject> = diesel::sql_query(
            "SELECT id,conversation_id,original_name,byte_size,expected_sha256::bytea,
                    stage_expires_at > clock_timestamp() AS active,
                    multipart_upload_id,multipart_md5,multipart_aborted,
                    (direct_upload OR direct_multipart) AS direct_upload,direct_md5,
                    floor(extract(epoch from stage_expires_at))::bigint AS expires_at
             FROM ab_im.im_attachment_objects
             WHERE tenant_id=$1 AND app_id=$2 AND upload_request_id=$3 AND uploader_user_id=$4",
        )
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<SqlUuid, _>(intent.request_id)
        .bind::<BigInt, _>(scope.user_id)
        .get_result(tx)
        .optional()?;
        let reserved = reserved.ok_or_else(|| invalid("ATTACHMENT_NOT_AVAILABLE"))?;
        if reserved.conversation_id != conversation || reserved.original_name != intent.filename
            || reserved.byte_size != intent.size
            || reserved.expected_sha256.as_deref() != Some(intent.fingerprint.as_slice())
            || reserved.multipart_upload_id.is_some() != intent.multipart.is_some()
            || reserved.multipart_md5.as_deref() != intent.multipart.as_ref().and_then(|upload| upload.md5)
            || reserved.direct_upload != intent.direct.is_some()
            || reserved.direct_md5.as_deref() != intent.direct.as_ref().and_then(|upload| upload.md5)
        {
            return Err(invalid("ATTACHMENT_UPLOAD_CONFLICT"));
        }
        if !reserved.active {
            return Err(invalid("ATTACHMENT_NOT_AVAILABLE"));
        }
        if reserved.multipart_aborted {
            return Err(invalid("ATTACHMENT_UPLOAD_ABORTED"));
        }
        Ok(Reservation { id: reserved.id, upload_id: reserved.multipart_upload_id, expires_at: reserved.expires_at })
    }).map_err(catalog_error)
}

/// Returns the verified MIME under the same lock that serializes retries and reclamation.
pub(super) fn materialize(
    pool: &PgPool,
    scope: &AuthSessionScope,
    id: Uuid,
    intent: &UploadIntent<'_>,
    write_verified: impl FnOnce() -> ProtocolResult<()>,
) -> ProtocolResult<String> {
    let mut conn = pool.get().map_err(|_| storage_unavailable())?;
    with_envelope_scope(&mut conn, scope, |tx| {
        let reservation = diesel::sql_query(
            "SELECT verified_at IS NOT NULL AS ready,mime_type
             FROM ab_im.im_attachment_objects
             WHERE tenant_id=$1 AND app_id=$2 AND id=$3 AND uploader_user_id=$4
               AND expected_sha256=$5 AND stage_expires_at>clock_timestamp()
             FOR UPDATE",
        )
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<SqlUuid, _>(id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Binary, _>(intent.fingerprint.as_slice())
        .get_result::<Verification>(tx)
        .optional()?
        .ok_or_else(|| invalid("ATTACHMENT_NOT_AVAILABLE"))?;
        if reservation.ready {
            return Ok(reservation.mime_type);
        }
        write_verified().map_err(|_| {
            EnvelopeStorageError::Internal("attachment storage write or verification failed".into())
        })?;

        // The same timestamp checks the staging window and becomes the durable verification time.
        let changed = diesel::sql_query(
            "UPDATE ab_im.im_attachment_objects
             SET verified_at=statement_timestamp(),sha256=$5,mime_type=$6
             WHERE tenant_id=$1 AND app_id=$2 AND id=$3 AND uploader_user_id=$4
               AND expected_sha256=$5 AND stage_expires_at>statement_timestamp()",
        )
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<SqlUuid, _>(id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Binary, _>(intent.fingerprint.as_slice())
        .bind::<Text, _>(intent.mime)
        .execute(tx)?;
        if changed == 1 {
            Ok(intent.mime.to_owned())
        } else {
            Err(invalid("ATTACHMENT_NOT_AVAILABLE"))
        }
    })
    .map_err(catalog_error)
}

/// Carries a public catalog error without disclosing SQL or object details.
pub(super) fn invalid(reason: &str) -> EnvelopeStorageError {
    EnvelopeStorageError::Validation(reason.to_owned())
}
