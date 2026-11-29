//! Independent readiness axes for host and application sessions.

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::MpSdk;
#[cfg(feature = "updates")]
use crate::{
    app_session::{AppLifetime, AppSession},
    SdkResult,
};

/// Lifetime of the configured SDK foundation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundationState {
    Cold,
    Ready,
    Stopping,
    Stopped,
}

/// Current platform account binding.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    Unbound,
    Binding,
    Authenticated,
    ReauthRequired,
    Revoked,
}

/// Connectivity of the real-time transport.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Offline,
    Connecting,
    Online,
    Degraded,
}

/// Availability and synchronization of the application's IM surface.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImState {
    Disabled,
    Syncing,
    CaughtUp,
    Recovering,
}

/// Availability of the application's peer service.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum P2pState {
    Disabled,
    Stopped,
    Discovering,
    Running,
}

/// Availability of the application's SDK Store.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreState {
    Disabled,
    Ready,
    Migrating,
    Failed,
}

/// A point-in-time snapshot of the SDK surfaces and authorized capabilities.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReadinessVector {
    pub foundation: FoundationState,
    pub account: AccountState,
    pub connection: ConnectionState,
    pub im: ImState,
    pub p2p: P2pState,
    pub store: StoreState,
    pub capabilities: Vec<String>,
    pub contract_release_id: Option<String>,
}

impl Default for ReadinessVector {
    /// A built foundation starts without an account or a real-time connection.
    fn default() -> Self {
        Self {
            foundation: FoundationState::Ready,
            account: AccountState::Unbound,
            connection: ConnectionState::Offline,
            im: ImState::Disabled,
            p2p: P2pState::Disabled,
            store: StoreState::Disabled,
            capabilities: Vec::new(),
            contract_release_id: None,
        }
    }
}

/// Application readiness notification in the host bridge's event shape.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReadinessEvent {
    /// The current readiness axes for this application container.
    Readiness { vector: ReadinessVector },
}

/// An event subscription to one admitted application container.
#[cfg(feature = "updates")]
pub struct ReadinessSubscription {
    session: AppSession,
    lifetime: AppLifetime,
    host: watch::Receiver<ReadinessVector>,
    im: Option<watch::Receiver<()>>,
    last: ReadinessVector,
}

#[cfg(feature = "updates")]
impl ReadinessSubscription {
    /// Binds snapshots and updates to the application's current generation and ticket.
    pub(crate) fn new(
        session: AppSession,
        lifetime: AppLifetime,
        host: watch::Receiver<ReadinessVector>,
        im: Option<watch::Receiver<()>>,
        last: ReadinessVector,
    ) -> Self {
        Self {
            session,
            lifetime,
            host,
            im,
            last,
        }
    }

    /// Reads the current snapshot for a subscription before consuming changes.
    pub fn current(&self) -> SdkResult<ReadinessVector> {
        self.lifetime.check()?;
        self.session.readiness()
    }

    /// Waits for a different snapshot or the end of the container's authorization.
    pub async fn next(&mut self) -> SdkResult<ReadinessEvent> {
        loop {
            let vector = self.current()?;
            if self.last != vector {
                self.last = vector.clone();
                return Ok(ReadinessEvent::Readiness { vector });
            }
            tokio::select! {
                biased;
                () = self.lifetime.ended() => self.lifetime.check()?,
                _ = self.host.changed() => {},
                () = wait_im_change(self.im.as_mut()) => {},
            }
        }
    }
}

/// Waits only for surfaces configured for this application.
#[cfg(feature = "updates")]
async fn wait_im_change(im: Option<&mut watch::Receiver<()>>) {
    if let Some(im) = im {
        if im.changed().await.is_ok() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

impl MpSdk {
    /// Return instance readiness before app-specific capabilities are applied.
    pub fn readiness(&self) -> ReadinessVector {
        self.readiness.borrow().clone()
    }

    /// Watch the current snapshot, with successive updates replacing older snapshots.
    pub fn subscribe_readiness(&self) -> watch::Receiver<ReadinessVector> {
        self.readiness.subscribe()
    }

    /// Notify receivers when account readiness actually changes.
    #[cfg(feature = "updates")]
    pub(crate) fn set_account_state(&self, account: AccountState) {
        self.bindings.publish_bridge_account_state(account);
        self.readiness.send_if_modified(|state| {
            if state.foundation != FoundationState::Ready || state.account == account {
                return false;
            }
            state.account = account;
            true
        });
        self.bindings.notify_auth_changes();
        tracing::debug!(?account, "platform account readiness updated");
    }
}

#[cfg(all(test, feature = "updates", not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    /// The shared lifetime wakes on expiry even when the server sends no further events.
    #[tokio::test]
    async fn should_wake_readiness_at_ticket_expiry() {
        let lifetime = AppLifetime::new(
            CancellationToken::new(),
            CancellationToken::new(),
            crate::time::utc_now() + chrono::Duration::milliseconds(40),
        );
        tokio::time::timeout(Duration::from_secs(2), lifetime.ended())
            .await
            .expect("the ticket deadline wakes its subscribers");
        assert_eq!(lifetime.check().unwrap_err().error_code(), 1302);
    }
}
