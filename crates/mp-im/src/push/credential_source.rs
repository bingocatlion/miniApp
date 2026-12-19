//! Host-scoped provider loading on the IM PostgreSQL connection.

use std::{borrow::Cow, sync::Arc, time::Duration};

use crate::envelope::rpc::PgPool;
use diesel::{
    sql_types::{BigInt, Binary, Bool, Nullable, Text, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use moka::sync::Cache;
use mp_kernel::{
    clock::SystemClock,
    im_push::{DevicePushProvider, DevicePushTokenScope},
    kms::KmsEnvelope,
};
use serde::Deserialize;
use uuid::Uuid;

use super::{
    apns::ApnsProvider,
    fcm::FcmProvider,
    harmony::{HarmonyCredential, HarmonyProvider},
    provider::{
        CredentialSource, CredentialSourceError, ExternalPushProvider, HostPushCredentialScope,
        HostPushProvider, PushPayload, PushResult, SharedExternalPushProvider,
    },
    token_targets::ResolvedDeviceTokenEndpoint,
};

const PROVIDER_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_CACHED_PROVIDERS: u64 = 1_024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CredentialRevision {
    host_app_id: Uuid,
    provider: DevicePushProvider,
    revision: i64,
    sandbox: bool,
}

#[derive(QueryableByName)]
struct CredentialRow {
    #[diesel(sql_type = Nullable<SqlUuid>)]
    host_app_id: Option<Uuid>,
    #[diesel(sql_type = Bool)]
    active: bool,
    #[diesel(sql_type = Nullable<BigInt>)]
    revision: Option<i64>,
    #[diesel(sql_type = Nullable<Binary>)]
    credential_enc: Option<Vec<u8>>,
    #[diesel(sql_type = Bool)]
    sandbox: bool,
}

#[derive(QueryableByName)]
struct NoticeCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(Deserialize)]
struct ApnsCredential {
    team_id: String,
    key_id: String,
    topic: String,
    private_key: String,
}

#[derive(Deserialize)]
struct FcmCredential {
    project_id: String,
    client_email: String,
    private_key: String,
}

/// Resolves host credentials from the IM app's tenant binding.
pub struct PostgresCredentialSource {
    pool: PgPool,
    wrapping: Option<(Arc<dyn KmsEnvelope>, String)>,
    providers: Cache<CredentialRevision, SharedExternalPushProvider>,
}

impl PostgresCredentialSource {
    /// Uses the IM pool and the same wrapping configuration as the identity write surface.
    pub fn new(pool: PgPool, wrapping: Option<(Arc<dyn KmsEnvelope>, String)>) -> Self {
        Self {
            pool,
            wrapping,
            providers: Cache::builder()
                .max_capacity(MAX_CACHED_PROVIDERS)
                .time_to_live(PROVIDER_TTL)
                .build(),
        }
    }

    /// Reads the committed revision and environment together under the caller's tenant.
    async fn read(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        provider: DevicePushProvider,
    ) -> Result<CredentialRow, CredentialSourceError> {
        let pool = self.pool.clone();
        let row = tokio::task::spawn_blocking(move || {
            let mut conn = pool
                .get()
                .map_err(crate::push::endpoint_contract::EndpointStoreError::from)?;
            crate::tenancy::run_for_tenant(&mut conn, tenant_id, |db| {
                Ok::<_, crate::push::endpoint_contract::EndpointStoreError>(
                    diesel::sql_query(
                        "SELECT c.host_app_id, c.active, c.revision, c.credential_enc,
                            m.environment = 'sandbox' AS sandbox
                     FROM ab_im.tenant_app_id_mappings AS m
                     CROSS JOIN LATERAL mp_im.read_host_push_credential($1, $2, $3) AS c
                     WHERE m.tenant_id = $1 AND m.app_id = $2",
                    )
                    .bind::<SqlUuid, _>(tenant_id)
                    .bind::<BigInt, _>(app_id)
                    .bind::<Text, _>(provider.as_str())
                    .get_result::<CredentialRow>(db)
                    .optional()?,
                )
            })
        })
        .await
        .map_err(|_| CredentialSourceError::transient("database task"))?
        .map_err(|_| CredentialSourceError::transient("database"))?;
        row.ok_or(CredentialSourceError::unavailable("app mapping"))
    }
}

#[async_trait::async_trait]
impl CredentialSource for PostgresCredentialSource {
    /// Resolves the durable revision before consulting the provider cache.
    async fn resolve(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        provider: DevicePushProvider,
    ) -> Result<HostPushProvider, CredentialSourceError> {
        let row = self.read(tenant_id, app_id, provider).await?;
        let Some(host_app_id) = row.host_app_id else {
            return Ok(HostPushProvider::Legacy);
        };
        let (true, Some(revision), Some(encrypted)) =
            (row.active, row.revision, row.credential_enc)
        else {
            return Ok(HostPushProvider::Unconfigured);
        };
        let key = CredentialRevision {
            host_app_id,
            provider,
            revision,
            sandbox: row.sandbox,
        };
        let scope = HostPushCredentialScope {
            tenant_id,
            app_id,
            host_app_id,
            provider,
            revision,
        };
        if let Some(cached) = self.providers.get(&key) {
            return Ok(HostPushProvider::Configured {
                provider: cached,
                credential: scope,
            });
        }
        let (kms, wrapping_key_ref) = self
            .wrapping
            .as_ref()
            .ok_or(CredentialSourceError::unavailable("KMS configuration"))?;
        let credential = kms
            .unwrap(wrapping_key_ref, &encrypted)
            .await
            .map_err(|_| CredentialSourceError::unavailable("KMS"))?;
        let configured = make_provider(provider, row.sandbox, &credential)?;
        self.providers.insert(key, configured.clone());
        tracing::debug!(%host_app_id, provider = provider.as_str(), revision, "loaded host push credential revision");
        Ok(HostPushProvider::Configured {
            provider: configured,
            credential: scope,
        })
    }

    /// Records a vendor rejection against the credential that signed the request.
    async fn notify_credential_rejected(
        &self,
        credential: HostPushCredentialScope,
    ) -> Result<(), CredentialSourceError> {
        let pool = self.pool.clone();
        let row = tokio::task::spawn_blocking(move || {
            let mut conn = pool
                .get()
                .map_err(crate::push::endpoint_contract::EndpointStoreError::from)?;
            crate::tenancy::run_for_tenant(&mut conn, credential.tenant_id, |db| {
                Ok::<_, crate::push::endpoint_contract::EndpointStoreError>(diesel::sql_query(
                    "SELECT mp_im.enqueue_host_push_credential_alert($1, $2, $3, $4, $5) AS count",
                )
                .bind::<SqlUuid, _>(credential.tenant_id)
                .bind::<BigInt, _>(credential.app_id)
                .bind::<SqlUuid, _>(credential.host_app_id)
                .bind::<Text, _>(credential.provider.as_str())
                .bind::<BigInt, _>(credential.revision)
                .get_result::<NoticeCount>(db)?)
            })
        })
        .await
        .map_err(|_| CredentialSourceError::unavailable("notice database task"))?
        .map_err(|_| CredentialSourceError::unavailable("notice database"))?;
        tracing::debug!(
            app_id = credential.app_id,
            provider = credential.provider.as_str(),
            revision = credential.revision,
            recipients = row.count,
            "recorded credential rejection notice"
        );
        Ok(())
    }
}

/// Creates the existing vendor provider from decrypted host material.
fn make_provider(
    provider: DevicePushProvider,
    sandbox: bool,
    credential: &[u8],
) -> Result<SharedExternalPushProvider, CredentialSourceError> {
    const CREDENTIAL_FORMAT: CredentialSourceError =
        CredentialSourceError::unavailable("credential format");
    match provider {
        DevicePushProvider::Apns => {
            let data: ApnsCredential =
                serde_json::from_slice(credential).map_err(|_| CREDENTIAL_FORMAT)?;
            Ok(Arc::new(ApnsProvider::from_host_credential(
                data.team_id,
                data.key_id,
                data.topic,
                data.private_key.into_bytes(),
                !sandbox,
            )))
        }
        DevicePushProvider::Fcm => {
            let data: FcmCredential =
                serde_json::from_slice(credential).map_err(|_| CREDENTIAL_FORMAT)?;
            if data.project_id.is_empty()
                || !data
                    .project_id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            {
                return Err(CREDENTIAL_FORMAT);
            }
            Ok(Arc::new(FcmProvider::from_host_credential(
                data.project_id,
                data.client_email,
                data.private_key,
            )))
        }
        DevicePushProvider::Harmony => {
            let data: HarmonyCredential =
                serde_json::from_slice(credential).map_err(|_| CREDENTIAL_FORMAT)?;
            let provider = HarmonyProvider::from_host_credential(data, Arc::new(SystemClock))
                .map_err(CredentialSourceError::unavailable)?;
            Ok(Arc::new(provider))
        }
    }
}

/// Selects per-host credentials at delivery while respecting historical app mappings.
pub struct HostScopedPushProvider {
    kind: DevicePushProvider,
    source: Arc<dyn CredentialSource>,
    legacy: Option<SharedExternalPushProvider>,
}

struct SelectedPushProvider<'a> {
    provider: SharedExternalPushProvider,
    payload: Cow<'a, PushPayload>,
    credential: Option<HostPushCredentialScope>,
}

impl HostScopedPushProvider {
    /// Shares the credential source and optionally preserves a configured legacy provider.
    pub fn new(
        kind: DevicePushProvider,
        source: Arc<dyn CredentialSource>,
        legacy: Option<SharedExternalPushProvider>,
    ) -> Self {
        Self {
            kind,
            source,
            legacy,
        }
    }

    /// Uses process credentials only for a historical app mapping and filters managed alerts.
    async fn choose<'a>(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        payload: &'a PushPayload,
    ) -> Result<SelectedPushProvider<'a>, PushResult> {
        match self.source.resolve(tenant_id, app_id, self.kind).await {
            Ok(HostPushProvider::Configured {
                provider,
                credential,
            }) => Ok(SelectedPushProvider {
                provider,
                payload: Cow::Owned(host_alert(payload)),
                credential: Some(credential),
            }),
            Ok(HostPushProvider::Legacy) => self
                .legacy
                .clone()
                .map(|provider| SelectedPushProvider {
                    provider,
                    payload: Cow::Borrowed(payload),
                    credential: None,
                })
                .ok_or_else(|| PushResult::Unavailable("legacy push provider unconfigured".into())),
            Ok(HostPushProvider::Unconfigured) => Err(PushResult::Unavailable(
                "host push provider unconfigured".into(),
            )),
            Err(error) => {
                tracing::debug!(%tenant_id, app_id, provider = self.kind.as_str(), %error, "host push provider lookup failed");
                Err(error.into_push_result())
            }
        }
    }

    /// Preserves the provider outcome when notification recording is unavailable.
    async fn finish_delivery(
        &self,
        credential: Option<HostPushCredentialScope>,
        result: PushResult,
    ) -> PushResult {
        if let (Some(credential), PushResult::CredentialRejected) = (credential, &result) {
            if let Err(error) = self.source.notify_credential_rejected(credential).await {
                tracing::warn!(app_id = credential.app_id, provider = self.kind.as_str(), %error,
                    "credential rejection notice failed");
            }
        }
        result
    }
}

/// Produces a generic alert with only the application routing metadata allowed by F5.
fn host_alert(payload: &PushPayload) -> PushPayload {
    let mut data = std::collections::HashMap::from([("type".to_owned(), "im".to_owned())]);
    for key in ["session_ref", "unread"] {
        if let Some(value) = payload.data.get(key) {
            data.insert(key.to_owned(), value.clone());
        }
    }
    PushPayload {
        title: Some("New message".to_owned()),
        body: None,
        data,
        badge: payload.badge,
        sound: payload
            .sound
            .as_ref()
            .filter(|sound| sound.as_str() == "default")
            .cloned(),
    }
}

impl std::fmt::Debug for HostScopedPushProvider {
    /// Reports only the provider type.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostScopedPushProvider")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl ExternalPushProvider for HostScopedPushProvider {
    /// Returns the vendor name used by endpoint resolution and retry.
    fn name(&self) -> &str {
        self.kind.as_str()
    }

    /// Rejects calls where the delivery scope was omitted.
    async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
        PushResult::Unavailable("host push scope is required".into())
    }

    /// Sends a legacy native token with the credential for its resolved app.
    async fn send_scoped(
        &self,
        scope: &DevicePushTokenScope,
        device_token: &str,
        payload: &PushPayload,
    ) -> PushResult {
        match self.choose(scope.tenant_id, scope.app_id, payload).await {
            Ok(selected) => {
                let result = selected
                    .provider
                    .send_scoped(scope, device_token, &selected.payload)
                    .await;
                self.finish_delivery(selected.credential, result).await
            }
            Err(result) => result,
        }
    }

    /// Keeps the endpoint encrypted until delivery reaches its selected vendor provider.
    async fn send_endpoint(
        &self,
        endpoint: &ResolvedDeviceTokenEndpoint,
        payload: &PushPayload,
    ) -> PushResult {
        if endpoint.provider != self.kind {
            return PushResult::Unavailable("provider does not match endpoint mode".into());
        }
        match self
            .choose(endpoint.key.tenant_id, endpoint.key.app_id, payload)
            .await
        {
            Ok(selected) => {
                let result = selected
                    .provider
                    .send_endpoint(endpoint, &selected.payload)
                    .await;
                self.finish_delivery(selected.credential, result).await
            }
            Err(result) => result,
        }
    }

    /// Keep the provider selectable because host credentials can be configured after startup.
    fn is_available(&self) -> bool {
        true
    }
}
