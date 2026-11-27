//! Certificate authority for P2P peer registration.

use async_trait::async_trait;
use im_protocol::{
    rpc_context::RpcContext, wire2::control::error_code, ProtocolError, ProtocolResult,
};

use super::peer::P2pPeerRecord;

/// Authorizes access to peer registration and discovery in the gateway scope.
#[async_trait]
pub trait PeerRegistrationAuthority: Send + Sync {
    /// Checks the platform certificate and the signature bound to the endpoint ID.
    async fn authorize(
        &self,
        context: &RpcContext,
        peer: &P2pPeerRecord,
        certificate: &str,
        endpoint_signature: &[u8; 64],
    ) -> ProtocolResult<()>;

    /// Checks the current tenant policy before revealing peers in this app.
    async fn authorize_discovery(&self, context: &RpcContext, app_id: i64) -> ProtocolResult<()>;
}

/// Checks each exact IM device before its participation in a platform call.
#[async_trait]
pub trait P2pCallCertificateAuthority: Send + Sync {
    /// Verifies the stored certificate and queries the primary for its current F3 status.
    async fn authorize_device(
        &self,
        context: &RpcContext,
        app_id: i64,
        account_id: i64,
        device_id: i64,
    ) -> ProtocolResult<()>;
}

/// Reports any absent or invalid proof without echoing identity or endpoint data.
pub(crate) fn denied() -> ProtocolError {
    ProtocolError::RpcError {
        code: error_code::PERMISSION_DENIED,
        message: "PEER_CERTIFICATE_INVALID".into(),
    }
}

/// Reports a retryable dependency failure with a bounded diagnostic label.
pub(crate) fn unavailable(stage: &'static str) -> ProtocolError {
    tracing::warn!(stage, "peer certificate authority unavailable");
    ProtocolError::RpcError {
        code: error_code::UNAVAILABLE,
        message: "PEER_CERTIFICATE_UNAVAILABLE".into(),
    }
}

#[cfg(feature = "diesel-backend")]
pub use postgres::PostgresPeerRegistrationAuthority;

#[cfg(feature = "diesel-backend")]
mod postgres {
    use std::sync::Arc;

    use diesel::{
        sql_types::{BigInt, Text, Uuid as SqlUuid},
        OptionalExtension, QueryableByName, RunQueryDsl,
    };
    use mp_kernel::{
        device_certificate::{SignedDeviceCertificate, VerifiedDeviceCertificate},
        ids::PublicIdKind,
    };
    use uuid::Uuid;

    use super::*;
    use crate::{
        db::DbPool,
        repository::{
            diesel_impl::{
                device_certificate_keys::DeviceCertificateKeyRepository, peer_certificate_binding,
                tenant_tx::TenantTx,
            },
            RepositoryError,
        },
        services::device_certificate::{DeviceCertificateStatus, DeviceCertificateStatusService},
        worker::Clock,
    };

    /// Verifies proof using scoped IM mappings and the existing F3 certificate authority.
    pub struct PostgresPeerRegistrationAuthority {
        pool: DbPool,
        status: DeviceCertificateStatusService,
        clock: Arc<dyn Clock>,
    }

    #[derive(QueryableByName)]
    struct CertificateRow {
        #[diesel(sql_type = Text)]
        certificate: String,
    }

    impl PostgresPeerRegistrationAuthority {
        /// Uses the same PostgreSQL capability and clock for key lookup and online status.
        pub fn new(pool: DbPool, clock: Arc<dyn Clock>) -> Self {
            Self {
                status: DeviceCertificateStatusService::new(pool.clone(), clock.clone()),
                pool,
                clock,
            }
        }

        /// Authenticates the issuer, validity period and canonical mapped certificate subject.
        async fn verify_binding<'a>(
            &self,
            tenant: Uuid,
            app: i64,
            account: i64,
            device: i64,
            certificate: &'a SignedDeviceCertificate,
        ) -> ProtocolResult<VerifiedDeviceCertificate<'a>> {
            let kid = certificate.payload.claims().kid.clone();
            let pool = self.pool.clone();
            let now = self.clock.now();
            let authority = tokio::task::spawn_blocking(move || {
                let mut connection = pool.get()?;
                let Some(binding) =
                    peer_certificate_binding::read(&mut connection, tenant, app, account, device)?
                else {
                    return Ok(None);
                };
                let key =
                    DeviceCertificateKeyRepository::verification_key(&mut connection, now, &kid)?;
                Ok(key.map(|key| (binding, key)))
            })
            .await
            .map_err(|_| unavailable("database task"))?
            .map_err(|_: RepositoryError| unavailable("certificate binding"))?
            .ok_or_else(denied)?;
            let (binding, key) = authority;
            let tenant_ref = PublicIdKind::Tenant.encode(tenant.as_u128());
            let host_ref = PublicIdKind::Host.encode(binding.host_app_id.as_u128());
            let verified = certificate
                .verify(&key.public_key, &tenant_ref, &host_ref, now.timestamp())
                .map_err(|_| denied())?;
            let claims = verified.claims();
            if claims.user_ref != PublicIdKind::EndUser.encode(binding.user_id.as_u128())
                || claims.device_key_ref
                    != PublicIdKind::DeviceKey.encode(binding.device_key_id.as_u128())
            {
                return Err(denied());
            }
            Ok(verified)
        }
    }

    #[async_trait]
    impl PeerRegistrationAuthority for PostgresPeerRegistrationAuthority {
        /// Checks the connection's existing mapping, issuer signature, device proof and live status.
        async fn authorize(
            &self,
            context: &RpcContext,
            peer: &P2pPeerRecord,
            certificate: &str,
            endpoint_signature: &[u8; 64],
        ) -> ProtocolResult<()> {
            if context.user_id() != Some(peer.account_id) || context.device_id() != peer.device_id {
                return Err(denied());
            }
            let tenant = tenant_for_app(context, peer.app_id)?;
            let certificate = SignedDeviceCertificate::decode(certificate).map_err(|_| denied())?;
            let verified = self
                .verify_binding(
                    tenant,
                    peer.app_id,
                    peer.account_id,
                    peer.device_id,
                    &certificate,
                )
                .await?;
            verified
                .verify_possession(peer.endpoint_id.as_bytes(), endpoint_signature)
                .map_err(|_| denied())?;
            if self
                .status
                .status(&verified)
                .await
                .map_err(|_| unavailable("online status"))?
                != DeviceCertificateStatus::Valid
            {
                return Err(denied());
            }
            tracing::debug!("peer registration certificate verified");
            Ok(())
        }

        /// Uses current database policy before any peer record is read.
        async fn authorize_discovery(
            &self,
            context: &RpcContext,
            app_id: i64,
        ) -> ProtocolResult<()> {
            let tenant = tenant_for_app(context, app_id)?;
            let pool = self.pool.clone();
            let allowed = tokio::task::spawn_blocking(move || {
                let mut connection = pool.get()?;
                peer_certificate_binding::scope_is_enabled(&mut connection, tenant, app_id)
            })
            .await
            .map_err(|_| unavailable("discovery task"))?
            .map_err(|_: RepositoryError| unavailable("discovery policy"))?;
            tracing::debug!(allowed, "peer discovery policy checked");
            if !allowed {
                return Err(denied());
            }
            Ok(())
        }
    }

    #[async_trait]
    impl P2pCallCertificateAuthority for PostgresPeerRegistrationAuthority {
        /// Authorizes both online and offline call devices with the same saved proof.
        async fn authorize_device(
            &self,
            context: &RpcContext,
            app_id: i64,
            account_id: i64,
            device_id: i64,
        ) -> ProtocolResult<()> {
            let tenant = tenant_for_app(context, app_id)?;
            let pool = self.pool.clone();
            let stored = tokio::task::spawn_blocking(move || {
                let mut connection = pool.get()?;
                TenantTx::run(&mut connection, tenant, |connection| {
                    Ok(diesel::sql_query(
                        "SELECT certificate FROM ab_im.p2p_call_certificates
                         WHERE tenant_id=$1 AND app_id=$2 AND account_id=$3 AND device_id=$4",
                    )
                    .bind::<SqlUuid, _>(tenant)
                    .bind::<BigInt, _>(app_id)
                    .bind::<BigInt, _>(account_id)
                    .bind::<BigInt, _>(device_id)
                    .get_result::<CertificateRow>(connection)
                    .optional()?)
                })
            })
            .await
            .map_err(|_| unavailable("call certificate task"))?
            .map_err(|_: RepositoryError| unavailable("call certificate lookup"))?
            .ok_or_else(denied)?;
            let certificate =
                SignedDeviceCertificate::decode(&stored.certificate).map_err(|_| denied())?;
            let verified = self
                .verify_binding(tenant, app_id, account_id, device_id, &certificate)
                .await?;
            if self
                .status
                .status_from_primary(&verified)
                .await
                .map_err(|_| unavailable("call certificate status"))?
                != DeviceCertificateStatus::Valid
            {
                return Err(denied());
            }
            tracing::debug!("call device certificate verified");
            Ok(())
        }
    }

    /// Uses the app and tenant already authenticated by the IM gateway.
    fn tenant_for_app(context: &RpcContext, app_id: i64) -> ProtocolResult<Uuid> {
        if context.app_id() != Some(app_id) {
            return Err(denied());
        }
        context
            .tenant_id()
            .and_then(|tenant| Uuid::parse_str(tenant).ok())
            .ok_or_else(denied)
    }
}
