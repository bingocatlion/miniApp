//! Developer release lifecycle endpoints.

use std::{sync::Arc, time::Duration};

use actix_web::{web, HttpMessage, HttpRequest};
use mp_contract::{
    server::{mount_scoped, Handle},
    DevAppsDelist, DevAppsDelistRequest, DevAppsDelistResponse, DevReleasesCreate,
    DevReleasesCreateRequest, DevReleasesCreateResponse, MethodSpec,
};
use uuid::Uuid;

use crate::{
    errors::{ErrorCode, JsonApiError},
    idempotency::TxOutcome,
    middleware::{request_id::RequestId, TenantContext},
    repository::diesel_impl::release_lifecycle::{
        CreateRelease, DelistRelease, ReleaseActor, ReleaseError, ReleasePackage,
    },
    services::snapshot_reader::SnapshotReader,
    storage::{package_integrity::matches_package_digest, ObjectKey, StorageBackend},
};

use super::{
    console::{ConsolePrincipal, Guarded, PermissionChecker},
    idempotent, AppState, Envelope,
};

/// Storage and post-commit cache dependencies of the developer release routes.
pub struct ReleaseRuntime {
    storage: Arc<dyn StorageBackend>,
    snapshot: SnapshotReader,
}

impl ReleaseRuntime {
    /// Shares the process storage backend and release snapshot invalidator.
    pub fn new(storage: Arc<dyn StorageBackend>, snapshot: SnapshotReader) -> Self {
        Self { storage, snapshot }
    }

    /// Verifies an authorized object's actual bytes before acquiring the app write lock.
    async fn verify_package(&self, tenant: Uuid, bucket: &str, package: &ReleasePackage) -> bool {
        let Some(key) = ObjectKey::stored_package(&package.key, tenant, package.app) else {
            return false;
        };
        if !(1..=crate::storage::package_integrity::MAX_PACKAGE_BYTES).contains(&package.size) {
            return false;
        }
        let verified = tokio::time::timeout(Duration::from_secs(10), async {
            let metadata = self.storage.get_metadata(bucket, key.as_str()).await?;
            if metadata.size != package.size {
                return Ok(false);
            }
            let stream = self.storage.download_stream(bucket, key.as_str()).await?;
            matches_package_digest(stream, package.size, &package.sha256)
                .await
                .map_err(crate::storage::StorageError::from)
        })
        .await;
        if !matches!(verified, Ok(Ok(true))) {
            tracing::debug!(tenant_id = %tenant, app_id = %package.app, "release package failed verification");
            return false;
        }
        true
    }
}

/// Registers the release and listing methods inside the developer scope.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped::<DevReleasesCreate, _, _>(cfg, prefix, GuardedRelease(Create), Envelope);
    mount_scoped::<DevAppsDelist, _, _>(cfg, prefix, GuardedRelease(Delist), Envelope);
}

#[derive(Clone, Copy)]
struct GuardedRelease<H>(H);

impl<M, H> Handle<M> for GuardedRelease<H>
where
    M: MethodSpec + 'static,
    H: Handle<M, Error = JsonApiError> + Copy,
{
    type Error = JsonApiError;

    /// Applies the standard developer catalog guard before dispatching the command.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: M::Req,
    ) -> Result<M::Resp, JsonApiError> {
        let permissions = request
            .app_data::<web::Data<dyn PermissionChecker>>()
            .cloned()
            .ok_or_else(unavailable)?;
        Guarded::new(self.0, permissions.into_inner())
            .handle(request, path, body)
            .await
    }
}

#[derive(Clone, Copy)]
struct Create;

impl Handle<DevReleasesCreate> for Create {
    type Error = JsonApiError;

    /// Validates the package, commits the release transaction, and evicts its snapshot.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: DevReleasesCreateRequest,
    ) -> Result<DevReleasesCreateResponse, JsonApiError> {
        let (tenant, actor) = current_actor(&request)?;
        let replay = idempotent::tx_context::<DevReleasesCreate>(&request);
        if replay
            .as_ref()
            .is_some_and(|ctx| ctx.key.tenant_id != tenant.tenant_id)
        {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied));
        }
        let command = Arc::new(CreateRelease {
            actor,
            app_ref: path
                .into_iter()
                .next()
                .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?,
            body,
            replay,
        });
        let state = request
            .app_data::<web::Data<AppState>>()
            .ok_or_else(unavailable)?;
        let runtime = request
            .app_data::<web::Data<ReleaseRuntime>>()
            .ok_or_else(unavailable)?;
        let pool = state.pool.clone().ok_or_else(unavailable)?;
        let prepare = Arc::clone(&command);
        let reader = pool.clone();
        let prepared = web::block(move || {
            let mut conn = reader
                .get()
                .map_err(crate::repository::RepositoryError::from)?;
            prepare.prepare(&mut conn)
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(public_error)?;
        let package = match prepared {
            TxOutcome::Done(package) => package,
            TxOutcome::Replay(stored) => {
                return idempotent::settle(&request, TxOutcome::Replay(stored))
            }
            TxOutcome::Conflict => return idempotent::settle(&request, TxOutcome::Conflict),
        };
        let verified = match package {
            Some(package)
                if runtime
                    .verify_package(tenant.tenant_id, &state.cfg.dist.package_bucket, &package)
                    .await =>
            {
                Some(package)
            }
            _ => None,
        };
        let audit = state.audit.clone();
        let written = web::block(move || {
            let mut conn = pool
                .get()
                .map_err(crate::repository::RepositoryError::from)?;
            command.commit(&mut conn, verified.as_ref(), audit.as_deref())
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(public_error)?;
        match written {
            TxOutcome::Done((app, response)) => {
                runtime.snapshot.invalidate(&tenant, app).await;
                Ok(response)
            }
            TxOutcome::Replay(stored) => idempotent::settle(&request, TxOutcome::Replay(stored)),
            TxOutcome::Conflict => idempotent::settle(&request, TxOutcome::Conflict),
        }
    }
}

#[derive(Clone, Copy)]
struct Delist;

impl Handle<DevAppsDelist> for Delist {
    type Error = JsonApiError;

    /// Applies the organization-scoped listing transition and evicts the committed snapshot.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: DevAppsDelistRequest,
    ) -> Result<DevAppsDelistResponse, JsonApiError> {
        let (tenant, actor) = current_actor(&request)?;
        let replay = idempotent::tx_context::<DevAppsDelist>(&request);
        if replay
            .as_ref()
            .is_some_and(|ctx| ctx.key.tenant_id != tenant.tenant_id)
        {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied));
        }
        let command = DelistRelease {
            actor,
            app_ref: path
                .into_iter()
                .next()
                .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?,
            reason: body.reason,
            replay,
        };
        let state = request
            .app_data::<web::Data<AppState>>()
            .ok_or_else(unavailable)?;
        let runtime = request
            .app_data::<web::Data<ReleaseRuntime>>()
            .ok_or_else(unavailable)?;
        let pool = state.pool.clone().ok_or_else(unavailable)?;
        let audit = state.audit.clone();
        let written = web::block(move || {
            let mut conn = pool
                .get()
                .map_err(crate::repository::RepositoryError::from)?;
            command.commit(&mut conn, audit.as_deref())
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(public_error)?;
        match written {
            TxOutcome::Done((app, response)) => {
                runtime.snapshot.invalidate(&tenant, app).await;
                Ok(response)
            }
            TxOutcome::Replay(stored) => idempotent::settle(&request, TxOutcome::Replay(stored)),
            TxOutcome::Conflict => idempotent::settle(&request, TxOutcome::Conflict),
        }
    }
}

/// Takes the application actor and tenant only from the verified console extensions.
fn current_actor(request: &HttpRequest) -> Result<(TenantContext, ReleaseActor), JsonApiError> {
    let extensions = request.extensions();
    let principal = extensions
        .get::<ConsolePrincipal>()
        .filter(|actor| actor.user_id > 0)
        .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
    let tenant = extensions
        .get::<TenantContext>()
        .filter(|tenant| !tenant.is_system_admin && tenant.tenant_id == principal.tenant_id)
        .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
    let request_id = extensions
        .get::<RequestId>()
        .and_then(|id| Uuid::parse_str(&id.0).ok())
        .ok_or_else(unavailable)?;
    Ok((
        tenant.clone(),
        ReleaseActor {
            tenant: tenant.tenant_id,
            user: principal.user_id,
            request_id,
        },
    ))
}

/// Preserves expected business errors and masks database failures.
fn public_error(error: ReleaseError) -> JsonApiError {
    match error {
        ReleaseError::Rejected(error) => error,
        ReleaseError::Repository(error) => {
            tracing::warn!(%error, "developer release transaction failed");
            unavailable()
        }
    }
}

/// Reports that the release service could not process the request.
fn unavailable() -> JsonApiError {
    JsonApiError::new(ErrorCode::General)
}
