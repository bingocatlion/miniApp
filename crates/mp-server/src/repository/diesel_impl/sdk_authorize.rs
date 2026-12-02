//! Auth tenant transaction adapter for the miniapp SDK authorization policy.

use mp_miniapp::sdk_oauth::postgres::{self, DeveloperCodeDecision, SdkCodeDecision};
pub(crate) use mp_miniapp::sdk_oauth::postgres::{DeveloperCodeRequest, SdkCodeRequest};

#[cfg(feature = "redis-cache")]
pub(crate) use mp_miniapp::sdk_oauth::postgres::{DeveloperConsentCode, DeveloperConsentRequest};

use super::TenantTx;
use crate::repository::RepositoryError;

#[cfg(feature = "redis-cache")]
use {
    super::subject_mapping::{SubjectMappingRepository, SubjectTarget},
    crate::outbox::{
        NewAnalyticsOutbox, NewWebhookOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn,
    },
    diesel::{
        sql_types::{Text, Uuid as SqlUuid},
        QueryableByName, RunQueryDsl,
    },
    serde_json::json,
    uuid::Uuid,
};

#[cfg(feature = "redis-cache")]
const AUTHORIZED_EVENT: &str = "user.authorized";

/// Issues a code within the platform Auth transaction for the verified tenant.
pub(crate) fn issue_sdk_code(
    conn: &mut diesel::PgConnection,
    input: SdkCodeRequest<'_>,
) -> Result<SdkCodeDecision, RepositoryError> {
    TenantTx::run(conn, input.tenant_id, |conn| {
        postgres::issue_sdk_code(conn, input).map_err(Into::into)
    })
}

/// Checks the registered developer client under the same tenant authority as device OAuth.
pub(crate) fn issue_developer_code(
    conn: &mut diesel::PgConnection,
    input: DeveloperCodeRequest<'_>,
) -> Result<DeveloperCodeDecision, RepositoryError> {
    TenantTx::run(conn, input.authorization.tenant_id, |conn| {
        postgres::issue_developer_code(conn, input).map_err(Into::into)
    })
}

/// Approval aborts when the first grant needs a pairwise subject and the key is not yet loaded.
#[cfg(feature = "redis-cache")]
#[derive(Debug, thiserror::Error)]
pub(crate) enum ApproveConsentError {
    #[error("tenant subject key required")]
    SubjectKeyRequired,
    #[error(transparent)]
    Repository(#[from] RepositoryError),
}

#[cfg(feature = "redis-cache")]
impl From<diesel::result::Error> for ApproveConsentError {
    /// Preserves Diesel failures through the platform repository error.
    fn from(error: diesel::result::Error) -> Self {
        RepositoryError::from(error).into()
    }
}

/// Commits consent, the code and the first-grant notifications in one tenant transaction.
#[cfg(feature = "redis-cache")]
pub(crate) fn approve_developer_consent(
    conn: &mut diesel::PgConnection,
    input: DeveloperConsentRequest<'_>,
    subject_key: Option<&[u8; 32]>,
) -> Result<Option<DeveloperConsentCode>, ApproveConsentError> {
    let tenant = input.authorization.tenant_id;
    let now = input.authorization.now;
    let user_id = input.user_id;
    TenantTx::run_with(conn, tenant, |conn| {
        let mut tx = TenantTxConn::new(conn, tenant);
        let issued = postgres::approve_developer_consent(tx.connection(), input)?;
        if let Some(issued) = &issued {
            if issued.first_grant {
                write_first_authorization_webhooks(&mut tx, user_id, issued, subject_key)?;
            }
            PostgresOutboxWriter.write_analytics(
                &mut tx,
                NewAnalyticsOutbox {
                    event: "ConsentGranted".into(),
                    ts: now,
                    payload: json!({"app_id": issued.miniapp_id, "scopes_count": issued.scopes.len()}),
                    dedup_key: None,
                },
            )?;
        }
        Ok(issued)
    })
}

#[cfg(feature = "redis-cache")]
#[derive(QueryableByName)]
struct WebhookRecipient {
    #[diesel(sql_type = Text)]
    client_id: String,
}

/// Queues the same pairwise subject for each live subscription registered by the application.
#[cfg(feature = "redis-cache")]
fn write_first_authorization_webhooks(
    tx: &mut TenantTxConn<'_>,
    user_id: Uuid,
    issued: &DeveloperConsentCode,
    subject_key: Option<&[u8; 32]>,
) -> Result<(), ApproveConsentError> {
    let tenant = tx.tenant_id();
    let recipients = diesel::sql_query(
        "SELECT client_id FROM mp_auth.oauth_client
         WHERE tenant_id = $1 AND miniapp_id = $2 AND $3 = ANY(webhook_events)
           AND webhook_url IS NOT NULL AND webhook_disabled_at IS NULL",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(issued.miniapp_id)
    .bind::<Text, _>(AUTHORIZED_EVENT)
    .load::<WebhookRecipient>(tx.connection())?;
    if recipients.is_empty() {
        return Ok(());
    }
    let key = subject_key.ok_or(ApproveConsentError::SubjectKeyRequired)?;
    let openid = SubjectMappingRepository::get_or_create(
        tx.connection(),
        tenant,
        user_id,
        SubjectTarget::Miniapp(issued.miniapp_id),
        key,
    )?;
    for recipient in recipients {
        PostgresOutboxWriter.write_webhook(
            tx,
            NewWebhookOutbox {
                client_id: recipient.client_id,
                event: AUTHORIZED_EVENT.into(),
                event_id: Uuid::now_v7(),
                payload: json!({"openid": openid, "scopes": issued.scopes}),
            },
        )?;
    }
    tracing::debug!("first developer authorization webhook enqueued");
    Ok(())
}
