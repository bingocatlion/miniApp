//! Independent readiness axes for host and application sessions.

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::MpSdk;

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
        self.readiness.send_if_modified(|state| {
            if state.account == account {
                return false;
            }
            state.account = account;
            true
        });
        tracing::debug!(?account, "platform account readiness updated");
    }
}
