//! Auth tenant transaction adapter for the miniapp SDK authorization policy.

use mp_miniapp::sdk_oauth::postgres::{self, DeveloperCodeDecision, SdkCodeDecision};
pub(crate) use mp_miniapp::sdk_oauth::postgres::{DeveloperCodeRequest, SdkCodeRequest};

#[cfg(feature = "redis-cache")]
pub(crate) use mp_miniapp::sdk_oauth::postgres::{DeveloperConsentCode, DeveloperConsentRequest};

use super::TenantTx;
use crate::repository::RepositoryError;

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

/// Commits consent, the issued code and its analytics intent together.
#[cfg(feature = "redis-cache")]
pub(crate) fn approve_developer_consent(
    conn: &mut diesel::PgConnection,
    input: DeveloperConsentRequest<'_>,
) -> Result<Option<DeveloperConsentCode>, RepositoryError> {
    use crate::outbox::{NewAnalyticsOutbox, OutboxWriter, PostgresOutboxWriter};
    use serde_json::json;

    let tenant = input.authorization.tenant_id;
    let now = input.authorization.now;
    TenantTx::run_outbox(conn, tenant, |tx| {
        let issued = postgres::approve_developer_consent(tx.connection(), input)?;
        if let Some(issued) = &issued {
            PostgresOutboxWriter.write_analytics(
                tx,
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
