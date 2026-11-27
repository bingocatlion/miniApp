//! Tenant administration of encrypted host push credentials.

use std::sync::Arc;

use actix_web::{web, HttpMessage, HttpRequest};
use diesel::{
    sql_types::{BigInt, Binary, Text, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_contract::{
    server::Handle, TenantHostAppsPushCredentialsDelete, TenantHostAppsPushCredentialsPut,
};
use serde_json::{json, Value};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    audit::{AuditDetails, AuditEntry, AuditWriter},
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    idempotency::tx,
    middleware::TenantContext,
    outbox::TenantTxConn,
    repository::{diesel_impl::TenantTx, RepositoryError},
    security::kms::KmsEnvelope,
    worker::Clock,
};

use super::{
    console::{ConsolePrincipal, Guarded, PermissionChecker},
    idempotent, mount_method,
};

/// PostgreSQL and KMS dependencies for the tenant push credential endpoints.
pub struct PushCredentialRuntime {
    pool: DbPool,
    kms: Arc<dyn KmsEnvelope>,
    wrapping_key_ref: String,
    clock: Arc<dyn Clock>,
}

impl PushCredentialRuntime {
    /// Uses the identity database and a named KMS key for push credentials.
    pub fn new(
        pool: DbPool,
        kms: Arc<dyn KmsEnvelope>,
        wrapping_key_ref: impl Into<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            pool,
            kms,
            wrapping_key_ref: wrapping_key_ref.into(),
            clock,
        }
    }
}

/// Mounts the optional credential endpoint after console authorization.
pub(super) fn mount(
    cfg: &mut web::ServiceConfig,
    prefix: &str,
    permissions: Arc<dyn PermissionChecker>,
) {
    mount_method::<TenantHostAppsPushCredentialsPut, _>(
        cfg,
        prefix,
        Guarded::new(PutPushCredential, permissions.clone()),
    );
    mount_method::<TenantHostAppsPushCredentialsDelete, _>(
        cfg,
        prefix,
        Guarded::new(DeletePushCredential, permissions),
    );
}

#[derive(Clone, Copy)]
struct PutPushCredential;

impl Handle<TenantHostAppsPushCredentialsPut> for PutPushCredential {
    type Error = JsonApiError;

    /// Wraps the submitted credential and returns the revision of the committed record.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        body: Value,
    ) -> Result<Value, JsonApiError> {
        let target = EditTarget::from_request(&request, path)?;
        target.validate_credential(&body)?;
        let runtime = request
            .app_data::<web::Data<PushCredentialRuntime>>()
            .ok_or_else(|| unavailable("runtime"))?;
        target.authorize(&runtime.pool).await?;
        let sealed = {
            let plaintext =
                Zeroizing::new(serde_json::to_vec(&body).map_err(|_| unavailable("encoding"))?);
            runtime
                .kms
                .wrap(&runtime.wrapping_key_ref, &plaintext)
                .await
                .map_err(|_| unavailable("kms"))?
        };
        let pool = runtime.pool.clone();
        let now = runtime.clock.now();
        let idempotency = idempotent::tx_context::<TenantHostAppsPushCredentialsPut>(&request);
        let outcome = web::block(move || {
            let mut conn = pool.get()?;
            tx::run(&mut conn, target.tenant_id, idempotency.as_ref(), |db| {
                let host_id = target.authorized_host(db)?;
                let row = diesel::sql_query(
                    "INSERT INTO mp_identity.push_credential AS c (host_app_id, provider, credential_enc)
                     VALUES ($1, $2, $3)
                     ON CONFLICT (host_app_id, provider) DO UPDATE
                     SET credential_enc = EXCLUDED.credential_enc, revision = c.revision + 1
                     RETURNING revision",
                )
                .bind::<SqlUuid, _>(host_id)
                .bind::<Text, _>(&target.provider)
                .bind::<Binary, _>(&sealed)
                .get_result::<CredentialRevision>(db)?;
                target.audit(db, "push_credential.put", now)?;
                tracing::debug!(host_app_id = %host_id, provider = target.provider, revision = row.revision,
                    "prepared host push credential write");
                Ok(json!({"revision": row.revision}))
            })
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(edit_error)?;
        idempotent::settle(&request, outcome)
    }
}

#[derive(Clone, Copy)]
struct DeletePushCredential;

impl Handle<TenantHostAppsPushCredentialsDelete> for DeletePushCredential {
    type Error = JsonApiError;

    /// Removes the active key material while preserving the cache revision history.
    async fn handle(
        &self,
        request: HttpRequest,
        path: Vec<String>,
        _body: Value,
    ) -> Result<Value, JsonApiError> {
        let target = EditTarget::from_request(&request, path)?;
        let runtime = request
            .app_data::<web::Data<PushCredentialRuntime>>()
            .ok_or_else(|| unavailable("runtime"))?;
        let pool = runtime.pool.clone();
        let now = runtime.clock.now();
        let idempotency = idempotent::tx_context::<TenantHostAppsPushCredentialsDelete>(&request);
        let outcome = web::block(move || {
            let mut conn = pool.get()?;
            tx::run(&mut conn, target.tenant_id, idempotency.as_ref(), |db| {
                let host_id = target.authorized_host(db)?;
                let changed = diesel::sql_query(
                    "UPDATE mp_identity.push_credential
                     SET credential_enc = NULL, revision = revision + 1
                     WHERE host_app_id = $1 AND provider = $2 AND credential_enc IS NOT NULL",
                )
                .bind::<SqlUuid, _>(host_id)
                .bind::<Text, _>(&target.provider)
                .execute(db)?
                    == 1;
                if changed {
                    target.audit(db, "push_credential.delete", now)?;
                }
                tracing::debug!(host_app_id = %host_id, provider = target.provider, changed,
                    "prepared host push credential removal");
                Ok(json!({"deleted": changed}))
            })
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(edit_error)?;
        idempotent::settle(&request, outcome)
    }
}

#[derive(Clone)]
struct EditTarget {
    tenant_id: Uuid,
    user_id: i64,
    host_ref: String,
    provider: String,
}

#[derive(QueryableByName)]
struct HostId {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

#[derive(QueryableByName)]
struct CredentialRevision {
    #[diesel(sql_type = BigInt)]
    revision: i64,
}

impl EditTarget {
    /// Takes the actor and tenant from the verified console request.
    fn from_request(request: &HttpRequest, path: Vec<String>) -> Result<Self, JsonApiError> {
        let [host_ref, provider] = <[String; 2]>::try_from(path)
            .map_err(|_| JsonApiError::invalid_fields(&[("host", "invalid")]))?;
        if !matches!(provider.as_str(), "apns" | "fcm" | "harmony") {
            return Err(JsonApiError::invalid_fields(&[("provider", "invalid")]));
        }
        let ext = request.extensions();
        let actor = ext
            .get::<ConsolePrincipal>()
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let tenant = ext
            .get::<TenantContext>()
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        if actor.tenant_id != tenant.tenant_id {
            return Err(JsonApiError::new(ErrorCode::PermissionDenied));
        }
        Ok(Self {
            tenant_id: tenant.tenant_id,
            user_id: actor.user_id,
            host_ref,
            provider,
        })
    }

    /// Checks each provider's required non-empty string fields without reflecting values.
    fn validate_credential(&self, body: &Value) -> Result<(), JsonApiError> {
        let required: &[&'static str] = match self.provider.as_str() {
            "apns" => &["team_id", "key_id", "topic", "private_key"],
            "fcm" => &["project_id", "client_email", "private_key"],
            "harmony" => &["project_id", "key_id", "sub_account", "private_key"],
            _ => return Err(JsonApiError::invalid_fields(&[("provider", "invalid")])),
        };
        let invalid = required
            .iter()
            .find(|&&field| !body[field].as_str().is_some_and(|s| !s.trim().is_empty()));
        if let Some(field) = invalid {
            return Err(JsonApiError::invalid_fields(&[(field, "required")]));
        }
        Ok(())
    }

    /// Checks host access before contacting KMS.
    async fn authorize(&self, pool: &DbPool) -> Result<(), JsonApiError> {
        let (target, pool) = (self.clone(), pool.clone());
        web::block(move || {
            let mut conn = pool.get()?;
            TenantTx::run(&mut conn, target.tenant_id, |db| target.authorized_host(db))
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map(|_| ())
        .map_err(edit_error)
    }

    /// Resolves a same-tenant host assigned to the actor or managed by a tenant-wide administrator.
    fn authorized_host(&self, db: &mut PgConnection) -> Result<Uuid, RepositoryError> {
        diesel::sql_query(
            "SELECT h.id FROM mp_identity.host_app AS h
             WHERE h.tenant_id = $1 AND h.host_ref = $2 AND h.state <> 'tombstoned'
               AND (EXISTS (SELECT 1 FROM mp_identity.host_app_admin AS a
                            WHERE a.host_app_id = h.id AND a.user_id = $3)
                    OR EXISTS (SELECT 1 FROM public.casbin_rule AS r
                               WHERE r.ptype = 'g' AND r.v0 = 'u:' || $3::text
                                 AND r.v2 = $1::text AND r.v1 IN ('tenant_owner', 'tenant_admin')))",
        )
        .bind::<SqlUuid, _>(self.tenant_id)
        .bind::<Text, _>(&self.host_ref)
        .bind::<BigInt, _>(self.user_id)
        .get_result::<HostId>(db)
        .optional()?
        .map(|host| host.id)
        .ok_or_else(|| RepositoryError::NotFound("authorized push credential host".into()))
    }

    /// Appends masked credential audit metadata inside the caller's mutation transaction.
    fn audit(
        &self,
        connection: &mut PgConnection,
        action: &'static str,
        created_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), RepositoryError> {
        AuditWriter.write_in(
            &mut TenantTxConn::new(connection, self.tenant_id),
            AuditEntry {
                surface: "tenant".into(),
                actor_kind: "user".into(),
                actor_id: self.user_id.to_string(),
                action: action.into(),
                resource_ref: self.host_ref.clone(),
                created_at,
                details: AuditDetails::Secret {
                    key_id: self.provider.clone(),
                },
            },
        )
    }
}

/// Maps a missing or unauthorized host to the same public error.
fn edit_error(error: RepositoryError) -> JsonApiError {
    match error {
        RepositoryError::NotFound(_) => JsonApiError::new(ErrorCode::PermissionDenied),
        _ => unavailable("database"),
    }
}

/// Reports only the failed dependency, without credential input or provider responses.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "host push credential operation unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
