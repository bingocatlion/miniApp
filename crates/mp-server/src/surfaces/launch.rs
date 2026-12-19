//! Distribution launch authorization and ticket issuance.

use std::{num::NonZeroU16, sync::Arc};

use actix_web::{
    http::header::CACHE_CONTROL,
    middleware::{from_fn, DefaultHeaders},
    web, HttpMessage, HttpRequest,
};
use chrono::SecondsFormat;
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    DistLaunchCheck, DistLaunchCheckRequest, DistLaunchCheckResponse,
};
use mp_kernel::ids::PublicIdKind;
use mp_miniapp::distribution::DiminaVersion;
use serde_json::json;
use uuid::Uuid;

use crate::{
    config::DistConfig,
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    middleware::{rate_limit::dist_rate_limit::DistRateLimit, TenantContext},
    monitoring::SystemMetrics,
    repository::diesel_impl::{
        device_key::{DeviceKeyRepository, DeviceScope},
        launch_ticket::{LaunchTicketIssuance, LaunchTicketRepository},
        release_snapshot::{load_launch_runtime_settings, TenantState},
    },
    services::{
        launch_check::{decide_launch, LaunchAction, LaunchDecision, LaunchDenialReason},
        manifest_release::{compatible_manifest_slot, select_manifest_slot},
        snapshot_reader::SnapshotReader,
    },
    worker::Clock,
};

use super::{
    device_registration::verified_device_scope,
    host_signature::{verify_for_launch, HostContext},
    Envelope,
};

/// Serving dependencies for startup authorization.
pub struct LaunchRuntime {
    pool: DbPool,
    snapshots: SnapshotReader,
    clock: Arc<dyn Clock>,
    metrics: Arc<SystemMetrics>,
    ticket_ttl_hours: NonZeroU16,
    #[cfg(feature = "redis-cache")]
    versions: Option<crate::services::dimina_version::DiminaVersionCache>,
}

impl LaunchRuntime {
    /// Bind launch authorization to the distribution pool and release reader.
    pub fn new(
        pool: DbPool,
        snapshots: SnapshotReader,
        clock: Arc<dyn Clock>,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            pool,
            snapshots,
            clock,
            metrics,
            ticket_ttl_hours: DistConfig::LAUNCH_TICKET_TTL_HOURS,
            #[cfg(feature = "redis-cache")]
            versions: None,
        }
    }

    /// Selects the deployed lifetime for newly issued tickets.
    pub fn with_ticket_ttl_hours(mut self, hours: NonZeroU16) -> Self {
        self.ticket_ttl_hours = hours;
        self
    }

    /// Enable publishing the authenticated device's runtime version for manifest selection.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: mp_infra::cache::CacheClient) -> Self {
        self.versions = Some(crate::services::dimina_version::DiminaVersionCache::new(
            client,
        ));
        self
    }

    /// Remember the version when shared storage is configured.
    async fn remember_version(&self, device: Uuid, version: Option<&DiminaVersion>) {
        #[cfg(feature = "redis-cache")]
        if let (Some(cache), Some(version)) = (&self.versions, version) {
            if cache.record(device, version).await.is_err() {
                tracing::warn!("launch device version cache write unavailable");
            }
        }
        #[cfg(not(feature = "redis-cache"))]
        let _ = (device, version);
    }

    /// Report the denied launch and its treatment of the local installation.
    fn deny(&self, reason: LaunchDenialReason, action: LaunchAction) -> DistLaunchCheckResponse {
        self.metrics
            .record_launch_check(LaunchDecision::Denied { reason, action });
        json!({"allowed": false, "reason": reason, "action": action, "launch_ticket": null})
    }
}

/// Mount the host-signed launch contract with ADR-0003's suspension policy.
pub fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<DistLaunchCheck, _, _, _>(
        cfg,
        prefix,
        LaunchCheck,
        Envelope,
        |resource| {
            resource
                .wrap(from_fn(verify_for_launch))
                .wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
        },
    );
}

#[derive(Clone, Copy)]
struct LaunchCheck;

impl Handle<DistLaunchCheck> for LaunchCheck {
    type Error = JsonApiError;

    /// Evaluate launch from the authenticated host, current device, and assigned release.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: DistLaunchCheckRequest,
    ) -> Result<DistLaunchCheckResponse, Self::Error> {
        let scope = verified_device_scope(&request)?;
        let (tenant, environment) = {
            let extensions = request.extensions();
            let tenant = extensions
                .get::<TenantContext>()
                .ok_or_else(|| unavailable("tenant"))?;
            let host = extensions
                .get::<HostContext>()
                .ok_or_else(|| unavailable("host"))?;
            (tenant.clone(), host.environment.clone())
        };
        let device = PublicIdKind::DeviceKey
            .decode(&body.device_key_ref)
            .map(Uuid::from_u128)
            .ok_or_else(unknown_device)?;
        let runtime = request
            .app_data::<web::Data<LaunchRuntime>>()
            .ok_or_else(|| unavailable("runtime"))?;
        let hash = verified_hash(&runtime.pool, scope, device).await?;
        if let Some(limiter) = request.app_data::<web::Data<DistRateLimit>>().cloned() {
            DistRateLimit::check_launch(limiter, &request, device).await?;
        }
        if tenant.tenant_status == "suspended" {
            return Ok(runtime.deny(LaunchDenialReason::Suspended, LaunchAction::Keep));
        }
        let version = dimina_version(&request)?;
        runtime.remember_version(device, version.as_ref()).await;

        let snapshot = runtime
            .snapshots
            .read_manifest(&tenant, body.app_id)
            .await
            .map_err(|_| unavailable("snapshot"))?;
        if let LaunchDecision::Denied { reason, action } = decide_launch(
            TenantState::Active,
            snapshot.as_deref(),
            scope.host_app_id,
            &hash,
            version.as_ref(),
        ) {
            return Ok(runtime.deny(reason, action));
        }
        let snapshot = snapshot.ok_or_else(|| unavailable("allowed release missing"))?;
        let selected = select_manifest_slot(&snapshot, &hash)?;
        let slot = compatible_manifest_slot(&snapshot, selected, version.as_ref())?;
        let pool = runtime.pool.clone();
        let clock = runtime.clock.clone();
        let miniapp = snapshot.miniapp_id;
        let version_code = slot.version_code;
        let ticket_ttl_hours = runtime.ticket_ttl_hours;
        let (policy, path, issuance) = web::block(move || {
            let mut connection = pool.get().map_err(|_| unavailable("pool"))?;
            let mut policy = load_launch_runtime_settings(
                &mut connection,
                scope.tenant_id,
                miniapp,
                Some(version_code),
                &environment,
            )
            .map_err(|_| unavailable("runtime policy"))?
            .ok_or_else(|| unavailable("app runtime policy missing"))?;
            let path = policy
                .entry_path
                .take()
                .ok_or_else(|| unavailable("package entry missing"))?;
            let issuance = LaunchTicketRepository::issue_for_device_with_ttl(
                &mut connection,
                scope,
                miniapp,
                device,
                clock.now(),
                ticket_ttl_hours,
            )
            .map_err(|_| unavailable("ticket"))?;
            Ok::<_, JsonApiError>((policy, path, issuance))
        })
        .await
        .map_err(|_| unavailable("ticket task"))??;
        let ticket = match issuance {
            LaunchTicketIssuance::Issued(ticket) => ticket,
            LaunchTicketIssuance::TenantSuspended => {
                return Ok(runtime.deny(LaunchDenialReason::Suspended, LaunchAction::Keep));
            }
            LaunchTicketIssuance::DeviceUnknown => return Err(unknown_device()),
        };
        runtime.metrics.record_launch_check(LaunchDecision::Allowed);
        Ok(json!({
            "allowed": true,
            "launch_ticket": ticket.token.expose(),
            "ticket_expires_at": ticket.binding.expires_at.to_rfc3339_opts(SecondsFormat::Millis, true),
            "app_id": policy.app_id,
            "path": path,
            "version_code": version_code,
            "version_name": slot.version_name,
            "capabilities": snapshot.capabilities,
            "scopes": snapshot.approved_scopes,
            "allowed_domains": policy.allowed_domains
        }))
    }
}

/// Resolve the bucketing input only after verifying the device's host ownership.
async fn verified_hash(
    pool: &DbPool,
    scope: DeviceScope,
    device: Uuid,
) -> Result<[u8; 32], JsonApiError> {
    let pool = pool.clone();
    web::block(move || {
        let mut connection = pool.get().map_err(|_| unavailable("pool"))?;
        DeviceKeyRepository::launch_device_hash(&mut connection, scope, device)
            .map_err(|_| unavailable("device"))?
            .ok_or_else(unknown_device)
    })
    .await
    .map_err(|_| unavailable("device task"))?
}

/// Accept one semantic-version header when supplied.
fn dimina_version(request: &HttpRequest) -> Result<Option<DiminaVersion>, JsonApiError> {
    let mut values = request.headers().get_all("x-dimina-version");
    let Some(first) = values.next() else {
        return Ok(None);
    };
    let invalid = || JsonApiError::invalid_fields(&[("X-Dimina-Version", "invalid")]);
    if values.next().is_some() {
        return Err(invalid());
    }
    first
        .to_str()
        .ok()
        .and_then(|value| value.parse().ok())
        .map(Some)
        .ok_or_else(invalid)
}

/// Report a device outside the active authenticated host scope.
fn unknown_device() -> JsonApiError {
    JsonApiError::new(ErrorCode::HostKeyInvalid).with_details(json!({"reason": "device_unknown"}))
}

/// Report an operational failure without exposing credentials.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "launch authorization unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
