//! Transactional side effects for a verified, merged Open file object.

use diesel::{
    sql_types::{BigInt, Bool, Text, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::PublicIdKind;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    config::StorageModeConfig,
    errors::{ErrorCode, JsonApiError},
    outbox::{NewWebhookOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn},
    repository::diesel_impl::upload_session::UploadSession,
    services::{file_quota::FileQuota, upload_session::CompletedUpload},
};

use super::{unavailable, UploadPolicy};

const EVENT: &str = "file.uploaded";

/// Commits both quota reservations, file metadata and notification intents with the session.
pub(super) fn publish(
    conn: &mut PgConnection,
    session: &UploadSession,
    object: &CompletedUpload,
    mode: StorageModeConfig,
) -> Result<Value, JsonApiError> {
    let tenant = session.tenant_id;
    let app = session.data.miniapp_id;
    let id = session.data.file_id.ok_or_else(unavailable)?;
    let filename = session.data.meta["filename"]
        .as_str()
        .ok_or_else(unavailable)?;
    let content_type = session.data.meta["content_type"]
        .as_str()
        .ok_or_else(unavailable)?;
    let size = i64::try_from(object.size).map_err(|_| unavailable())?;
    let reference = PublicIdKind::File.encode(id.as_u128());

    let policy = UploadPolicy::load(conn, tenant, app).map_err(|_| unavailable())?;
    policy.check_scope()?;
    FileQuota::reserve(conn, tenant, app, object.size, policy.app_quota_limit()?)?;
    reserve_storage(conn, tenant, size)?;
    diesel::sql_query(
        "INSERT INTO public.files
         (id, tenant_id, app_id, owner_user_id, scope, file_id, original_name, file_size, mime_type,
          storage_mode, bucket, storage_path, is_multipart, upload_status, completed_at)
         VALUES ($1,$2,$3,$4,'miniapp_user',$5,$6,$7,$8,$9::public.storage_mode,$10,$11,true,'completed',now())",
    )
    .bind::<SqlUuid, _>(id)
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<diesel::sql_types::Nullable<SqlUuid>, _>(session.data.user_id)
    .bind::<Text, _>(&reference)
    .bind::<Text, _>(filename)
    .bind::<BigInt, _>(size)
    .bind::<Text, _>(content_type)
    .bind::<Text, _>(mode.backend_name())
    .bind::<Text, _>(&object.bucket)
    .bind::<Text, _>(&object.key)
    .execute(conn)
    .map_err(|_| unavailable())?;

    let payload = json!({"file_ref": reference, "size": size, "content_type": content_type});
    enqueue_webhooks(conn, session, payload)?;
    tracing::debug!(%tenant, %app, size, "published verified Open file");
    Ok(json!({"file_ref": reference}))
}

/// Accumulates tenant storage under the current plan with an atomic ledger update.
fn reserve_storage(conn: &mut PgConnection, tenant: Uuid, size: i64) -> Result<(), JsonApiError> {
    #[derive(QueryableByName)]
    struct Reservation {
        #[diesel(sql_type = Bool)]
        reserved: bool,
    }
    let row = diesel::sql_query("SELECT mp_file.reserve_tenant_storage($1,$2) AS reserved")
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(size)
        .get_result::<Reservation>(conn)
        .map_err(|_| unavailable())?;
    row.reserved.then_some(()).ok_or_else(|| {
        JsonApiError::new(ErrorCode::TenantQuotaExceeded)
            .with_details(json!({"quota": {"name": "storage_bytes"}}))
    })
}

/// Enqueues the file event for active subscriptions belonging to the exact application.
fn enqueue_webhooks(
    conn: &mut PgConnection,
    session: &UploadSession,
    mut payload: Value,
) -> Result<(), JsonApiError> {
    #[derive(QueryableByName)]
    struct Subscription {
        #[diesel(sql_type = Text)]
        client_id: String,
    }
    #[derive(QueryableByName)]
    struct Subject {
        #[diesel(sql_type = Text)]
        openid: String,
    }

    let tenant = session.tenant_id;
    let app = session.data.miniapp_id;
    let clients = diesel::sql_query(
        "SELECT client_id FROM mp_auth.oauth_client WHERE tenant_id=$1 AND miniapp_id=$2
          AND webhook_disabled_at IS NULL AND webhook_url IS NOT NULL AND $3=ANY(webhook_events)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<Text, _>(EVENT)
    .load::<Subscription>(conn)
    .map_err(|_| unavailable())?;
    if clients.is_empty() {
        return Ok(());
    }
    if let Some(user) = session.data.user_id {
        let subject = diesel::sql_query(
            "SELECT mapping.openid FROM mp_auth.openid_mapping mapping
             JOIN mp_auth.mp_user u ON u.id=mapping.user_id AND u.tenant_id=$1
             WHERE mapping.miniapp_id=$2 AND mapping.user_id=$3",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(app)
        .bind::<SqlUuid, _>(user)
        .get_result::<Subject>(conn)
        .optional()
        .map_err(|_| unavailable())?;
        if let Some(subject) = subject {
            payload["openid"] = subject.openid.into();
        }
    }
    let mut tx = TenantTxConn::new(conn, tenant);
    for client in clients {
        PostgresOutboxWriter
            .write_webhook(
                &mut tx,
                NewWebhookOutbox {
                    client_id: client.client_id,
                    event: EVENT.into(),
                    event_id: Uuid::now_v7(),
                    payload: payload.clone(),
                },
            )
            .map_err(|_| unavailable())?;
    }
    Ok(())
}
