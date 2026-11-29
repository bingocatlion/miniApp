//! Platform ports and role selection for the embedded IM services.

use std::sync::Arc;

use actix_web::web;
use tokio::sync::RwLock;

use crate::{
    audit::AuditLogManager,
    health::{self, ReadinessProbe},
    monitoring::SystemMetrics,
    repository::DatabaseManager,
    services::{user::UserIdAllocator, AuthService, FileService},
};

#[cfg(feature = "diesel-backend")]
use crate::{config::KmsConfig, db::DbPool, roles::Surface, security::kms::KmsEnvelope};
#[cfg(feature = "diesel-backend")]
use std::collections::BTreeSet;

#[cfg(feature = "im")]
mod runtime;

#[cfg(all(feature = "im", feature = "diesel-backend"))]
use crate::{
    services::im_credentials::ImCredentialService,
    surfaces::push_credentials::PushCredentialRuntime,
};

/// Resources already opened by the platform, moved into the embedded gateway on startup.
#[cfg_attr(not(feature = "im"), allow(dead_code))]
pub(super) struct ImLaunch<'a> {
    pub database: DatabaseManager,
    pub bind: (&'a str, u16),
    pub metrics: Arc<SystemMetrics>,
    pub files: Arc<RwLock<FileService>>,
    pub audit: Option<Arc<AuditLogManager>>,
    #[cfg(feature = "diesel-backend")]
    pub postgres: Option<&'a DbPool>,
    #[cfg(feature = "diesel-backend")]
    pub kms: Option<&'a Arc<dyn KmsEnvelope>>,
    #[cfg(feature = "diesel-backend")]
    pub kms_config: &'a KmsConfig,
}

/// Owns the platform-facing IM gateway and the optional surfaces that use it.
#[derive(Clone, Default)]
pub(super) struct ImHost {
    #[cfg(feature = "im")]
    serves_im: bool,
    #[cfg(feature = "im")]
    gateway: Option<Arc<runtime::ImRuntime>>,
    #[cfg(all(feature = "im", feature = "diesel-backend"))]
    platform_pool: Option<DbPool>,
    #[cfg(all(feature = "im", feature = "diesel-backend"))]
    credentials: Option<web::Data<ImCredentialService>>,
    #[cfg(all(feature = "im", feature = "diesel-backend"))]
    push_credentials: Option<web::Data<PushCredentialRuntime>>,
}

impl ImHost {
    /// Resolves the platform PostgreSQL fallback only for a gateway using platform credentials.
    pub fn new(
        _serves_im: bool,
        #[cfg(feature = "diesel-backend")] _repository_pool: Option<&DbPool>,
    ) -> std::io::Result<Self> {
        #[cfg(all(feature = "im", feature = "diesel-backend"))]
        let platform_pool = if _serves_im && std::env::var_os("JWT_SECRET_IM").is_some() {
            Some(runtime::platform_authority_pool(_repository_pool)?)
        } else {
            None
        };
        Ok(Self {
            #[cfg(feature = "im")]
            serves_im: _serves_im,
            #[cfg(all(feature = "im", feature = "diesel-backend"))]
            platform_pool,
            ..Self::default()
        })
    }

    /// Returns the extra authority pool when the repository backend supplies no PostgreSQL pool.
    #[cfg(feature = "diesel-backend")]
    pub fn platform_pool(&self) -> Option<&DbPool> {
        #[cfg(feature = "im")]
        return self.platform_pool.as_ref();
        #[cfg(not(feature = "im"))]
        None
    }

    /// Attaches IM authorization policy support to the shared platform auth service.
    pub fn prepare_auth(service: AuthService, _database: &DatabaseManager) -> AuthService {
        #[cfg(feature = "im")]
        return service
            .with_authorization_policy_repository(_database.authorization_policy_repository());
        #[cfg(not(feature = "im"))]
        service
    }

    /// Opens the existing protocol user allocator for builds that compile IM.
    pub async fn user_id_allocator(
        _database: &DatabaseManager,
    ) -> Option<Arc<dyn UserIdAllocator>> {
        #[cfg(feature = "im")]
        return runtime::user_id_allocator(_database).await;
        #[cfg(not(feature = "im"))]
        None
    }

    /// Starts the protocol stack only on a hosted gateway role.
    pub async fn start(&mut self, _launch: ImLaunch<'_>) -> std::io::Result<()> {
        #[cfg(feature = "im")]
        if self.serves_im {
            #[cfg(feature = "diesel-backend")]
            let auth = match self.platform_pool.clone() {
                Some(pool) => {
                    let kms = _launch.kms.ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "platform Wire2 credentials require KMS",
                        )
                    })?;
                    let secret =
                        crate::services::im_credentials::load_im_jwt_secret(kms.as_ref()).await?;
                    Some(Arc::new(
                        crate::messaging::wire2_auth::PlatformSessionAuthenticator::new(
                            pool,
                            &secret,
                            Arc::new(crate::worker::SystemClock),
                        ),
                    ))
                }
                None => None,
            };
            #[cfg(feature = "diesel-backend")]
            let push_credentials = _launch.postgres.map(|pool| {
                let wrapping = _launch.kms.cloned().zip(
                    _launch
                        .kms_config
                        .push_credential_wrap_ref
                        .clone()
                        .filter(|key| !key.trim().is_empty()),
                );
                Arc::new(
                    crate::updates::push::credential_source::PostgresCredentialSource::new(
                        pool.clone(),
                        wrapping,
                    ),
                ) as Arc<dyn crate::updates::push::provider::CredentialSource>
            });
            let gateway = runtime::bootstrap_im(
                _launch.database,
                _launch.bind.0,
                _launch.bind.1,
                _launch.metrics,
                _launch.files,
                _launch.audit,
                #[cfg(feature = "diesel-backend")]
                auth,
                #[cfg(feature = "diesel-backend")]
                push_credentials,
            )
            .await?;
            self.gateway = Some(Arc::new(gateway));
        }
        Ok(())
    }

    /// Prepares OAuth credential issuance and console provider settings for their respective roles.
    #[cfg(feature = "diesel-backend")]
    pub async fn prepare_surfaces(
        &mut self,
        _surfaces: &BTreeSet<Surface>,
        _repository_pool: Option<&DbPool>,
        _kms: Option<&Arc<dyn KmsEnvelope>>,
        _config: &KmsConfig,
        _run_mode: &str,
    ) -> std::io::Result<()> {
        #[cfg(feature = "im")]
        if let Some(pool) = _repository_pool {
            if _surfaces.contains(&Surface::Console) {
                self.push_credentials = _kms
                    .cloned()
                    .zip(_config.push_credential_wrap_ref.as_deref())
                    .filter(|(_, key_ref)| !key_ref.trim().is_empty())
                    .map(|(kms, key_ref)| {
                        web::Data::new(PushCredentialRuntime::new(
                            pool.clone(),
                            kms,
                            key_ref,
                            Arc::new(crate::worker::SystemClock),
                        ))
                    });
            }
            if _surfaces.contains(&Surface::OAuth) {
                let local_key = match &self.gateway {
                    Some(gateway) => gateway
                        .integrated_messaging
                        .protocol_server()
                        .message_server()
                        .read()
                        .await
                        .key_manager()
                        .pinned_key()
                        .map(|key| key.public),
                    None => None,
                };
                self.credentials = ImCredentialService::configured(
                    pool.clone(),
                    _kms.cloned(),
                    _config,
                    _run_mode,
                    local_key,
                )
                .await?
                .map(web::Data::new);
            }
        }
        Ok(())
    }

    /// Registers platform-scheduled IM maintenance. The worker dispatcher applies the role policy.
    #[cfg(feature = "diesel-backend")]
    pub fn extend_workers(_workers: &mut Vec<Arc<dyn crate::worker::Worker>>) {
        #[cfg(feature = "im")]
        {
            use crate::{messaging::device_ready::DeviceReadyHooks, p2p, worker::SystemClock};
            _workers.push(Arc::new(p2p::mailbox::P2pMailboxCleaner::new(Arc::new(
                SystemClock,
            ))));
            if let Some(cleaner) =
                p2p::call_cleanup::P2pCallStateCleaner::from_env(Arc::new(SystemClock))
            {
                _workers.push(Arc::new(cleaner));
            }
            _workers.push(Arc::new(
                p2p::peer_revocation::P2pPeerRevocationWorker::default(),
            ));
            _workers.push(Arc::new(DeviceReadyHooks::default().into_worker()));
        }
    }

    /// Exposes gateway readiness and reports disabled on roles that have no gateway.
    pub fn readiness_probe(&self) -> Arc<dyn ReadinessProbe> {
        #[cfg(feature = "im")]
        if let Some(gateway) = self.gateway.clone() {
            return Arc::new(health::FnProbe::new("im", move || {
                let gateway = gateway.clone();
                Box::pin(async move {
                    match gateway.integrated_messaging.readiness().await {
                        Ok(()) => health::ProbeState::Ok,
                        Err(reason) => health::ProbeState::Down(reason.into()),
                    }
                })
            }));
        }
        health::disabled_probe("im")
    }

    /// Installs IM dependencies and Wire2 routes in the role-selected HTTP application.
    pub fn configure_http(&self, _cfg: &mut web::ServiceConfig) {
        #[cfg(all(feature = "im", feature = "diesel-backend"))]
        {
            if let Some(credentials) = &self.credentials {
                _cfg.app_data(credentials.clone());
            }
            if let Some(credentials) = &self.push_credentials {
                _cfg.app_data(credentials.clone());
            }
        }
        #[cfg(feature = "im")]
        if let Some(gateway) = &self.gateway {
            _cfg.app_data(web::Data::new(gateway.connection_manager.clone()))
                .app_data(web::Data::new(gateway.msg_auth_service.clone()))
                .app_data(web::Data::new(gateway.integrated_messaging.clone()));
            if let Some(cluster) = gateway.cluster() {
                _cfg.app_data(web::Data::new(cluster.clone()));
            }
            runtime::configure_routes(_cfg);
        }
    }

    /// Signals the gateway before the HTTP server starts draining workers.
    pub async fn stop(&self) {
        #[cfg(feature = "im")]
        if let Some(gateway) = &self.gateway {
            gateway.shutdown().await;
        }
    }

    /// Awaits outstanding detachments once the last HTTP worker has stopped.
    pub async fn drain_socket_cleanup(&self) {
        #[cfg(feature = "im")]
        if let Some(gateway) = &self.gateway {
            gateway.drain_socket_cleanup().await;
        }
    }
}
