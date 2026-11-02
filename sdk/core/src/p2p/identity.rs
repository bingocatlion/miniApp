use serde::{Deserialize, Serialize};

/// Device-level P2P peer identity.
///
/// P2P routing is scoped by `app_id + account_id + device_id`; the endpoint id
/// is transport addressing material and can change without changing the device.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct P2pPeerId {
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
    pub endpoint_id: String,
}

impl P2pPeerId {
    /// Create a new device-level P2P peer id.
    pub fn new(
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: impl Into<String>,
    ) -> Self {
        Self {
            app_id,
            account_id,
            device_id,
            endpoint_id: endpoint_id.into(),
        }
    }
}

/// Local device identity owned by a running P2P service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pLocalIdentity {
    peer_id: P2pPeerId,
}

impl P2pLocalIdentity {
    /// Create a local identity from a device-level peer id.
    pub fn new(peer_id: P2pPeerId) -> Self {
        Self { peer_id }
    }

    /// Return the current local peer id.
    pub fn peer_id(&self) -> &P2pPeerId {
        &self.peer_id
    }

    /// Update transport endpoint material without changing account/device scope.
    pub fn update_endpoint(&mut self, endpoint_id: impl Into<String>) {
        self.peer_id.endpoint_id = endpoint_id.into();
    }
}
