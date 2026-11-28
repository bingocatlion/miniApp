//! Launch plan and `dist.launch.check` offline cache (mp-sdk-core.md §2 `updates/launch.rs`, R27).

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::Mutex,
};

use chrono::{DateTime, Utc};
use mp_contract::{DistLaunchCheck, DistLaunchCheckRequest, DistManifestGet, MethodSpec};
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{AppNamespace, MpSdk, SdkError, SdkResult};

use super::manifest::manifest_url_with_token;

/// An `allowed` launch decision may be reused offline for this long (24 h).
pub const LAUNCH_ALLOWED_CACHE_TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// Dimina scene for a normal host launch.
pub const DEFAULT_LAUNCH_SCENE: u32 = 1001;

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
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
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
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct LaunchInfo {
    version_code: i64,
    version_name: String,
    scene: u32,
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

#[derive(Deserialize)]
struct RefusedLaunch {
    reason: RefusalReason,
    action: RefusalAction,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RefusalReason {
    Delisted,
    Suspended,
    HostNotBound,
    DiminaTooOld,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RefusalAction {
    Keep,
    Uninstall,
}

impl RefusedLaunch {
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
pub(crate) struct TicketBook(Mutex<HashMap<[u8; 32], TicketRecord>>);

impl TicketBook {
    /// Register one immutable authorization after successful online launch checks.
    fn insert(&self, digest: [u8; 32], record: TicketRecord, now: DateTime<Utc>) -> SdkResult<()> {
        let mut tickets = self.0.lock().map_err(|_| unavailable_ticket_book())?;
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
        self.0
            .lock()
            .map_err(|_| unavailable_ticket_book())?
            .clear();
        Ok(())
    }

    /// Remove cached authorizations superseded by a denial for this app.
    pub(crate) fn revoke_selector(&self, app_id: &str) -> SdkResult<()> {
        let mut tickets = self.0.lock().map_err(|_| unavailable_ticket_book())?;
        let denied_apps: HashSet<_> = tickets
            .values()
            .filter(|record| record.selector == app_id)
            .map(|record| record.policy.namespace.clone())
            .collect();
        tickets.retain(|_, record| {
            record.policy.namespace.app_id() != app_id
                && !denied_apps.contains(&record.policy.namespace)
        });
        Ok(())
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
        let tickets = self.0.lock().map_err(|_| unavailable_ticket_book())?;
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
        let tickets = self.0.lock().map_err(|_| unavailable_ticket_book())?;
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
                return Err(SdkError::Api {
                    code: 3004,
                    message: "IM capability not approved".into(),
                });
            }
            Ok((record.closed.clone(), record.expires_at))
        })?
    }

    /// Invalidate only the receipt for the named container.
    fn close(&self, ticket: &str, app_id: &str, now: DateTime<Utc>) -> SdkResult<[u8; 32]> {
        let digest = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, ticket)
            .ok_or_else(ticket_mismatch)?;
        let mut tickets = self.0.lock().map_err(|_| unavailable_ticket_book())?;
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
        self.prepare_launch_with(app_id, LaunchOptions::default())
            .await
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
        if app_id.trim().is_empty() {
            return Err(SdkError::InvalidInput("missing launch app ID".into()));
        }
        // Apply online decisions in request order for this device and SDK instance.
        let _gate = self.launch_gate.lock().await;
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
        let data = self
            .post_host_with::<DistLaunchCheck>(&request, &headers)
            .await?;
        match data.get("allowed").and_then(serde_json::Value::as_bool) {
            Some(false) => {
                let refusal: RefusedLaunch =
                    serde_json::from_value(data).map_err(|_| invalid_launch())?;
                self.tickets.revoke_selector(app_id)?;
                return Ok(refusal.into_plan());
            }
            Some(true) => {}
            None => return Err(invalid_launch()),
        }
        let receipt: AllowedLaunch = serde_json::from_value(data).map_err(|_| invalid_launch())?;
        let launch_info = receipt.online_launch_info(scene);
        let ticket = Zeroizing::new(receipt.launch_ticket);
        let namespace = AppNamespace::new(&receipt.app_id).map_err(|_| invalid_launch())?;
        if (PublicIdKind::MiniApp.decode(app_id).is_some() && receipt.app_id != app_id)
            || !valid_entry_path(&receipt.path)
        {
            return Err(invalid_launch());
        }
        let digest = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, &ticket)
            .ok_or_else(invalid_launch)?;
        if receipt.ticket_expires_at <= crate::time::utc_now() {
            return Err(invalid_launch());
        }
        let manifest = device.manifest_tokens().current().await?;
        let mut endpoint = self.base_url().clone();
        endpoint.set_path(&format!(
            "{}{}",
            DistManifestGet::SURFACE.prefix(),
            DistManifestGet::PATH.replace("{appId}", namespace.app_id())
        ));
        let manifest_url =
            manifest_url_with_token(endpoint.as_str(), manifest.token(), options.locale);
        let now = crate::time::utc_now();
        if receipt.ticket_expires_at <= now {
            return Err(invalid_launch());
        }
        self.tickets.insert(
            digest,
            TicketRecord {
                closed: Default::default(),
                selector: app_id.to_owned(),
                expires_at: receipt.ticket_expires_at,
                launch_info,
                policy: LaunchPolicy {
                    namespace,
                    capabilities: receipt.capabilities,
                    scopes: receipt.scopes,
                    allowed_domains: receipt.allowed_domains,
                },
            },
            now,
        )?;
        Ok(LaunchPlan {
            allowed: true,
            app_id: Some(receipt.app_id),
            ticket: Some(ticket.to_string()),
            manifest_url: Some(manifest_url),
            entry_path: Some(receipt.path),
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

/// Report a poisoned index without leaking ticket contents.
fn unavailable_ticket_book() -> SdkError {
    SdkError::Internal("launch ticket index unavailable".into())
}

/// Use one public error and a redacted security log for all invalid or foreign receipts.
pub(crate) fn ticket_mismatch() -> SdkError {
    tracing::warn!("launch ticket rejected");
    SdkError::Api {
        code: 1302,
        message: "ticket_mismatch".into(),
    }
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
                now_ms.saturating_sub(self.checked_at_ms) < LAUNCH_ALLOWED_CACHE_TTL_MS
            }
            LaunchDecision::Delisted | LaunchDecision::Suspended => true,
            LaunchDecision::Refused => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(entry.usable_offline(1_000 + LAUNCH_ALLOWED_CACHE_TTL_MS - 1));
        assert!(!entry.usable_offline(1_000 + LAUNCH_ALLOWED_CACHE_TTL_MS));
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
