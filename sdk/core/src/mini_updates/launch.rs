//! Launch plan and `dist.launch.check` offline cache (mp-sdk-core.md §2 `updates/launch.rs`, R27).

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::Mutex,
};

use chrono::{DateTime, TimeDelta, Utc};
use mp_contract::{DistLaunchCheck, DistLaunchCheckRequest, DistManifestGet, MethodSpec};
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{AppNamespace, MpSdk, SdkError, SdkResult};

use super::{
    launch_cache::{CachedGrant, CachedLaunch, CachedManifest, OfflineLaunch, Snapshot},
    manifest::manifest_url_with_token,
};

/// An `allowed` launch decision may be reused offline for this long (24 h).
pub const LAUNCH_ALLOWED_CACHE_TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// Dimina scene for a normal host launch.
pub const DEFAULT_LAUNCH_SCENE: u32 = 1001;

/// Host-only refusal to start a mini-program.
#[derive(Debug, thiserror::Error)]
#[error("LaunchRefused")]
pub struct LaunchRefused {
    /// Canonical application ID when known.
    pub app_id: Option<String>,
    /// Platform decision for the host to handle.
    pub details: LaunchRefusalDetails,
}

/// Details reported to the host with a launch refusal.
#[derive(Debug, Serialize)]
pub struct LaunchRefusalDetails {
    /// Platform reason for rejecting the launch.
    pub reason: Option<String>,
    /// Requested host action.
    pub action: Option<String>,
}

impl LaunchRefused {
    /// Stable host error code for a refused launch.
    pub const CODE: i32 = 9018;

    /// Stable key for the host to localize a refusal.
    pub const ERROR_KEY: &str = "sdk.launch_refused";
}

/// Result of `prepare_launch` (`bindings.md` `dictionary LaunchPlan`).
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LaunchPlan {
    /// Whether the app may start.
    pub allowed: bool,
    /// Canonical public mini-app ID returned by launch authorization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    /// Refusal reason from `dist.launch.check` (`allowed=false`).
    pub reason: Option<String>,
    /// Suggested host action, e.g. `uninstall`, passed through unchanged.
    pub action: Option<String>,
    /// `mplt_` launch ticket (only when allowed).
    pub ticket: Option<String>,
    /// Manifest URL for dimina (only when allowed).
    pub manifest_url: Option<String>,
    /// Entry path (only when allowed).
    pub entry_path: Option<String>,
    /// Whether this plan was recovered from the SDK's offline cache.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_cache: bool,
    /// Selected package version, when reported by the platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_code: Option<i64>,
}

impl LaunchPlan {
    /// Admit the plan at the host's start boundary or return its structured refusal.
    pub fn require_allowed(self) -> Result<Self, LaunchRefused> {
        if self.allowed {
            return Ok(self);
        }
        tracing::debug!(reason = ?self.reason, action = ?self.action, "mini-program launch refused");
        Err(LaunchRefused {
            app_id: self.app_id,
            details: LaunchRefusalDetails {
                reason: self.reason,
                action: self.action,
            },
        })
    }
}

impl fmt::Debug for LaunchPlan {
    /// Describe the decision while withholding credentials and their URLs.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LaunchPlan")
            .field("allowed", &self.allowed)
            .field("app_id", &self.app_id)
            .field("reason", &self.reason)
            .field("action", &self.action)
            .field("entry_path", &self.entry_path)
            .field("from_cache", &self.from_cache)
            .finish_non_exhaustive()
    }
}

/// Optional host metadata sent when preparing a launch.
#[derive(Clone, Copy)]
pub struct LaunchOptions<'a> {
    /// Preferred manifest language.
    pub locale: &'a str,
    /// Dimina version used to select a compatible package.
    pub dimina_version: Option<&'a str>,
    /// Version already installed, when known.
    pub installed_version_code: Option<i64>,
}

impl Default for LaunchOptions<'_> {
    /// Select the default manifest language without optional host version hints.
    fn default() -> Self {
        Self {
            locale: "en-US",
            dimina_version: None,
            installed_version_code: None,
        }
    }
}

/// Runtime authorization issued for one launch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchPolicy {
    /// Canonical namespace of the authorized app.
    pub namespace: AppNamespace,
    /// Capabilities granted to the mini-app.
    pub capabilities: Vec<String>,
    /// Account permissions approved for this mini-app.
    pub scopes: Vec<String>,
    /// Allowed networking destinations.
    pub allowed_domains: LaunchAllowedDomains,
}

/// Per-operation network allowlists granted by the platform.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct LaunchAllowedDomains {
    /// Domains permitted for trusted requests.
    pub request: Vec<String>,
    /// Domains permitted for uploads.
    pub upload: Vec<String>,
    /// Domains permitted for downloads.
    pub download: Vec<String>,
    /// Domains permitted for sockets.
    pub socket: Vec<String>,
}

#[derive(Deserialize)]
struct AllowedLaunch {
    app_id: String,
    path: String,
    launch_ticket: String,
    ticket_expires_at: DateTime<Utc>,
    capabilities: Vec<String>,
    scopes: Vec<String>,
    allowed_domains: LaunchAllowedDomains,
    version_code: Option<i64>,
    version_name: Option<String>,
}

/// The selected release and scene bound to one launch ticket.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct LaunchInfo {
    pub(crate) version_code: i64,
    version_name: String,
    pub(crate) scene: u32,
    from_cache: bool,
}

impl AllowedLaunch {
    /// Retains selected release information when the issuer supports it.
    fn online_launch_info(&self, scene: u32) -> Option<LaunchInfo> {
        let code = self.version_code.filter(|code| *code > 0)?;
        let name = self
            .version_name
            .as_ref()
            .filter(|name| !name.trim().is_empty())?;
        Some(LaunchInfo {
            version_code: code,
            version_name: name.clone(),
            scene,
            from_cache: false,
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct RefusedLaunch {
    reason: RefusalReason,
    action: RefusalAction,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum RefusalReason {
    Delisted,
    Suspended,
    HostNotBound,
    DiminaTooOld,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum RefusalAction {
    Keep,
    Uninstall,
}

impl RefusedLaunch {
    /// Classifies the refusal for the offline policy.
    fn cache_decision(&self) -> LaunchDecision {
        match self.reason {
            RefusalReason::Delisted => LaunchDecision::Delisted,
            RefusalReason::Suspended => LaunchDecision::Suspended,
            _ => LaunchDecision::Refused,
        }
    }

    /// Preserve the denial reason and the exact action issued by the platform.
    fn into_plan(self) -> LaunchPlan {
        let reason = match self.reason {
            RefusalReason::Delisted => "delisted",
            RefusalReason::Suspended => "suspended",
            RefusalReason::HostNotBound => "host_not_bound",
            RefusalReason::DiminaTooOld => "dimina_too_old",
        };
        let action = match self.action {
            RefusalAction::Keep => "keep",
            RefusalAction::Uninstall => "uninstall",
        };
        LaunchPlan::refused(Some(reason.into()), Some(action.into()))
    }
}

struct TicketRecord {
    selector: String,
    expires_at: DateTime<Utc>,
    policy: LaunchPolicy,
    launch_info: Option<LaunchInfo>,
    closed: tokio_util::sync::CancellationToken,
    authorization_watches: std::sync::Arc<crate::bridge::BridgeWatches>,
}

impl Drop for TicketRecord {
    /// Cancels work owned by the container whenever its ticket leaves the registry.
    fn drop(&mut self) {
        self.closed.cancel();
    }
}

impl TicketRecord {
    /// Match the canonical application and enforce the issuer's deadline.
    fn applies(&self, app_id: &str, now: DateTime<Utc>) -> bool {
        self.expires_at > now && self.policy.namespace.app_id() == app_id
    }
}

/// Launch authorizations tied to this instance; only digests are stored in the index.
#[derive(Default)]
pub(crate) struct TicketBook {
    records: Mutex<HashMap<[u8; 32], TicketRecord>>,
    closed: std::sync::atomic::AtomicBool,
}

impl TicketBook {
    /// Shares the auth watches for this valid ticket even before it binds to an account.
    pub(crate) fn authorization_watches(
        &self,
        digest: &[u8; 32],
        app_id: &str,
    ) -> SdkResult<std::sync::Arc<crate::bridge::BridgeWatches>> {
        self.with_record(digest, app_id, crate::time::utc_now(), |record| {
            record.authorization_watches.clone()
        })
    }

    /// Register one immutable authorization after successful online launch checks.
    fn insert(&self, digest: [u8; 32], record: TicketRecord, now: DateTime<Utc>) -> SdkResult<()> {
        let mut tickets = self.records.lock().map_err(|_| unavailable_ticket_book())?;
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(crate::SdkError::not_initialized());
        }
        tickets.retain(|_, stored| stored.expires_at > now);
        if tickets.contains_key(&digest) {
            return Err(invalid_launch());
        }
        tickets.insert(digest, record);
        Ok(())
    }

    /// Observes one authorized ticket without selecting a surface.
    pub(crate) fn lifetime(
        &self,
        digest: &[u8; 32],
        app_id: &str,
    ) -> SdkResult<(tokio_util::sync::CancellationToken, DateTime<Utc>)> {
        self.with_record(digest, app_id, crate::time::utc_now(), |record| {
            (record.closed.clone(), record.expires_at)
        })
    }

    /// Closes every outstanding container authorization when the host account exits.
    pub(crate) fn revoke_all(&self) -> SdkResult<()> {
        self.records
            .lock()
            .map_err(|_| unavailable_ticket_book())?
            .clear();
        Ok(())
    }

    /// Revokes existing tickets and prevents outstanding launch checks from admitting new ones.
    pub(crate) fn close_book(&self) -> SdkResult<()> {
        self.closed
            .store(true, std::sync::atomic::Ordering::Release);
        self.revoke_all()
    }

    /// Resolve a denied selector and revoke every affected live ticket under the same lock.
    pub(crate) fn revoke_selector(
        &self,
        selector: &str,
        cached_canonical: Option<&str>,
    ) -> SdkResult<Option<String>> {
        let mut tickets = self.records.lock().map_err(|_| unavailable_ticket_book())?;
        let denied_apps: HashSet<_> = tickets
            .values()
            .filter(|record| record.selector == selector)
            .map(|record| record.policy.namespace.clone())
            .collect();
        let canonical = [cached_canonical, Some(selector)]
            .into_iter()
            .flatten()
            .find(|id| PublicIdKind::MiniApp.decode(id).is_some());
        let resolved = canonical.or_else(|| {
            let only = denied_apps
                .iter()
                .next()
                .filter(|_| denied_apps.len() == 1)?;
            Some(only.app_id())
        });
        tickets.retain(|_, record| {
            Some(record.policy.namespace.app_id()) != canonical
                && !denied_apps.contains(&record.policy.namespace)
        });
        drop(tickets);
        tracing::debug!(
            resolved = resolved.is_some(),
            "revoked launch authorizations"
        );
        Ok(resolved.map(str::to_owned))
    }

    /// Validate a receipt and run a read of its authorization without copying the ticket.
    fn with_valid<T>(
        &self,
        ticket: &str,
        app_id: &str,
        now: DateTime<Utc>,
        read: impl FnOnce(&LaunchPolicy) -> T,
    ) -> SdkResult<T> {
        let digest = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, ticket)
            .ok_or_else(ticket_mismatch)?;
        self.with_digest(&digest, app_id, now, read)
    }

    /// Check the receipt for an existing handle that retains only a digest.
    pub(crate) fn with_digest<T>(
        &self,
        digest: &[u8; 32],
        app_id: &str,
        now: DateTime<Utc>,
        read: impl FnOnce(&LaunchPolicy) -> T,
    ) -> SdkResult<T> {
        self.with_record(digest, app_id, now, |record| read(&record.policy))
    }

    /// Resolves the canonical launch policy for a trusted host subscription.
    pub(crate) fn policy_for_digest(&self, digest: &[u8; 32]) -> SdkResult<LaunchPolicy> {
        let tickets = self.records.lock().map_err(|_| unavailable_ticket_book())?;
        tickets
            .get(digest)
            .filter(|record| record.expires_at > crate::time::utc_now())
            .map(|record| record.policy.clone())
            .ok_or_else(ticket_mismatch)
    }

    /// Reads the release metadata from an authorized, still-valid container ticket.
    pub(crate) fn launch_info(
        &self,
        digest: &[u8; 32],
        app_id: &str,
    ) -> SdkResult<Option<LaunchInfo>> {
        self.with_record(digest, app_id, crate::time::utc_now(), |record| {
            record.launch_info.clone()
        })
    }

    /// Validates and borrows the exact ticket record for the named application.
    fn with_record<T>(
        &self,
        digest: &[u8; 32],
        app_id: &str,
        now: DateTime<Utc>,
        read: impl FnOnce(&TicketRecord) -> T,
    ) -> SdkResult<T> {
        let tickets = self.records.lock().map_err(|_| unavailable_ticket_book())?;
        let record = tickets
            .get(digest)
            .filter(|record| record.applies(app_id, now))
            .ok_or_else(ticket_mismatch)?;
        Ok(read(record))
    }

    /// Grants IM only to the admitted container and returns its revocation signal.
    #[cfg(feature = "im")]
    pub(crate) fn im_ticket(
        &self,
        digest: &[u8; 32],
        app_id: &str,
    ) -> SdkResult<(tokio_util::sync::CancellationToken, DateTime<Utc>)> {
        self.with_record(digest, app_id, crate::time::utc_now(), |record| {
            if !record
                .policy
                .capabilities
                .iter()
                .any(|value| matches!(value.as_str(), "im" | "im.session"))
            {
                return Err(crate::SdkError::api_failure(
                    3004,
                    "IM capability not approved".into(),
                ));
            }
            Ok((record.closed.clone(), record.expires_at))
        })?
    }

    /// Invalidate only the receipt for the named container.
    fn close(&self, ticket: &str, app_id: &str, now: DateTime<Utc>) -> SdkResult<[u8; 32]> {
        let digest = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, ticket)
            .ok_or_else(ticket_mismatch)?;
        let mut tickets = self.records.lock().map_err(|_| unavailable_ticket_book())?;
        if tickets
            .get(&digest)
            .is_none_or(|record| !record.applies(app_id, now))
        {
            return Err(ticket_mismatch());
        }
        tickets.remove(&digest);
        Ok(digest)
    }
}

impl MpSdk {
    /// Prepare a launch using the default host options.
    pub async fn prepare_launch(&self, app_id: &str) -> SdkResult<LaunchPlan> {
        let mut options = LaunchOptions::default();
        if let Some(locale) = self.configured_locale() {
            options.locale = locale;
        }
        self.prepare_launch_with(app_id, options).await
    }

    /// Check the platform policy and return the data needed by the host container.
    pub async fn prepare_launch_with(
        &self,
        app_id: &str,
        options: LaunchOptions<'_>,
    ) -> SdkResult<LaunchPlan> {
        self.prepare_launch_in_scene(app_id, options, DEFAULT_LAUNCH_SCENE)
            .await
    }

    /// Prepares a launch and records the scene passed to the host container.
    pub async fn prepare_launch_in_scene(
        &self,
        app_id: &str,
        options: LaunchOptions<'_>,
        scene: u32,
    ) -> SdkResult<LaunchPlan> {
        let launch = self.prepare_launch_for_app(app_id, options, scene);
        #[cfg(not(target_arch = "wasm32"))]
        let launch = self.trace_app(app_id, launch);
        launch.await
    }

    /// Applies the launch policy and cache under the current application operation.
    async fn prepare_launch_for_app(
        &self,
        app_id: &str,
        options: LaunchOptions<'_>,
        scene: u32,
    ) -> SdkResult<LaunchPlan> {
        if app_id.trim().is_empty() {
            return Err(SdkError::InvalidInput("missing launch app ID".into()));
        }
        self.ensure_open()?;
        // Apply online decisions in request order for this device and SDK instance.
        let _gate = self.launch_gate.lock().await;
        self.ensure_open()?;
        let data = match self.check_launch_online(app_id, options).await {
            Ok(data) => data,
            Err(error) if crate::platform_http::is_offline(&error) => {
                return self.open_cached_launch(app_id, options.locale, scene).await;
            }
            Err(error) => return self.reject_online_error(error).await,
        };
        let checked = crate::time::utc_now();
        match data.get("allowed").and_then(serde_json::Value::as_bool) {
            Some(false) => {
                let refusal: RefusedLaunch =
                    serde_json::from_value(data).map_err(|_| invalid_launch())?;
                let canonical = self
                    .save_launch(
                        app_id,
                        checked,
                        refusal.cache_decision(),
                        CachedGrant::Refused(refusal.clone()),
                    )
                    .await;
                let app_id = self.tickets.revoke_selector(app_id, canonical.as_deref())?;
                return Ok(LaunchPlan {
                    app_id,
                    ..refusal.into_plan()
                });
            }
            Some(true) => {}
            None => return Err(invalid_launch()),
        }
        let receipt: AllowedLaunch = serde_json::from_value(data).map_err(|_| invalid_launch())?;
        let launch_info = receipt.online_launch_info(scene);
        let ticket = Zeroizing::new(receipt.launch_ticket);
        if (PublicIdKind::MiniApp.decode(app_id).is_some() && receipt.app_id != app_id)
            || !valid_entry_path(&receipt.path)
        {
            return Err(invalid_launch());
        }
        AppNamespace::new(&receipt.app_id)?;
        OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, &ticket)
            .ok_or_else(invalid_launch)?;
        if receipt.ticket_expires_at <= checked {
            return Err(invalid_launch());
        }
        let manifest = match self.device_sessions()?.manifest_tokens().current().await {
            Ok(manifest) => manifest,
            Err(error) => return self.reject_online_error(error).await,
        };
        let grant = OfflineLaunch {
            app_id: receipt.app_id,
            path: receipt.path,
            expires_at: receipt.ticket_expires_at,
            manifest: CachedManifest {
                token: manifest.token().to_owned(),
            },
            capabilities: receipt.capabilities,
            scopes: receipt.scopes,
            allowed_domains: receipt.allowed_domains,
            info: launch_info,
        };
        let plan = self.admit_launch(app_id, &ticket, &grant, options.locale, false)?;
        self.save_launch(
            app_id,
            checked,
            LaunchDecision::Allowed,
            CachedGrant::Allowed(Box::new(grant)),
        )
        .await;
        Ok(plan)
    }

    /// Performs the authoritative online launch check using the enrolled device.
    async fn check_launch_online(
        &self,
        app_id: &str,
        options: LaunchOptions<'_>,
    ) -> SdkResult<serde_json::Value> {
        let device = self.device_sessions()?;
        let request = DistLaunchCheckRequest {
            app_id: app_id.to_owned(),
            device_key_ref: device.enrolled_ref().await?,
            installed_version_code: options.installed_version_code,
        };
        let mut headers = vec![("accept-language", options.locale)];
        if let Some(version) = options.dimina_version {
            headers.push(("x-dimina-version", version));
        }
        self.post_host_with::<DistLaunchCheck>(&request, &headers)
            .await
    }

    /// Persists the new app decision and returns the observed canonical identifier.
    async fn save_launch(
        &self,
        selector: &str,
        checked: DateTime<Utc>,
        decision: LaunchDecision,
        grant: CachedGrant,
    ) -> Option<String> {
        let cache = self.launch_cache.as_ref()?;
        let selector = selector.to_owned();
        let result = self
            .launch_cache_transaction(true, move |snapshot| {
                snapshot.publish(
                    &selector,
                    CachedLaunch {
                        timing: LaunchCacheEntry {
                            decision,
                            checked_at_ms: checked.timestamp_millis(),
                        },
                        grant,
                    },
                );
                snapshot.canonical(&selector).to_owned()
            })
            .await;
        cache.record_write(result.is_ok());
        if result.is_err() {
            tracing::warn!("unable to persist the latest launch decision");
        }
        result.ok()
    }

    /// Keeps an explicit host or device rejection from becoming an offline allowance later.
    async fn reject_online_error(&self, error: SdkError) -> SdkResult<LaunchPlan> {
        if error.api_code() == Some(3400) {
            self.tickets.revoke_all()?;
            if let Some(cache) = &self.launch_cache {
                let now = crate::time::utc_now().timestamp_millis();
                let result = self
                    .launch_cache_transaction(true, move |snapshot| snapshot.invalidate_grants(now))
                    .await;
                cache.record_write(result.is_ok());
            }
        }
        Err(error)
    }

    /// Recovers only a durable, eligible decision and issues a new local receipt for an allowance.
    async fn open_cached_launch(
        &self,
        selector: &str,
        locale: &str,
        scene: u32,
    ) -> SdkResult<LaunchPlan> {
        if !self
            .launch_cache
            .as_ref()
            .is_some_and(|cache| cache.usable())
        {
            return Err(offline_unavailable());
        }
        let app = selector.to_owned();
        let (canonical, stored) = self
            .launch_cache_transaction(false, move |snapshot| {
                snapshot
                    .lookup(&app)
                    .map(|entry| (snapshot.canonical(&app).to_owned(), entry))
            })
            .await
            .map_err(|_| offline_unavailable())?
            .ok_or_else(offline_unavailable)?;
        let cutoff =
            DateTime::from_timestamp_millis(stored.timing.checked_at_ms).and_then(|checked| {
                checked.checked_add_signed(TimeDelta::milliseconds(LAUNCH_ALLOWED_CACHE_TTL_MS))
            });
        match stored
            .offline(crate::time::utc_now())
            .ok_or_else(offline_unavailable)?
        {
            CachedGrant::Refused(refusal) => {
                let app_id = self.tickets.revoke_selector(selector, Some(&canonical))?;
                Ok(LaunchPlan {
                    from_cache: true,
                    app_id,
                    ..refusal.into_plan()
                })
            }
            CachedGrant::Allowed(mut grant) => {
                let ticket = OpaqueToken::generate(TokenPrefix::LaunchTicket)
                    .map_err(|_| offline_unavailable())?;
                grant.expires_at = grant
                    .expires_at
                    .min(cutoff.ok_or_else(offline_unavailable)?);
                if let Some(info) = &mut grant.info {
                    info.scene = scene;
                    info.from_cache = true;
                }
                tracing::debug!("using cached launch decision");
                self.admit_launch(selector, ticket.expose(), &grant, locale, true)
            }
        }
    }

    /// Runs a cache transaction with the platform's private storage implementation.
    async fn launch_cache_transaction<T: Send + 'static>(
        &self,
        write: bool,
        apply: impl FnOnce(&mut Snapshot) -> T + Send + 'static,
    ) -> SdkResult<T> {
        let cache = self.launch_cache.as_ref().ok_or_else(offline_unavailable)?;
        #[cfg(not(target_arch = "wasm32"))]
        return cache.transact(self.runtime(), write, apply).await;
        #[cfg(target_arch = "wasm32")]
        cache.transact(write, apply).await
    }

    /// Registers a per-view receipt and builds the corresponding manifest URL.
    fn admit_launch(
        &self,
        selector: &str,
        ticket: &str,
        grant: &OfflineLaunch,
        locale: &str,
        from_cache: bool,
    ) -> SdkResult<LaunchPlan> {
        let namespace = AppNamespace::new(&grant.app_id)?;
        let digest = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, ticket)
            .ok_or_else(invalid_launch)?;
        let mut endpoint = self.base_url().clone();
        endpoint.set_path(&format!(
            "{}{}",
            const { DistManifestGet::SURFACE.prefix() },
            DistManifestGet::PATH.replace("{appId}", namespace.app_id())
        ));
        let manifest_url =
            manifest_url_with_token(endpoint.as_str(), &grant.manifest.token, locale);
        let now = crate::time::utc_now();
        if grant.expires_at <= now {
            return Err(if from_cache {
                offline_unavailable()
            } else {
                invalid_launch()
            });
        }
        self.tickets.insert(
            digest,
            TicketRecord {
                closed: Default::default(),
                authorization_watches: std::sync::Arc::new(crate::bridge::BridgeWatches::new(
                    crate::bridge::BridgeStream::Auth,
                )),
                selector: selector.to_owned(),
                expires_at: grant.expires_at,
                launch_info: grant.info.clone(),
                policy: LaunchPolicy {
                    namespace,
                    capabilities: grant.capabilities.clone(),
                    scopes: grant.scopes.clone(),
                    allowed_domains: grant.allowed_domains.clone(),
                },
            },
            now,
        )?;
        Ok(LaunchPlan {
            allowed: true,
            app_id: Some(grant.app_id.clone()),
            ticket: Some(ticket.to_owned()),
            manifest_url: Some(manifest_url),
            entry_path: Some(grant.path.clone()),
            from_cache,
            version_code: grant.info.as_ref().map(|info| info.version_code),
            ..LaunchPlan::default()
        })
    }

    /// Verify that a ticket belongs to this SDK instance and the given canonical app.
    pub fn verify_launch_ticket(&self, ticket: &str, app_id: &str) -> SdkResult<()> {
        self.tickets
            .with_valid(ticket, app_id, crate::time::utc_now(), |_| ())
    }

    /// Resolve the launch policy for the same checked ticket and app.
    pub fn launch_policy(&self, ticket: &str, app_id: &str) -> SdkResult<LaunchPolicy> {
        self.tickets
            .with_valid(ticket, app_id, crate::time::utc_now(), Clone::clone)
    }

    /// Invalidate the startup receipt when its container is closed.
    pub fn close_launch_ticket(&self, ticket: &str, app_id: &str) -> SdkResult<()> {
        let digest = self.tickets.close(ticket, app_id, crate::time::utc_now())?;
        self.bindings
            .close_container(&AppNamespace::new(app_id)?, &digest)
    }
}

/// Require a package-relative path without a URL authority or a query.
fn valid_entry_path(path: &str) -> bool {
    !path.contains(['\\', '?', '#', ':', '%'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

/// Report a malformed platform response without embedding credentials.
fn invalid_launch() -> SdkError {
    SdkError::SerializationError("invalid platform launch receipt".into())
}

/// Reports loss of the platform without a usable cached decision.
fn offline_unavailable() -> SdkError {
    crate::SdkError::api_failure(
        9001,
        "network unavailable and no usable launch decision".into(),
    )
}

/// Report a poisoned index without leaking ticket contents.
fn unavailable_ticket_book() -> SdkError {
    SdkError::Internal("launch ticket index unavailable".into())
}

/// Use one public error and a redacted security log for all invalid or foreign receipts.
pub(crate) fn ticket_mismatch() -> SdkError {
    tracing::warn!("launch ticket rejected");
    crate::SdkError::api_failure(1302, "ticket_mismatch".into())
}

impl LaunchPlan {
    /// A refused plan: no ticket and no manifest URL are issued (SC-10).
    pub fn refused(reason: Option<String>, action: Option<String>) -> Self {
        Self {
            allowed: false,
            reason,
            action,
            ..Self::default()
        }
    }
}

/// Server decision class of `dist.launch.check` that drives offline caching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchDecision {
    /// Launch allowed; cached for [`LAUNCH_ALLOWED_CACHE_TTL_MS`].
    Allowed,
    /// App delisted; cached without expiry.
    Delisted,
    /// App suspended; cached without expiry.
    Suspended,
    /// Any other refusal; not reused offline.
    Refused,
}

/// A cached `dist.launch.check` decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchCacheEntry {
    /// Decision class.
    pub decision: LaunchDecision,
    /// When the decision was received, Unix milliseconds.
    pub checked_at_ms: i64,
}

impl LaunchCacheEntry {
    /// True when the entry may answer a launch at `now_ms` while offline (SC-10:
    /// allowed for 24 h; delisted / suspended never expire; other refusals never reused).
    pub fn usable_offline(&self, now_ms: i64) -> bool {
        match self.decision {
            LaunchDecision::Allowed => {
                now_ms >= self.checked_at_ms
                    && now_ms.saturating_sub(self.checked_at_ms) < LAUNCH_ALLOWED_CACHE_TTL_MS
            }
            LaunchDecision::Delisted | LaunchDecision::Suspended => true,
            LaunchDecision::Refused => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host refusal is absent from the mini-program's event catalog.
    #[test]
    fn should_keep_launch_refusals_out_of_the_mini_program_bridge() {
        assert_eq!(
            crate::bridge::qualified_bridge_event("MPUpdate.LaunchRefused"),
            "MPBridge.unknown"
        );
    }

    /// Closing one container has no effect on other tickets for the same application.
    #[test]
    fn should_close_only_the_matching_container_ticket() {
        let book = TicketBook::default();
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let expiry = now + chrono::TimeDelta::hours(24);
        let app = PublicIdKind::MiniApp.encode(1);
        let other_app = PublicIdKind::MiniApp.encode(2);
        let tokens = (0..2)
            .map(|_| {
                let token = OpaqueToken::generate(TokenPrefix::LaunchTicket).unwrap();
                book.insert(
                    token.hash(),
                    TicketRecord {
                        closed: Default::default(),
                        authorization_watches: std::sync::Arc::new(
                            crate::bridge::BridgeWatches::new(crate::bridge::BridgeStream::Auth),
                        ),
                        selector: app.clone(),
                        expires_at: expiry,
                        launch_info: None,
                        policy: LaunchPolicy {
                            namespace: AppNamespace::new(&app).unwrap(),
                            capabilities: Vec::new(),
                            scopes: Vec::new(),
                            allowed_domains: LaunchAllowedDomains {
                                request: Vec::new(),
                                upload: Vec::new(),
                                download: Vec::new(),
                                socket: Vec::new(),
                            },
                        },
                    },
                    now,
                )
                .unwrap();
                token
            })
            .collect::<Vec<_>>();
        let first = tokens[0].expose();
        let second = tokens[1].expose();
        assert_eq!(
            book.close(first, &other_app, now).unwrap_err().error_code(),
            1302
        );
        assert!(book.with_valid(first, &app, now, |_| ()).is_ok());
        book.close(first, &app, now).unwrap();
        assert_eq!(
            book.with_valid(first, &app, now, |_| ())
                .unwrap_err()
                .error_code(),
            1302
        );
        assert!(book.with_valid(second, &app, now, |_| ()).is_ok());
        assert_eq!(
            book.with_valid(second, &app, expiry, |_| ())
                .unwrap_err()
                .error_code(),
            1302
        );
        assert!(TicketBook::default()
            .with_valid(second, &app, now, |_| ())
            .is_err());
    }

    #[test]
    fn should_not_issue_ticket_when_refused() {
        let plan = LaunchPlan::refused(Some("delisted".into()), Some("uninstall".into()));
        assert!(!plan.allowed);
        assert_eq!(plan.action.as_deref(), Some("uninstall"));
        assert!(plan.ticket.is_none() && plan.manifest_url.is_none());
    }

    #[test]
    fn should_expire_allowed_cache_after_24h() {
        let entry = LaunchCacheEntry {
            decision: LaunchDecision::Allowed,
            checked_at_ms: 1_000,
        };
        assert!(!entry.usable_offline(999));
        assert!(entry.usable_offline(1_000 + TimeDelta::hours(20).num_milliseconds()));
        assert!(entry.usable_offline(1_000 + LAUNCH_ALLOWED_CACHE_TTL_MS - 1));
        assert!(!entry.usable_offline(1_000 + LAUNCH_ALLOWED_CACHE_TTL_MS));
        assert!(!entry.usable_offline(1_000 + TimeDelta::hours(25).num_milliseconds()));
    }

    #[test]
    fn should_keep_delisted_and_suspended_forever_and_never_reuse_refused() {
        for (decision, usable) in [
            (LaunchDecision::Delisted, true),
            (LaunchDecision::Suspended, true),
            (LaunchDecision::Refused, false),
        ] {
            let entry = LaunchCacheEntry {
                decision,
                checked_at_ms: 0,
            };
            assert_eq!(
                entry.usable_offline(TimeDelta::days(30).num_milliseconds()),
                usable
            );
            assert_eq!(entry.usable_offline(i64::MAX), usable);
        }
    }

    #[test]
    fn should_serialize_decision_in_snake_case() {
        assert_eq!(
            serde_json::to_string(&LaunchDecision::Suspended).unwrap(),
            "\"suspended\""
        );
    }
}
