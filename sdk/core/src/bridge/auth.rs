//! Ticket-scoped snapshots for the mini-program authorization stream.

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::watch;

use crate::{app_session::AppLifetime, readiness::AccountState, AppNamespace, MpSdk, SdkResult};

use super::{AuthorizedBridgeCall, BridgeError, Rejection};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorizeArgs {
    scopes: Vec<String>,
    #[serde(default)]
    prompt: crate::developer_auth::Prompt,
}

/// Runs developer OAuth using the bound application rather than any identity supplied by JS.
pub(super) async fn authorize(
    sdk: &Arc<MpSdk>,
    call: AuthorizedBridgeCall,
) -> Result<Value, BridgeError> {
    let request_id = Some(call.request_id);
    let args: AuthorizeArgs = serde_json::from_value(Value::Object(call.parameters))
        .map_err(|_| BridgeError::new(Rejection::InvalidField("scopes"), request_id))?;
    let app = sdk
        .bound_bridge_session(&call.policy.namespace, call.ticket)
        .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
    let scopes: Vec<&str> = args.scopes.iter().map(String::as_str).collect();
    let grant = app.authorize(&scopes, args.prompt).await.map_err(|cause| {
        let rejection = match cause.error_code() {
            9003 => Rejection::ConsentCancelled,
            3412 => Rejection::AuthInvalidScope,
            3413 => Rejection::AuthConsentRequired,
            _ => return BridgeError::from_sdk(cause, request_id),
        };
        BridgeError::new(rejection, request_id)
    })?;
    Ok(
        json!({"code":grant.code(), "code_verifier":grant.code_verifier(),
              "granted_scopes":grant.granted_scopes,"expires_in":grant.expires_in}),
    )
}

/// One authorization event for the current mini-program container.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthBridgeEvent {
    /// Current account binding and scopes from valid SDK-issued access receipts.
    AuthChanged {
        account_state: crate::readiness::AccountState,
        scopes: Vec<String>,
    },
    /// The platform confirmed that an SDK OAuth authorization was revoked.
    AuthorizationRevoked,
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct AuthSnapshot {
    pub(super) epoch: Option<u64>,
    pub(super) scopes: Vec<String>,
    pub(super) account_state: AccountState,
}

impl AuthSnapshot {
    /// Projects the local binding without exposing its identity or generation.
    pub(super) fn into_event(self) -> AuthBridgeEvent {
        AuthBridgeEvent::AuthChanged {
            account_state: self.account_state,
            scopes: self.scopes,
        }
    }
}

pub(super) struct AuthSource {
    sdk: Weak<MpSdk>,
    namespace: AppNamespace,
    ticket: [u8; 32],
    lifetime: AppLifetime,
    changes: watch::Receiver<()>,
    scope_expiry: Option<Duration>,
}

impl AuthSource {
    /// Attaches to a launch ticket before or after the app completes account binding.
    pub(super) fn new(
        sdk: &Arc<MpSdk>,
        namespace: AppNamespace,
        ticket: [u8; 32],
    ) -> SdkResult<Self> {
        let (closed, expires) = sdk.tickets.lifetime(&ticket, namespace.app_id())?;
        Ok(Self {
            sdk: Arc::downgrade(sdk),
            namespace,
            ticket,
            lifetime: AppLifetime::new(Default::default(), closed, expires),
            changes: sdk.bindings.subscribe_auth_changes(),
            scope_expiry: None,
        })
    }

    /// Samples only the current ticket's authorized and locally usable grants.
    pub(super) fn current(&mut self) -> SdkResult<AuthSnapshot> {
        self.changes.borrow_and_update();
        self.lifetime.check()?;
        let sdk = self
            .sdk
            .upgrade()
            .ok_or(crate::SdkError::not_initialized())?;
        let (snapshot, expiry) = snapshot(&sdk, &self.namespace, &self.ticket)?;
        self.scope_expiry = expiry;
        Ok(snapshot)
    }

    /// Wakes when account binding or a grant changes, expires, or its ticket ends.
    pub(super) async fn changed(&mut self) -> SdkResult<()> {
        tokio::select! {
            () = self.lifetime.ended() => self.lifetime.check(),
            result = self.changes.changed() => result.map_err(|_| crate::SdkError::not_initialized()),
            () = wait_for_scope_expiry(self.scope_expiry) => Ok(()),
        }
    }
}

/// Reads the bound generation and intersects its verified receipts with the launch policy.
pub(super) fn snapshot(
    sdk: &MpSdk,
    namespace: &AppNamespace,
    ticket: &[u8; 32],
) -> SdkResult<(AuthSnapshot, Option<Duration>)> {
    let approved = sdk.tickets.with_digest(
        ticket,
        namespace.app_id(),
        crate::time::utc_now(),
        |policy| policy.scopes.clone(),
    )?;
    if sdk.readiness.borrow().account == AccountState::ReauthRequired {
        return Ok((
            AuthSnapshot {
                epoch: None,
                scopes: Vec::new(),
                account_state: AccountState::ReauthRequired,
            },
            None,
        ));
    }
    let (epoch, scopes, expiry) = sdk
        .bindings
        .bridge_auth_snapshot(namespace, ticket, &approved)?;
    let account_state = if epoch.is_some() {
        AccountState::Authenticated
    } else {
        AccountState::Unbound
    };
    Ok((
        AuthSnapshot {
            epoch,
            scopes,
            account_state,
        },
        expiry,
    ))
}

/// With no active receipt there is no independent scope expiration to observe.
async fn wait_for_scope_expiry(remaining: Option<Duration>) {
    if let Some(remaining) = remaining {
        crate::time::sleep(remaining).await;
    } else {
        std::future::pending().await
    }
}
