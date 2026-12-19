//! Guarded developer metadata writes and their transactional consequences.

use std::sync::Arc;

use actix_web::{web, HttpMessage, HttpRequest};
use chrono::Utc;
use diesel::PgConnection;
use mp_contract::{
    server::{mount_scoped, Handle},
    DevAppsUpdate, DevAppsUpdateRequest, DevAppsUpdateResponse, MethodSpec,
};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use crate::{
    audit::{AuditDetails, AuditEntry, AuditLogManager, AuditWriter},
    errors::{ErrorCode, JsonApiError},
    idempotency::{store, tx, IdempotencyCtx, TxOutcome},
    middleware::{request_id::RequestId, TenantContext},
    outbox::{
        search::{IndexKind, SearchOp, SearchOutboxWriter},
        PostgresOutboxWriter, TenantTxConn,
    },
    repository::{
        diesel_impl::{
            app_metadata::{
                self, AppIconSource, AppMetadataError, VerifiedAppIcon, APP_ICON_MAX_BYTES,
            },
            TenantTx,
        },
        RepositoryError,
    },
};

use super::{
    console::{ConsolePrincipal, Guarded, PermissionChecker},
    idempotent, AppState, Envelope,
};

/// Mounts the generated developer PATCH method with its normal console envelope.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped::<DevAppsUpdate, _, _>(cfg, prefix, GuardedUpdate, Envelope);
}

#[derive(Clone, Copy)]
struct GuardedUpdate;

impl Handle<DevAppsUpdate> for GuardedUpdate {
    type Error = JsonApiError;

    /// Applies the catalog guard before checking the app or its idempotency record.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: DevAppsUpdateRequest,
    ) -> Result<DevAppsUpdateResponse, JsonApiError> {
        let permissions = request
            .app_data::<web::Data<dyn PermissionChecker>>()
            .cloned()
            .ok_or_else(unavailable)?;
        Guarded::new(Update, permissions.into_inner())
            .handle(request, path, body)
            .await
    }
}

#[derive(Clone, Copy)]
struct Update;

impl Handle<DevAppsUpdate> for Update {
    type Error = JsonApiError;

    /// Validates storage bytes before opening the transaction that writes the new revision.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: DevAppsUpdateRequest,
    ) -> Result<DevAppsUpdateResponse, JsonApiError> {
        let write = Arc::new(MetadataWrite::from_request(&request, path, body)?);
        let state = request
            .app_data::<web::Data<AppState>>()
            .ok_or_else(unavailable)?;
        let pool = state.pool.clone().ok_or_else(unavailable)?;
        let icon = if write.body.icon_file_id.is_some() {
            let inspect = Arc::clone(&write);
            let read_pool = pool.clone();
            let prepared = web::block(move || {
                let mut conn = read_pool.get().map_err(RepositoryError::from)?;
                inspect.prepare_icon(&mut conn)
            })
            .await
            .map_err(|_| unavailable())?
            .map_err(public_error)?;
            let source = match prepared {
                TxOutcome::Done(source) => source,
                TxOutcome::Replay(stored) => {
                    return idempotent::settle(&request, TxOutcome::Replay(stored))
                }
                TxOutcome::Conflict => return idempotent::settle(&request, TxOutcome::Conflict),
            };
            let stream = state
                .files
                .read()
                .await
                .download_file_stream(write.actor, source.file_id(), source.bucket())
                .await
                .map_err(|error| JsonApiError::new(error.code))?;
            let mut bytes = Vec::new();
            stream
                .take((APP_ICON_MAX_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .await
                .map_err(|error| {
                    tracing::warn!(%error, "mini-app icon read failed");
                    unavailable()
                })?;
            Some(source.verify(&bytes).map_err(public_error)?)
        } else {
            None
        };
        let audit = state.audit.clone();
        let outcome = web::block(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            write.apply(&mut conn, icon.as_ref(), audit.as_deref())
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(public_error)?;
        idempotent::settle(&request, outcome)
    }
}

struct MetadataWrite {
    tenant: Uuid,
    actor: i64,
    request_id: Uuid,
    app_ref: String,
    body: DevAppsUpdateRequest,
    replay: Option<IdempotencyCtx>,
}

impl MetadataWrite {
    /// Takes the actor and tenant from the verified console context.
    fn from_request(
        request: &HttpRequest,
        path: Vec<String>,
        body: DevAppsUpdateRequest,
    ) -> Result<Self, JsonApiError> {
        let extensions = request.extensions();
        let principal = extensions
            .get::<ConsolePrincipal>()
            .filter(|principal| principal.user_id > 0)
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let tenant = extensions
            .get::<TenantContext>()
            .filter(|context| !context.is_system_admin && context.tenant_id == principal.tenant_id)
            .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
        let request_id = extensions
            .get::<RequestId>()
            .and_then(|id| Uuid::parse_str(&id.0).ok())
            .ok_or_else(unavailable)?;
        let app_ref = path
            .into_iter()
            .next()
            .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?;
        let replay = idempotent::tx_context::<DevAppsUpdate>(request);
        if replay
            .as_ref()
            .is_some_and(|ctx| ctx.key.tenant_id != tenant.tenant_id)
        {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied));
        }
        Ok(Self {
            tenant: tenant.tenant_id,
            actor: principal.user_id,
            request_id,
            app_ref,
            body,
            replay,
        })
    }

    /// Checks authorization before replaying or obtaining an icon source.
    fn prepare_icon(
        &self,
        conn: &mut PgConnection,
    ) -> Result<TxOutcome<AppIconSource>, AppMetadataError> {
        TenantTx::run_with(conn, self.tenant, |conn| {
            app_metadata::lock_in(conn, self.tenant, self.actor, &self.app_ref)?;
            if let Some(outcome) = self.existing_response(conn)? {
                return Ok(outcome);
            }
            app_metadata::prepare_icon_in(conn, self.tenant, self.actor, &self.app_ref, &self.body)
                .map(TxOutcome::Done)
        })
    }

    /// Reads a live idempotency record inside the currently authorized tenant transaction.
    fn existing_response<T>(
        &self,
        conn: &mut PgConnection,
    ) -> Result<Option<TxOutcome<T>>, AppMetadataError> {
        let Some(ctx) = self.replay.as_ref() else {
            return Ok(None);
        };
        Ok(store::find(conn, &ctx.key, Utc::now())?.map(|stored| {
            if stored.request_hash == ctx.request_hash {
                TxOutcome::Replay(stored)
            } else {
                TxOutcome::Conflict
            }
        }))
    }

    /// Commits metadata, audit, projection intent and the response record together.
    fn apply(
        &self,
        conn: &mut PgConnection,
        icon: Option<&VerifiedAppIcon>,
        audit: Option<&AuditLogManager>,
    ) -> Result<TxOutcome<DevAppsUpdateResponse>, AppMetadataError> {
        TenantTx::run_with(conn, self.tenant, |conn| {
            let app = app_metadata::lock_in(conn, self.tenant, self.actor, &self.app_ref)?;
            if let Some(outcome) = self.existing_response(conn)? {
                return Ok(outcome);
            }
            let updated = app_metadata::update_locked_in(
                conn,
                self.tenant,
                self.actor,
                &app,
                &self.body,
                icon,
            )?;
            let now = Utc::now();
            let entry = AuditEntry {
                surface: "dev".into(),
                actor_kind: "user".into(),
                actor_id: self.actor.to_string(),
                action: DevAppsUpdate::ID.into(),
                resource_ref: updated.app_id.clone(),
                created_at: now,
                details: AuditDetails::Admin {
                    request_id: self.request_id,
                    before: serde_json::to_value(&app.before).map_err(RepositoryError::from)?,
                    after: serde_json::to_value(&updated).map_err(RepositoryError::from)?,
                },
            };
            let mut tenant_tx = TenantTxConn::new(conn, self.tenant);
            if let Some(audit) = audit {
                audit.write_in(&mut tenant_tx, entry)?;
            } else {
                AuditWriter.write_in(&mut tenant_tx, entry)?;
            }
            if metadata_changed(&app.before, &updated) {
                PostgresOutboxWriter.enqueue(
                    &mut tenant_tx,
                    IndexKind::MiniApps,
                    app.id,
                    SearchOp::Upsert,
                )?;
            }
            if let Some(ctx) = self.replay.as_ref() {
                let response = tx::success_envelope(&ctx.message, &updated)?;
                if store::insert(
                    conn,
                    &ctx.key,
                    &ctx.request_hash,
                    tx::SUCCESS_STATUS,
                    &response,
                    now,
                )? == store::InsertOutcome::Conflict
                {
                    // A different target or method may have reserved the same key concurrently.
                    return Err(JsonApiError::new(ErrorCode::RequestConflict).into());
                }
            }
            Ok(TxOutcome::Done(updated))
        })
    }
}

/// Compares the search-visible values, excluding the bookkeeping revision.
fn metadata_changed(before: &DevAppsUpdateResponse, after: &DevAppsUpdateResponse) -> bool {
    before.name != after.name
        || before.description != after.description
        || before.icon_file_id != after.icon_file_id
        || before.category != after.category
}

/// Preserves business rejects and masks database error details at the boundary.
fn public_error(error: AppMetadataError) -> JsonApiError {
    match error {
        AppMetadataError::Rejected(error) => error,
        AppMetadataError::Database(error) => {
            tracing::warn!(%error, "developer metadata transaction failed");
            unavailable()
        }
    }
}

/// Reports an unavailable dependency through the console API envelope.
fn unavailable() -> JsonApiError {
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
