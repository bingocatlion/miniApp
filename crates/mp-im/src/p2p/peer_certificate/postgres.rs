//! Live PostgreSQL certificate authority shared by both IM gateways.

use std::sync::Arc;

use async_trait::async_trait;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{BigInt, Binary, Bool, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use im_protocol::{rpc_context::RpcContext, ProtocolResult};
use mp_kernel::{
    clock::Clock,
    device_certificate::{signing_key_id, SignedDeviceCertificate},
    ids::PublicIdKind,
};
use uuid::Uuid;

use super::{denied, unavailable, P2pCallCertificateAuthority, PeerRegistrationAuthority};
use crate::{envelope::rpc::PgPool, p2p::peer::P2pPeerRecord, tenancy};

/// Storage failures are separate from denied or revoked certificates.
#[derive(Debug, thiserror::Error)]
pub enum PeerCertificateStoreError {
    #[error("peer certificate database: {0}")]
    Database(#[from] diesel::result::Error),
    #[error("peer certificate pool: {0}")]
    Pool(#[from] diesel::r2d2::PoolError),
    #[error("invalid peer certificate authority data")]
    InvalidData,
}

/// Exact platform certificate binding on an IM application.
#[derive(Clone, Copy)]
pub struct PeerCertificateScope {
    pub tenant: Uuid,
    pub app: i64,
    pub account: i64,
    pub device: i64,
}

impl PeerCertificateScope {
    /// Restricts certificate access to the tenant and app bound by Wire2 authentication.
    fn from_context(
        context: &RpcContext,
        app: i64,
        account: i64,
        device: i64,
    ) -> ProtocolResult<Self> {
        if context.app_id() != Some(app) {
            return Err(denied());
        }
        let tenant = context
            .tenant_id()
            .and_then(|tenant| Uuid::parse_str(tenant).ok())
            .ok_or_else(denied)?;
        Ok(Self {
            tenant,
            app,
            account,
            device,
        })
    }
}

#[derive(QueryableByName)]
struct CertificateRow {
    #[diesel(sql_type = Text)]
    certificate: String,
}

#[derive(QueryableByName)]
struct CertificateBinding {
    #[diesel(sql_type = SqlUuid)]
    host_app_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    user_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    device_key_id: Uuid,
    #[diesel(sql_type = Text)]
    x: String,
}

#[derive(QueryableByName)]
struct CertificateStatus {
    #[diesel(sql_type = Text)]
    status: String,
}

/// Reads only the proof for the target tenant, app and IM device.
pub fn read_registered_certificate(
    connection: &mut PgConnection,
    scope: PeerCertificateScope,
) -> Result<Option<String>, PeerCertificateStoreError> {
    tenancy::run_for_tenant(connection, scope.tenant, |connection| {
        Ok(diesel::sql_query(
            "SELECT certificate FROM ab_im.p2p_call_certificates
             WHERE tenant_id=$1 AND app_id=$2 AND account_id=$3 AND device_id=$4",
        )
        .bind::<SqlUuid, _>(scope.tenant)
        .bind::<BigInt, _>(scope.app)
        .bind::<BigInt, _>(scope.account)
        .bind::<BigInt, _>(scope.device)
        .get_result::<CertificateRow>(connection)
        .optional()?
        .map(|row| row.certificate))
    })
}

/// Rechecks a stored proof against the primary, including issuer and current device status.
pub fn registered_certificate_is_active(
    connection: &mut PgConnection,
    scope: PeerCertificateScope,
    raw: &str,
    now: DateTime<Utc>,
) -> Result<bool, PeerCertificateStoreError> {
    validate_certificate(connection, scope, raw, None, now)
}

/// Checks the exact app binding, issuer, optional endpoint possession and live certificate status.
fn validate_certificate(
    connection: &mut PgConnection,
    scope: PeerCertificateScope,
    raw: &str,
    endpoint_proof: Option<(&str, &[u8; 64])>,
    now: DateTime<Utc>,
) -> Result<bool, PeerCertificateStoreError> {
    let Ok(certificate) = SignedDeviceCertificate::decode(raw) else {
        return Ok(false);
    };
    let claims = certificate.payload.claims();
    tenancy::run_for_tenant(connection, scope.tenant, |connection| {
        let binding = diesel::sql_query(
            "SELECT b.host_app_id, b.user_id, b.device_key_id, k.x
             FROM mp_im.peer_certificate_binding($1,$2,$3,$4) b
             CROSS JOIN mp_auth.device_certificate_public_keys($5,$6) k
             WHERE mp_im.peer_scope_is_enabled($1,$2)",
        )
        .bind::<SqlUuid, _>(scope.tenant)
        .bind::<BigInt, _>(scope.app)
        .bind::<BigInt, _>(scope.account)
        .bind::<BigInt, _>(scope.device)
        .bind::<Timestamptz, _>(now)
        .bind::<Text, _>(&claims.kid)
        .get_result::<CertificateBinding>(connection)
        .optional()?;
        let Some(binding) = binding else {
            return Ok(false);
        };
        let public_key: [u8; 32] = URL_SAFE_NO_PAD
            .decode(&binding.x)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .filter(|key| signing_key_id(key) == claims.kid)
            .ok_or(PeerCertificateStoreError::InvalidData)?;
        let tenant_ref = PublicIdKind::Tenant.encode(scope.tenant.as_u128());
        let host_ref = PublicIdKind::Host.encode(binding.host_app_id.as_u128());
        let Ok(verified) = certificate.verify(&public_key, &tenant_ref, &host_ref, now.timestamp())
        else {
            return Ok(false);
        };
        if claims.user_ref != PublicIdKind::EndUser.encode(binding.user_id.as_u128())
            || claims.device_key_ref
                != PublicIdKind::DeviceKey.encode(binding.device_key_id.as_u128())
            || endpoint_proof.is_some_and(|(endpoint, signature)| {
                verified
                    .verify_possession(endpoint.as_bytes(), signature)
                    .is_err()
            })
        {
            return Ok(false);
        }
        let not_before = DateTime::from_timestamp(claims.not_before, 0)
            .ok_or(PeerCertificateStoreError::InvalidData)?;
        let status = diesel::sql_query(
            "SELECT mp_auth.read_device_certificate_status($1,$2,$3,$4,$5,$6,$7) AS status",
        )
        .bind::<SqlUuid, _>(scope.tenant)
        .bind::<SqlUuid, _>(binding.host_app_id)
        .bind::<SqlUuid, _>(binding.device_key_id)
        .bind::<SqlUuid, _>(binding.user_id)
        .bind::<Binary, _>(claims.public_key.as_slice())
        .bind::<Timestamptz, _>(not_before)
        .bind::<Timestamptz, _>(now)
        .get_result::<CertificateStatus>(connection)?;
        match status.status.as_str() {
            "active" => Ok(true),
            "inactive" | "superseded" => Ok(false),
            _ => Err(PeerCertificateStoreError::InvalidData),
        }
    })
}

/// Authorizes registration and call participants using the existing PostgreSQL capabilities.
pub struct PostgresPeerRegistrationAuthority {
    pool: PgPool,
    clock: Arc<dyn Clock>,
}

impl PostgresPeerRegistrationAuthority {
    /// Pins both gateway assemblies to the primary and the same certificate evaluation clock.
    pub fn new(pool: PgPool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }

    /// Keeps synchronous authority reads away from the Wire2 dispatch runtime.
    async fn read<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut PgConnection) -> Result<T, PeerCertificateStoreError>
            + Send
            + 'static,
    ) -> ProtocolResult<T> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            operation(&mut connection)
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(|_| unavailable("peer authority read"))
    }
}

#[async_trait]
impl PeerRegistrationAuthority for PostgresPeerRegistrationAuthority {
    /// Checks the connected device, issuer, endpoint signature and current authorization.
    async fn authorize(
        &self,
        context: &RpcContext,
        peer: &P2pPeerRecord,
        certificate: &str,
        signature: &[u8; 64],
    ) -> ProtocolResult<()> {
        if context.user_id() != Some(peer.account_id) || context.device_id() != peer.device_id {
            return Err(denied());
        }
        let scope = PeerCertificateScope::from_context(
            context,
            peer.app_id,
            peer.account_id,
            peer.device_id,
        )?;
        let endpoint = peer.endpoint_id.clone();
        let certificate = certificate.to_owned();
        let signature = *signature;
        let now = self.clock.now();
        let allowed = self
            .read(move |connection| {
                validate_certificate(
                    connection,
                    scope,
                    &certificate,
                    Some((&endpoint, &signature)),
                    now,
                )
            })
            .await?;
        tracing::debug!(
            app_id = scope.app,
            allowed,
            "peer registration certificate checked"
        );
        allowed.then_some(()).ok_or_else(denied)
    }

    /// Rechecks current tenant policy before revealing any endpoint from the app.
    async fn authorize_discovery(&self, context: &RpcContext, app: i64) -> ProtocolResult<()> {
        #[derive(QueryableByName)]
        struct PeerScopePolicy {
            #[diesel(sql_type = Bool)]
            enabled: bool,
        }
        let scope = PeerCertificateScope::from_context(context, app, 0, 0)?;
        let allowed = self
            .read(move |connection| {
                tenancy::run_for_tenant(connection, scope.tenant, |connection| {
                    let policy =
                        diesel::sql_query("SELECT mp_im.peer_scope_is_enabled($1,$2) AS enabled")
                            .bind::<SqlUuid, _>(scope.tenant)
                            .bind::<BigInt, _>(scope.app)
                            .get_result::<PeerScopePolicy>(connection)?;
                    Ok(policy.enabled)
                })
            })
            .await?;
        tracing::debug!(app_id = app, allowed, "peer discovery policy checked");
        allowed.then_some(()).ok_or_else(denied)
    }
}

#[async_trait]
impl P2pCallCertificateAuthority for PostgresPeerRegistrationAuthority {
    /// Authorizes the exact stored proof before the device can join a call.
    async fn authorize_device(
        &self,
        context: &RpcContext,
        app: i64,
        account: i64,
        device: i64,
    ) -> ProtocolResult<()> {
        let scope = PeerCertificateScope::from_context(context, app, account, device)?;
        let now = self.clock.now();
        let allowed = self
            .read(move |connection| {
                let Some(raw) = read_registered_certificate(connection, scope)? else {
                    return Ok(false);
                };
                registered_certificate_is_active(connection, scope, &raw, now)
            })
            .await?;
        tracing::debug!(app_id = app, allowed, "call device certificate checked");
        allowed.then_some(()).ok_or_else(denied)
    }
}
