//! Signed distribution event ingestion.

use actix_web::{middleware::from_fn, web, HttpMessage, HttpRequest};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    DistEventsBatch, DistEventsBatchRequest, DistEventsBatchResponse,
};
use mp_miniapp::events::MAX_EVENTS_PER_BATCH;
use serde_json::json;

use crate::{
    errors::{ErrorCode, JsonApiError},
    middleware::rate_limit::dist_rate_limit::DistRateLimit,
    services::dist_events::write_batch,
};

use super::{
    device_registration::{verified_device_scope, DeviceRegistrationRuntime},
    host_signature::{verify_configured, HostContext},
    Envelope,
};

/// Mounts the catalog method behind raw-body Host signature verification.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<DistEventsBatch, _, _, _>(cfg, prefix, Events, Envelope, |resource| {
        resource.wrap(from_fn(verify_configured))
    });
}

#[derive(Clone, Copy)]
struct Events;

impl Handle<DistEventsBatch> for Events {
    type Error = JsonApiError;

    /// Commits the authenticated SDK batch and reports its terminal per-event counts.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: DistEventsBatchRequest,
    ) -> Result<DistEventsBatchResponse, Self::Error> {
        let scope = verified_device_scope(&request)?;
        if body.events.len() > MAX_EVENTS_PER_BATCH {
            return Err(JsonApiError::invalid_fields(&[("events", "too_many")]));
        }
        let host_key = request
            .extensions()
            .get::<HostContext>()
            .map(|host| host.host_key_id)
            .ok_or_else(|| unavailable("host context"))?;
        let limiter = request
            .app_data::<web::Data<DistRateLimit>>()
            .cloned()
            .ok_or_else(|| unavailable("quota"))?;
        DistRateLimit::check_events(limiter, &request, host_key).await?;
        let runtime = request
            .app_data::<web::Data<DeviceRegistrationRuntime>>()
            .ok_or_else(|| unavailable("runtime"))?;
        let device = runtime.device_digest(scope.tenant_id, &body.device).await?;
        let pool = runtime.pool.clone();
        let now = runtime.clock.now();
        let (accepted, dropped) = web::block(move || {
            let mut connection = pool.get()?;
            write_batch(&mut connection, scope, device, now, body)
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(|_| unavailable("database"))?;
        Ok(json!({"accepted": accepted, "dropped": dropped}))
    }
}

/// Keeps dependency failures free of raw event or credential data.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "distribution events unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
