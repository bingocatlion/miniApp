//! Executes approved tenant state changes on the caller's tenant transaction.

use chrono::{DateTime, Utc};
use diesel::{
    pg::PgConnection,
    prelude::*,
    sql_types::{Jsonb, Text, Timestamptz, Uuid as SqlUuid},
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::repository::RepositoryError;

use super::{
    console_sessions::revoke_tenant_sessions, tenant_approval_request::TenantApprovalAction,
    tenant_tx::SYSTEM_TENANT, TenantTx,
};

const LISTING_CHANGED: &str = "app.listing_changed";

/// Applies the approved change and queues all durable effects.
pub(super) fn execute_transition(
    conn: &mut PgConnection,
    tenant: Uuid,
    approval_id: Uuid,
    action: TenantApprovalAction,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    let (state, event) = match action {
        TenantApprovalAction::Suspend => ("suspended", "tenant_suspended"),
        TenantApprovalAction::Unsuspend => ("active", "tenant_restored"),
    };
    if matches!(action, TenantApprovalAction::Suspend) {
        revoke_tenant_sessions(conn, tenant, now)?;
    }
    diesel::sql_query(
        "UPDATE public.tenants SET state=$2,status=$2,revision=revision+1,updated_at=$3 WHERE id=$1",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(state)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    if matches!(action, TenantApprovalAction::Suspend) {
        enqueue_suspension(conn, tenant, now)?;
        let params = json!({"tenant_id":tenant,"approval_id":approval_id});
        notify_owners(conn, tenant, &params)?;
        TenantTx::in_nested_scope(conn, tenant, SYSTEM_TENANT, |conn| {
            notify_owners(conn, SYSTEM_TENANT, &params)
        })?;
    }
    enqueue_listing_change(conn, tenant, event)
}

/// Schedules the R7 credentials cutoff.
fn enqueue_suspension(
    conn: &mut PgConnection,
    tenant: Uuid,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "INSERT INTO mp_auth.revocation_job(tenant_id,reason,scope,created_at)
         VALUES ($1,'tenant_suspended',jsonb_build_object('tenant_id',$1::uuid),$2)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(())
}

/// Enqueues a state notice for the active tenant owners or platform administrators in this scope.
fn notify_owners(
    conn: &mut PgConnection,
    tenant: Uuid,
    params: &Value,
) -> Result<(), RepositoryError> {
    let (surface, role, domain) = if tenant.is_nil() {
        ("admin", "platform_admin", "*".to_owned())
    } else {
        ("tenant", "tenant_owner", tenant.to_string())
    };
    diesel::sql_query(
        "WITH recipients AS (
           SELECT u.id,u.email,COALESCE(u.locale,t.default_locale) AS locale
           FROM public.users u JOIN public.tenants t ON t.id=u.tenant_id
           WHERE u.tenant_id=$1 AND u.is_active AND u.deleted_at IS NULL
             AND EXISTS(SELECT 1 FROM public.casbin_rule g
                        WHERE g.ptype='g' AND g.v0='u:'||u.id::text AND g.v1=$3 AND g.v2=$4)
         ), notices AS (
           INSERT INTO mp_notify.inbox_item(tenant_id,surface,recipient_user_id,kind,title_key,params)
           SELECT $1,$2,id,'tenant.suspended','tenant.suspended',$5 FROM recipients
         )
         INSERT INTO mp_notify.mail_queue(tenant_id,to_addr,template,locale,params)
         SELECT $1,email,'tenant.suspended',locale,$5 FROM recipients",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(surface)
    .bind::<Text, _>(role)
    .bind::<Text, _>(domain)
    .bind::<Jsonb, _>(params)
    .execute(conn)?;
    Ok(())
}

/// Enqueues effective listing changes for tenants' subscribed OAuth clients.
fn enqueue_listing_change(
    conn: &mut PgConnection,
    tenant: Uuid,
    reason: &str,
) -> Result<(), RepositoryError> {
    diesel::sql_query(
        "INSERT INTO mp_notify.webhook_delivery(tenant_id,client_id,event,event_id,payload)
         SELECT c.tenant_id,c.client_id,$2,mp_platform.uuid_v7(),
                jsonb_build_object('listing',CASE WHEN $3='tenant_suspended' THEN 'delisted' ELSE m.listing END,
                                   'reason',$3,'app_id',m.app_id)
           FROM mp_auth.oauth_client c
           JOIN mp_miniapp.miniapp m ON m.id=c.miniapp_id AND m.tenant_id=c.tenant_id
          WHERE c.tenant_id=$1 AND c.webhook_url IS NOT NULL AND c.webhook_disabled_at IS NULL
            AND $2=ANY(c.webhook_events)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(LISTING_CHANGED)
    .bind::<Text, _>(reason)
    .execute(conn)?;
    Ok(())
}
