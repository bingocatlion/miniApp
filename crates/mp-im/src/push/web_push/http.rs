//! Device-authorized Web Push subscription resources for the independent gateway.

use super::{
    delivery::WebPushDelivery,
    registry::{WebPushBinding, WebPushSubscriptionCipher},
    WebPushSubscription, WebPushTransport,
};
use crate::{envelope::rpc::PgPool, protocol::Wire2EnvelopeHost, tenancy::run_for_tenant};
use actix_web::{
    error,
    http::{header, StatusCode},
    middleware::DefaultHeaders,
    web, HttpRequest, HttpResponse,
};
use diesel::{
    sql_types::{BigInt, Binary, Bool, Nullable, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;
use uuid::Uuid;

const SUBSCRIPTION_PATH: &str = "/api/v1/web-push/subscription";
const MAX_REQUEST_BODY: usize = 4096;

/// Holds the server-side signing, storage and exact host configuration used by the HTTP route.
pub struct WebPushHttp {
    pool: PgPool,
    hosts: Vec<Wire2EnvelopeHost>,
    transport: Arc<WebPushTransport>,
    cipher: Arc<WebPushSubscriptionCipher>,
    connections: Arc<Semaphore>,
}

impl WebPushHttp {
    /// Shares one bounded authority lookup budget across all HTTP workers.
    pub fn new(
        pool: PgPool,
        hosts: Vec<Wire2EnvelopeHost>,
        transport: WebPushTransport,
        cipher: WebPushSubscriptionCipher,
    ) -> Self {
        Self {
            pool,
            hosts,
            transport: Arc::new(transport),
            cipher: Arc::new(cipher),
            connections: Arc::new(Semaphore::new(4)),
        }
    }

    /// Shares the same provider origins, VAPID credential and storage key with the IM dispatcher.
    pub fn delivery(&self) -> WebPushDelivery {
        WebPushDelivery::new(
            self.pool.clone(),
            self.transport.clone(),
            self.cipher.clone(),
        )
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubscriptionRequest {
    app_ref: String,
    #[serde(flatten)]
    operation: SubscriptionOperation,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum SubscriptionOperation {
    Status,
    Enable {
        endpoint: String,
        p256dh: String,
        auth: String,
        previous: Option<Uuid>,
        version: Uuid,
    },
    Disable {
        version: Uuid,
    },
}

#[derive(QueryableByName)]
struct BrowserScope {
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = SqlUuid)]
    auth_session_id: Uuid,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    subscription_version: Option<Uuid>,
    #[diesel(sql_type = Bool)]
    enabled: bool,
}

#[derive(QueryableByName)]
struct Applied {
    #[diesel(sql_type = Bool)]
    applied: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SubscriptionState {
    public_key: String,
    version: Option<Uuid>,
    enabled: bool,
}

/// Registers the bounded subscription route on the independent gateway.
pub fn configure(config: &mut web::ServiceConfig) {
    config.service(
        web::resource(SUBSCRIPTION_PATH)
            .wrap(DefaultHeaders::new().add((header::CACHE_CONTROL, "no-store")))
            .app_data(
                web::JsonConfig::default()
                    .limit(MAX_REQUEST_BODY)
                    .error_handler(|_, _| error::ErrorBadRequest("invalid browser push request")),
            )
            .route(web::post().to(subscription)),
    );
}

/// Resolves browser push configuration and applies device-local changes.
async fn subscription(
    http: HttpRequest,
    body: web::Json<SubscriptionRequest>,
    service: Option<web::Data<WebPushHttp>>,
) -> HttpResponse {
    let Some(service) = service else {
        return HttpResponse::NotFound().finish();
    };
    let mut headers = http.headers().get_all(header::AUTHORIZATION);
    let digest = headers
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Device "))
        .and_then(|value| OpaqueToken::presented_hash(TokenPrefix::DeviceSession, value));
    let Some(digest) = digest.filter(|_| headers.next().is_none()) else {
        return HttpResponse::Unauthorized().finish();
    };
    let body = body.into_inner();
    let Some(host) = service
        .hosts
        .iter()
        .find(|host| host.app_ref == body.app_ref)
        .cloned()
    else {
        return HttpResponse::Unauthorized().finish();
    };
    let Ok(slot) = service.connections.clone().try_acquire_owned() else {
        return HttpResponse::ServiceUnavailable().finish();
    };
    let work = web::block(move || {
        let _slot = slot;
        let mut conn = service.pool.get_timeout(Duration::from_secs(1)).ok();
        conn.as_mut().and_then(|conn| {
            run_for_tenant(conn, host.tenant_id, |conn| {
                service.apply(conn, &host, &digest, body.operation)
            })
            .ok()
        })
    })
    .await;
    match work {
        Ok(Some(Ok(state))) => HttpResponse::Ok().json(state),
        Ok(Some(Err(status))) => HttpResponse::build(status).finish(),
        _ => HttpResponse::ServiceUnavailable().finish(),
    }
}

impl WebPushHttp {
    /// Resolves only the request's own browser session before touching a subscription.
    fn apply(
        &self,
        conn: &mut PgConnection,
        host: &Wire2EnvelopeHost,
        digest: &[u8; 32],
        operation: SubscriptionOperation,
    ) -> diesel::QueryResult<Result<SubscriptionState, StatusCode>> {
        let scope = diesel::sql_query(
            "SELECT * FROM mp_im.read_web_push_browser($1,$2,$3) /* tenant_scope_via_authority */",
        )
        .bind::<SqlUuid, _>(host.tenant_id)
        .bind::<BigInt, _>(host.app_id)
        .bind::<Binary, _>(digest.as_slice())
        .get_result::<BrowserScope>(conn)
        .optional()?;
        let Some(scope) = scope else {
            return Ok(Err(StatusCode::UNAUTHORIZED));
        };
        let previous_state = (scope.subscription_version, scope.enabled);
        let (version, enabled) = match operation {
            SubscriptionOperation::Status => previous_state,
            SubscriptionOperation::Enable {
                endpoint,
                p256dh,
                auth,
                previous,
                version,
            } => {
                let parsed =
                    WebPushSubscription::new(&endpoint, &p256dh, &auth).and_then(|subscription| {
                        self.transport
                            .validate_destination(&subscription)
                            .map(|()| subscription)
                    });
                let Ok(subscription) = parsed else {
                    return Ok(Err(StatusCode::BAD_REQUEST));
                };
                if version.is_nil() || previous.is_some_and(|value| value.is_nil()) {
                    return Ok(Err(StatusCode::BAD_REQUEST));
                }
                let binding = WebPushBinding {
                    tenant_id: host.tenant_id,
                    app_id: host.app_id,
                    user_id: scope.user_id,
                    device_id: scope.device_id,
                    auth_session_id: scope.auth_session_id,
                    version,
                };
                let Ok(sealed) = self.cipher.seal(binding, &subscription) else {
                    return Ok(Err(StatusCode::SERVICE_UNAVAILABLE));
                };
                if !bind(conn, binding, previous, &sealed)? {
                    return Ok(Err(StatusCode::CONFLICT));
                }
                (Some(version), true)
            }
            SubscriptionOperation::Disable { version } => {
                if !disable(conn, host, &scope, version)? {
                    return Ok(Err(StatusCode::CONFLICT));
                }
                (Some(version), false)
            }
        };
        tracing::debug!(
            app_id = host.app_id,
            enabled,
            "resolved Web Push subscription state"
        );
        Ok(Ok(SubscriptionState {
            public_key: self.transport.public_key(),
            version,
            enabled,
        }))
    }
}

/// Retires the exact version and gives its tombstone to the authorized session.
fn disable(
    conn: &mut PgConnection,
    host: &Wire2EnvelopeHost,
    scope: &BrowserScope,
    version: Uuid,
) -> diesel::QueryResult<bool> {
    diesel::sql_query(
        "WITH retired AS (
            UPDATE ab_im.web_push_subscriptions AS subscription SET auth_session_id = $5, sealed_subscription = NULL
            WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4
              AND subscription_version = $6
              AND (auth_session_id = $5 OR mp_im.can_transfer_web_push_session(
                  $1, $2, $3, $4, subscription.auth_session_id, $5, statement_timestamp()))
            RETURNING 1
        ) SELECT EXISTS (SELECT 1 FROM retired) AS applied /* tenant_scope_via_authority */",
    )
    .bind::<SqlUuid, _>(host.tenant_id)
    .bind::<BigInt, _>(host.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(scope.device_id)
    .bind::<SqlUuid, _>(scope.auth_session_id)
    .bind::<SqlUuid, _>(version)
    .get_result::<Applied>(conn)
    .map(|result| result.applied)
}

/// Enforces the previous subscription version while persisting only ciphertext.
fn bind(
    conn: &mut PgConnection,
    owner: WebPushBinding,
    previous: Option<Uuid>,
    sealed: &[u8],
) -> diesel::QueryResult<bool> {
    diesel::sql_query("SELECT ab_im.bind_web_push_subscription($1,$2,$3,$4,$5,$6,$7,$8) AS applied /* tenant_scope_via_authority */")
        .bind::<SqlUuid, _>(owner.tenant_id).bind::<BigInt, _>(owner.app_id)
        .bind::<BigInt, _>(owner.user_id).bind::<BigInt, _>(owner.device_id)
        .bind::<SqlUuid, _>(owner.auth_session_id).bind::<Nullable<SqlUuid>, _>(previous)
        .bind::<SqlUuid, _>(owner.version).bind::<Binary, _>(sealed).get_result::<Applied>(conn)
        .map(|result| result.applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{http::StatusCode, test, App};

    #[tokio::test]
    async fn should_hide_the_subscription_resource_when_browser_push_is_unconfigured() {
        let app = test::init_service(App::new().configure(configure)).await;
        let request = test::TestRequest::post()
            .uri(SUBSCRIPTION_PATH)
            .set_json(serde_json::json!({"appRef":"test","action":"status"}))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    }
}
