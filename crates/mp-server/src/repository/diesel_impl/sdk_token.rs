//! Platform tenant, session and outbox adapter for SDK token grants.

pub(crate) mod authorizations;
mod developer;
pub(crate) use developer::{exchange_developer_grant, DeveloperExchange, DeveloperExchangeRequest};
pub(crate) use mp_miniapp::sdk_oauth::token::{
    DeveloperGrantOutcome, DeveloperProof, IdentityContext,
};
mod identity;
pub(crate) mod userinfo;
pub(crate) use identity::{load_identity_subject, IdentityReceipt};

use chrono::{DateTime, Utc};
use diesel::PgConnection;
use mp_miniapp::sdk_oauth::token::{
    self, RefreshGenerationExhausted, SdkTokenEffects, SdkTokenEvent,
};
use serde_json::json;
use uuid::Uuid;

pub(crate) use mp_miniapp::sdk_oauth::token::SdkTokenOutcome;

use super::{
    device_session::{DeviceSessionBinding, DeviceSessionRepository},
    TenantTx,
};
use crate::{
    outbox::{
        NewAnalyticsOutbox, NewWebhookOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn,
    },
    repository::RepositoryError,
    worker::Clock,
};

/// Verified platform authority and token digests shared by both SDK grants.
pub(crate) struct SdkGrant<'a> {
    pub binding: DeviceSessionBinding,
    pub session: &'a [u8; 32],
    pub client: &'a str,
    pub app: &'a str,
    pub new_access: &'a [u8; 32],
    pub new_refresh: &'a [u8; 32],
}

impl<'a> SdkGrant<'a> {
    /// Projects the verified account and device scope into the miniapp grant.
    fn authorized(&self) -> Option<token::SdkGrant<'a>> {
        Some(token::SdkGrant {
            tenant_id: self.binding.tenant_id,
            user_id: self.binding.user_id?,
            device_key_id: self.binding.device_key_id,
            session: self.session,
            client: self.client,
            app: self.app,
            new_access: self.new_access,
            new_refresh: self.new_refresh,
        })
    }
}

/// Establishes the SDK client's quota authority before processing its submitted grant.
pub(crate) fn is_sdk_client_authorized(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    now: DateTime<Utc>,
) -> Result<bool, RepositoryError> {
    let Some(grant) = grant.authorized() else {
        return Ok(false);
    };
    TenantTx::run(conn, grant.tenant_id, |conn| {
        Ok(grant.authorized_app(conn, &[], now)?.is_some())
    })
}

/// Redeems a code and records its events on the platform tenant connection.
pub(crate) fn redeem_sdk_code(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    digest: &[u8; 32],
    challenge: Option<&str>,
    clock: &dyn Clock,
) -> Result<SdkTokenOutcome, RepositoryError> {
    let Some(authorized) = grant.authorized() else {
        return Ok(SdkTokenOutcome::Revoked);
    };
    TenantTx::run(conn, authorized.tenant_id, |conn| {
        token::redeem_sdk_code(
            conn,
            &authorized,
            digest,
            challenge,
            clock,
            &SdkEffects(grant.binding),
        )
    })
}

/// Rotates a token and records any revocation on the platform tenant connection.
pub(crate) fn refresh_sdk_token(
    conn: &mut PgConnection,
    grant: &SdkGrant<'_>,
    digest: &[u8; 32],
    requested: Option<Vec<String>>,
    clock: &dyn Clock,
) -> Result<SdkTokenOutcome, RepositoryError> {
    let Some(authorized) = grant.authorized() else {
        return Ok(SdkTokenOutcome::Revoked);
    };
    TenantTx::run(conn, authorized.tenant_id, |conn| {
        token::refresh_sdk_token(
            conn,
            &authorized,
            digest,
            requested,
            clock,
            &SdkEffects(grant.binding),
        )
    })
}

/// Binds the domain callbacks to the platform's previously verified session.
struct SdkEffects(DeviceSessionBinding);

impl SdkTokenEffects for SdkEffects {
    type Error = RepositoryError;

    /// Resolves the current authority through platform Auth and compares the full binding.
    fn session_is_current(
        &self,
        conn: &mut PgConnection,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<bool, Self::Error> {
        Ok(DeviceSessionRepository::lookup_digest(conn, digest, now)? == Some(self.0))
    }

    /// Writes the existing analytics or webhook envelope before the grant transaction commits.
    fn write_event(
        &self,
        conn: &mut PgConnection,
        tenant: Uuid,
        event: SdkTokenEvent,
    ) -> Result<(), Self::Error> {
        write_token_event(conn, tenant, event)
    }
}

/// Records a token event on the grant's existing transaction connection.
fn write_token_event(
    conn: &mut PgConnection,
    tenant: Uuid,
    event: SdkTokenEvent,
) -> Result<(), RepositoryError> {
    let mut tx = TenantTxConn::new(conn, tenant);
    match event {
        SdkTokenEvent::Issued {
            app,
            grant,
            scopes_count,
            at,
        } => PostgresOutboxWriter.write_analytics(
            &mut tx,
            NewAnalyticsOutbox {
                event: "TokenIssued".into(),
                ts: at,
                payload: json!({"app_id": app, "grant": grant, "scopes_count": scopes_count}),
                dedup_key: None,
            },
        ),
        SdkTokenEvent::RefreshReused { client_id, openid } => {
            let mut payload = json!({"reason": "refresh_reuse"});
            if let Some(openid) = openid {
                payload["openid"] = openid.into();
            }
            PostgresOutboxWriter.write_webhook(
                &mut tx,
                NewWebhookOutbox {
                    client_id,
                    event: "authorization.revoked".into(),
                    event_id: Uuid::now_v7(),
                    payload,
                },
            )
        }
    }
}

impl From<RefreshGenerationExhausted> for RepositoryError {
    /// Preserves the platform error for an exhausted refresh generation.
    fn from(_: RefreshGenerationExhausted) -> Self {
        Self::Internal("SDK refresh generation exhausted".into())
    }
}
