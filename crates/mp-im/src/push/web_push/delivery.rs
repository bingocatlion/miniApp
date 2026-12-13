//! Resolves current browser bindings and sends encrypted private-message notifications.

use super::{
    registry::{retire_subscription, WebPushBinding, WebPushSubscriptionCipher},
    WebPushError, WebPushOutcome, WebPushTransport,
};
use crate::{
    envelope::rpc::PgPool,
    push::plain_dm::{PlainDmPushResult, PlainDmRoute},
    tenancy::run_for_tenant,
};
use diesel::{
    sql_types::{BigInt, Binary, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use serde::Serialize;
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

pub(crate) const PROVIDER: &str = "web-push";

/// Shares the Web Push transport and storage keys with the browser subscription endpoint.
pub struct WebPushDelivery {
    pool: PgPool,
    transport: Arc<WebPushTransport>,
    cipher: Arc<WebPushSubscriptionCipher>,
}

#[derive(QueryableByName)]
pub(crate) struct ActiveSubscription {
    #[diesel(sql_type = BigInt)]
    pub device_id: i64,
    #[diesel(sql_type = SqlUuid)]
    pub subscription_version: Uuid,
}

#[derive(QueryableByName)]
struct SealedSubscription {
    #[diesel(sql_type = SqlUuid)]
    auth_session_id: Uuid,
    #[diesel(sql_type = Binary)]
    sealed_subscription: Vec<u8>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Notification<'a> {
    session_ref: &'a str,
    conversation_link: &'a str,
    sequence: String,
    version: Uuid,
}

impl WebPushDelivery {
    /// Binds a native dispatcher to the same protected configuration as the HTTP API.
    pub(super) fn new(
        pool: PgPool,
        transport: Arc<WebPushTransport>,
        cipher: Arc<WebPushSubscriptionCipher>,
    ) -> Self {
        Self {
            pool,
            transport,
            cipher,
        }
    }

    /// Lists current device/version pairs without fetching sealed endpoint material.
    pub(crate) async fn active(
        &self,
        tenant: Uuid,
        app: i64,
        user: i64,
    ) -> Result<Vec<ActiveSubscription>, &'static str> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get_timeout(Duration::from_secs(1)).map_err(|_| "browser push storage unavailable")?;
            run_for_tenant(&mut conn, tenant, |tx| {
                diesel::sql_query("SELECT device_id, subscription_version FROM ab_im.active_web_push_subscriptions($1,$2,$3) /* tenant_scope_via_authority */")
                    .bind::<SqlUuid, _>(tenant).bind::<BigInt, _>(app).bind::<BigInt, _>(user)
                    .load::<ActiveSubscription>(tx)
            }).map_err(|_| "browser push subscriptions unavailable")
        }).await.map_err(|_| "browser push storage task unavailable")?
    }

    /// Loads the exact version and live Auth session again immediately before provider I/O.
    pub(crate) async fn send(
        &self,
        route: &PlainDmRoute,
        app: i64,
        user: i64,
        device: i64,
        version: Uuid,
    ) -> PlainDmPushResult {
        use PlainDmPushResult::{Sent, Terminal, Transient};
        if !route.web_push_eligible {
            return Terminal("browser_message_no_longer_eligible");
        }
        let Some(session_ref) = route.payload.data.get("session_ref") else {
            return Terminal("browser_message_address_unavailable");
        };
        let tenant = route.tenant_id;
        let pool = self.pool.clone();
        let load = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get_timeout(Duration::from_secs(1)).map_err(|_| "browser push storage unavailable")?;
            run_for_tenant(&mut conn, tenant, |conn| {
                diesel::sql_query("SELECT auth_session_id, sealed_subscription FROM ab_im.active_web_push_subscriptions($1,$2,$3)
                     WHERE device_id = $4 AND subscription_version = $5 /* tenant_scope_via_authority */")
                    .bind::<SqlUuid, _>(tenant).bind::<BigInt, _>(app).bind::<BigInt, _>(user)
                    .bind::<BigInt, _>(device).bind::<SqlUuid, _>(version)
                    .get_result::<SealedSubscription>(conn).optional()
            }).map_err(|_| "browser push subscription unavailable")
        }).await;
        let sealed = match load {
            Ok(Ok(Some(row))) => row,
            Ok(Ok(None)) => return Terminal("browser_subscription_inactive"),
            _ => return Transient("browser_push_storage_unavailable".into()),
        };
        let binding = WebPushBinding {
            tenant_id: tenant,
            app_id: app,
            user_id: user,
            device_id: device,
            auth_session_id: sealed.auth_session_id,
            version,
        };
        let Ok(subscription) = self.cipher.open(binding, &sealed.sealed_subscription) else {
            return Terminal("browser_subscription_ciphertext_unavailable");
        };
        let notification = Notification {
            session_ref,
            conversation_link: &route.web_conversation_link,
            sequence: route.sequence.to_string(),
            version,
        };
        let Ok(payload) = serde_json::to_vec(&notification) else {
            return Terminal("browser_notification_encoding_unavailable");
        };
        match self
            .transport
            .send(&subscription, &payload, chrono::Utc::now().timestamp())
            .await
        {
            Ok(WebPushOutcome::Accepted) => Sent,
            Ok(WebPushOutcome::Retry) => {
                Transient("browser_push_provider_temporarily_unavailable".into())
            }
            Ok(WebPushOutcome::ExpiredSubscription) => self.expire(binding).await,
            Ok(WebPushOutcome::CredentialRejected) => Terminal("browser_push_credentials_rejected"),
            Err(WebPushError::UntrustedOrigin) => Terminal("browser_push_origin_unconfigured"),
            Ok(WebPushOutcome::Rejected) | Err(_) => Terminal("browser_push_provider_rejected"),
        }
    }

    /// Retires only the version seen by the expired provider request.
    async fn expire(&self, binding: WebPushBinding) -> PlainDmPushResult {
        let pool = self.pool.clone();
        let cleanup = tokio::task::spawn_blocking(move || {
            let mut conn = pool
                .get_timeout(Duration::from_secs(1))
                .map_err(|_| "browser push storage unavailable")?;
            run_for_tenant(&mut conn, binding.tenant_id, |conn| {
                retire_subscription(
                    conn,
                    binding.tenant_id,
                    binding.app_id,
                    binding.user_id,
                    binding.device_id,
                    binding.version,
                )
            })
            .map_err(|_| "browser push cleanup unavailable")
        })
        .await;
        match cleanup {
            Ok(Ok(_)) => PlainDmPushResult::Terminal("browser_subscription_expired"),
            _ => PlainDmPushResult::Transient("browser_subscription_cleanup_unavailable".into()),
        }
    }
}
