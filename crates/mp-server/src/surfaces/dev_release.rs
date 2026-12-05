//! Developer release lifecycle endpoints.

use std::{sync::Arc, time::Duration};

use actix_web::{web, HttpMessage, HttpRequest};
use mp_contract::{
    server::{mount_scoped, Handle},
    DevAppsDelist, DevAppsDelistRequest, DevAppsDelistResponse, DevAppsRelist,
    DevAppsRelistRequest, DevAppsRelistResponse, DevReleasesCreate, DevReleasesCreateRequest,
    DevReleasesCreateResponse, DevReleasesList, DevReleasesListRequest, DevReleasesListResponse,
    DevReleasesRollback, DevReleasesRollbackRequest, DevReleasesRollbackResponse,
    DevReleasesRollout, DevReleasesRolloutRequest, DevReleasesRolloutResponse, MethodSpec,
};
use uuid::Uuid;

use crate::{
    errors::{ErrorCode, JsonApiError},
    idempotency::TxOutcome,
    middleware::{request_id::RequestId, TenantContext},
    repository::diesel_impl::release_lifecycle::{
        list_history, ChangeListing, CreateRelease, ListingAction, ListingResponse, ReleaseActor,
        ReleaseError, ReleasePackage, RollbackRelease, RolloutRelease,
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
    mount_scoped::<DevAppsRelist, _, _>(cfg, prefix, GuardedRelease(Relist), Envelope);
    mount_scoped::<DevReleasesRollback, _, _>(cfg, prefix, GuardedRelease(Rollback), Envelope);
    mount_scoped::<DevReleasesList, _, _>(cfg, prefix, GuardedRelease(History), Envelope);
    mount_scoped::<DevReleasesRollout, _, _>(cfg, prefix, GuardedRelease(Rollout), Envelope);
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
        let verified = verified_package(
            &request,
            runtime,
            tenant.tenant_id,
            &state.cfg.dist.package_bucket,
            prepared,
        )
        .await?;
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
        apply_listing::<DevAppsDelist>(request, path, body.reason, ListingAction::Delist).await
    }
}

#[derive(Clone, Copy)]
struct Relist;

impl Handle<DevAppsRelist> for Relist {
    type Error = JsonApiError;

    /// Restores the original release slots when the organization previously delisted the app.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: DevAppsRelistRequest,
    ) -> Result<DevAppsRelistResponse, JsonApiError> {
        apply_listing::<DevAppsRelist>(request, path, body.reason, ListingAction::Relist).await
    }
}

/// Executes the shared listing transaction and invalidates the committed snapshot.
async fn apply_listing<M>(
    request: HttpRequest,
    path: Vec<String>,
    reason: String,
    action: ListingAction,
) -> Result<M::Resp, JsonApiError>
where
    M: MethodSpec,
    M::Resp: From<ListingResponse> + Send + 'static,
{
    let (tenant, actor) = current_actor(&request)?;
    let replay = idempotent::tx_context::<M>(&request);
    if replay
        .as_ref()
        .is_some_and(|ctx| ctx.key.tenant_id != tenant.tenant_id)
    {
        return Err(JsonApiError::new(ErrorCode::PermissionDenied));
    }
    let command = ChangeListing {
        action,
        actor,
        app_ref: path
            .into_iter()
            .next()
            .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?,
        reason,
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
        command.commit::<M::Resp>(&mut conn, audit.as_deref())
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

#[derive(Clone, Copy)]
struct Rollback;

impl Handle<DevReleasesRollback> for Rollback {
    type Error = JsonApiError;

    /// Verifies the chosen historical package before applying a stable rollback.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: DevReleasesRollbackRequest,
    ) -> Result<DevReleasesRollbackResponse, JsonApiError> {
        let (tenant, actor) = current_actor(&request)?;
        let replay = idempotent::tx_context::<DevReleasesRollback>(&request);
        if replay
            .as_ref()
            .is_some_and(|ctx| ctx.key.tenant_id != tenant.tenant_id)
        {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied));
        }
        let command = Arc::new(RollbackRelease {
            actor,
            to_version_ref: body.to_version_ref,
            replay,
            app_ref: path
                .into_iter()
                .next()
                .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?,
        });
        let state = request
            .app_data::<web::Data<AppState>>()
            .ok_or_else(unavailable)?;
        let runtime = request
            .app_data::<web::Data<ReleaseRuntime>>()
            .ok_or_else(unavailable)?;
        let pool = state.pool.clone().ok_or_else(unavailable)?;
        let reader = pool.clone();
        let prepare = Arc::clone(&command);
        let prepared = web::block(move || {
            let mut conn = reader
                .get()
                .map_err(crate::repository::RepositoryError::from)?;
            prepare.prepare(&mut conn)
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(public_error)?;
        let verified = verified_package(
            &request,
            runtime,
            tenant.tenant_id,
            &state.cfg.dist.package_bucket,
            prepared,
        )
        .await?;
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
struct History;

impl Handle<DevReleasesList> for History {
    type Error = JsonApiError;

    /// Reads the application's release and event pages within its owning organization.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        query: DevReleasesListRequest,
    ) -> Result<DevReleasesListResponse, JsonApiError> {
        let (_, actor) = current_actor(&request)?;
        let app = path
            .into_iter()
            .next()
            .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?;
        let state = request
            .app_data::<web::Data<AppState>>()
            .ok_or_else(unavailable)?;
        let pool = state.pool.clone().ok_or_else(unavailable)?;
        let cursor = state.cursor.clone();
        web::block(move || {
            let mut conn = pool
                .get()
                .map_err(crate::repository::RepositoryError::from)?;
            list_history(&mut conn, &actor, &app, &query, &cursor)
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(public_error)
    }
}

#[derive(Clone, Copy)]
struct Rollout;

impl Handle<DevReleasesRollout> for Rollout {
    type Error = JsonApiError;

    /// Revalidates the candidate package, then applies a monotonic rollout under the application lock.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: DevReleasesRolloutRequest,
    ) -> Result<DevReleasesRolloutResponse, JsonApiError> {
        let (tenant, actor) = current_actor(&request)?;
        let replay = idempotent::tx_context::<DevReleasesRollout>(&request);
        if replay
            .as_ref()
            .is_some_and(|ctx| ctx.key.tenant_id != tenant.tenant_id)
        {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied));
        }
        let command = Arc::new(RolloutRelease {
            actor,
            ratio: body.ratio,
            replay,
            release_ref: path
                .into_iter()
                .next()
                .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?,
        });
        let state = request
            .app_data::<web::Data<AppState>>()
            .ok_or_else(unavailable)?;
        let runtime = request
            .app_data::<web::Data<ReleaseRuntime>>()
            .ok_or_else(unavailable)?;
        let pool = state.pool.clone().ok_or_else(unavailable)?;
        let reader = pool.clone();
        let prepare = Arc::clone(&command);
        let prepared = web::block(move || {
            let mut conn = reader
                .get()
                .map_err(crate::repository::RepositoryError::from)?;
            prepare.prepare(&mut conn)
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(public_error)?;
        let verified = verified_package(
            &request,
            runtime,
            tenant.tenant_id,
            &state.cfg.dist.package_bucket,
            prepared,
        )
        .await?;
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
            TxOutcome::Done((changed, response)) => {
                if let Some(app) = changed {
                    runtime.snapshot.invalidate(&tenant, app).await;
                }
                Ok(response)
            }
            TxOutcome::Replay(stored) => idempotent::settle(&request, TxOutcome::Replay(stored)),
            TxOutcome::Conflict => idempotent::settle(&request, TxOutcome::Conflict),
        }
    }
}

/// Settles preflight replays or verifies the authorized package in the configured store.
async fn verified_package(
    request: &HttpRequest,
    runtime: &ReleaseRuntime,
    tenant: Uuid,
    bucket: &str,
    prepared: TxOutcome<Option<ReleasePackage>>,
) -> Result<Option<ReleasePackage>, JsonApiError> {
    let package = idempotent::settle(request, prepared)?;
    match package {
        Some(package) if runtime.verify_package(tenant, bucket, &package).await => {
            Ok(Some(package))
        }
        _ => Ok(None),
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
