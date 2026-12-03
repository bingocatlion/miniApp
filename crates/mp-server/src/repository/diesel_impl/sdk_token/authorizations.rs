//! Active consent receipts for the authenticated account.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Array, BigInt, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

use crate::{
    outbox::{NewWebhookOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn},
    repository::{
        diesel_impl::revocation::{RevocationCause, RevocationChain},
        RepositoryError,
    },
};

const REVOKED_EVENT: &str = "authorization.revoked";

/// Public receipt used by the in-app and host authorization views.
#[derive(QueryableByName, Serialize)]
pub(crate) struct AuthorizationReceipt {
    #[diesel(sql_type = SqlUuid)]
    pub(crate) id: Uuid,
    #[diesel(sql_type = Text)]
    app_id: String,
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Array<Text>)]
    scopes: Vec<String>,
    #[diesel(sql_type = Timestamptz)]
    pub(crate) granted_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    last_used_at: Option<DateTime<Utc>>,
}

/// Reads one page of non-revoked receipts within the caller's verified tenant transaction.
pub(crate) fn list(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: Uuid,
    app: Option<Uuid>,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: u32,
) -> Result<Vec<AuthorizationReceipt>, RepositoryError> {
    Ok(diesel::sql_query(
        "SELECT c.id, m.app_id, m.name, c.scopes, c.granted_at, c.last_used_at
         FROM mp_auth.consent c
         JOIN mp_miniapp.miniapp m ON m.tenant_id = c.tenant_id AND m.id = c.miniapp_id
         WHERE c.tenant_id = $1 AND c.user_id = $2 AND c.revoked_at IS NULL
           AND ($3 IS NULL OR c.miniapp_id = $3)
           AND ($4 IS NULL OR (c.granted_at, c.id) < ($4, $5))
         ORDER BY c.granted_at DESC, c.id DESC
         LIMIT $6",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(user)
    .bind::<Nullable<SqlUuid>, _>(app)
    .bind::<Nullable<Timestamptz>, _>(after.map(|(at, _)| at))
    .bind::<Nullable<SqlUuid>, _>(after.map(|(_, id)| id))
    .bind::<BigInt, _>(i64::from(limit) + 1)
    .load(conn)?)
}

#[derive(QueryableByName)]
struct AccountLock {
    #[diesel(sql_type = Bool)]
    active: bool,
}

/// Locks the account before taking any consent or credential locks.
pub(crate) fn lock_account(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: Uuid,
) -> Result<bool, RepositoryError> {
    let locked = diesel::sql_query(
        "SELECT state = 'active' AS active FROM mp_auth.mp_user
         WHERE tenant_id = $1 AND id = $2 FOR NO KEY UPDATE",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(user)
    .get_result::<AccountLock>(conn)
    .optional()?;
    Ok(locked.is_some_and(|row| row.active))
}

#[derive(QueryableByName)]
struct ConsentTarget {
    #[diesel(sql_type = SqlUuid)]
    miniapp_id: Uuid,
}

#[derive(QueryableByName)]
struct WebhookRecipient {
    #[diesel(sql_type = Text)]
    client_id: String,
    #[diesel(sql_type = Nullable<Text>)]
    openid: Option<String>,
}

/// Resolves a user-owned consent and commits its revocation and webhook together.
pub(crate) fn revoke(
    tx: &mut TenantTxConn<'_>,
    user: Uuid,
    app: Uuid,
    consent: Uuid,
    now: DateTime<Utc>,
) -> Result<bool, RepositoryError> {
    let tenant = tx.tenant_id();
    let target = diesel::sql_query(
        "SELECT miniapp_id FROM mp_auth.consent
         WHERE tenant_id = $1 AND user_id = $2 AND id = $3 AND miniapp_id = $4",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(user)
    .bind::<SqlUuid, _>(consent)
    .bind::<SqlUuid, _>(app)
    .get_result::<ConsentTarget>(tx.connection())
    .optional()?;
    let Some(target) = target else {
        return Ok(false);
    };
    let changed = RevocationChain::execute(
        tx.connection(),
        tenant,
        RevocationCause::ConsentRevoked {
            user_id: user,
            miniapp_id: target.miniapp_id,
        },
        now,
    )?;
    if changed {
        write_revocation_webhooks(tx, user, target.miniapp_id)?;
    }
    Ok(true)
}

/// Reports the committed action to active webhook subscribers without disclosing the platform user ID.
fn write_revocation_webhooks(
    tx: &mut TenantTxConn<'_>,
    user: Uuid,
    app: Uuid,
) -> Result<(), RepositoryError> {
    let tenant = tx.tenant_id();
    let recipients = diesel::sql_query(
        "SELECT c.client_id, o.openid FROM mp_auth.oauth_client c
         LEFT JOIN mp_auth.openid_mapping o ON o.miniapp_id = c.miniapp_id AND o.user_id = $3
         WHERE c.tenant_id = $1 AND c.miniapp_id = $2 AND $4 = ANY(c.webhook_events)
           AND c.webhook_url IS NOT NULL AND c.webhook_disabled_at IS NULL",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<SqlUuid, _>(user)
    .bind::<Text, _>(REVOKED_EVENT)
    .load::<WebhookRecipient>(tx.connection())?;
    for recipient in recipients {
        let mut payload = json!({"reason": "user_revoked"});
        if let Some(openid) = recipient.openid {
            payload["openid"] = openid.into();
        }
        PostgresOutboxWriter.write_webhook(
            tx,
            NewWebhookOutbox {
                client_id: recipient.client_id,
                event: REVOKED_EVENT.into(),
                event_id: Uuid::now_v7(),
                payload,
            },
        )?;
    }
    Ok(())
}
