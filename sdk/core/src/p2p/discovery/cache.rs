use std::collections::HashMap;

use im_protocol::protocol::P2pDiscoveryAdvertisement;

use super::{P2pDiscoveryCacheEvent, P2pDiscoveryPeer, P2pDiscoveryPeerKey};

/// App-scoped cache for LAN-discovered P2P peers.
#[derive(Debug, Clone)]
pub struct P2pDiscoveryCache {
    app_id: i64,
    peers: HashMap<P2pDiscoveryPeerKey, P2pDiscoveryPeer>,
}

impl P2pDiscoveryCache {
    /// Create an empty cache for one discovery app scope.
    pub fn new(app_id: i64) -> Self {
        Self {
            app_id,
            peers: HashMap::new(),
        }
    }

    /// Insert or refresh one advertisement and return the resulting transition.
    pub fn upsert_advertisement(
        &mut self,
        advertisement: P2pDiscoveryAdvertisement,
        observed_at: i64,
    ) -> P2pDiscoveryCacheEvent {
        if advertisement.app_id != self.app_id {
            return P2pDiscoveryCacheEvent::IgnoredDifferentApp {
                app_id: advertisement.app_id,
            };
        }

        let key = P2pDiscoveryPeerKey::new(
            advertisement.app_id,
            advertisement.account_id,
            advertisement.device_id,
        );
        let new_peer = P2pDiscoveryPeer {
            key,
            advertisement,
            first_seen_at: observed_at,
            last_seen_at: observed_at,
        };

        let Some(old_peer) = self.peers.get(&key).cloned() else {
            self.peers.insert(key, new_peer.clone());
            return P2pDiscoveryCacheEvent::Discovered { peer: new_peer };
        };

        let mut refreshed_peer = new_peer;
        refreshed_peer.first_seen_at = old_peer.first_seen_at;

        if endpoint_signature(&old_peer.advertisement)
            != endpoint_signature(&refreshed_peer.advertisement)
        {
            self.peers.insert(key, refreshed_peer.clone());
            return P2pDiscoveryCacheEvent::EndpointChanged {
                old_peer,
                new_peer: refreshed_peer,
            };
        }

        if old_peer.advertisement.capability != refreshed_peer.advertisement.capability {
            self.peers.insert(key, refreshed_peer.clone());
            return P2pDiscoveryCacheEvent::CapabilityChanged {
                capability: refreshed_peer
                    .advertisement
                    .capability
                    .clone()
                    .unwrap_or_default(),
                peer: refreshed_peer,
            };
        }

        self.peers.insert(key, refreshed_peer);
        P2pDiscoveryCacheEvent::Noop
    }

    /// Remove and return peers whose advertised or observed lifetime expired.
    pub fn expire(&mut self, now_ms: i64) -> Vec<P2pDiscoveryPeer> {
        let expired_keys: Vec<P2pDiscoveryPeerKey> = self
            .peers
            .iter()
            .filter_map(|(key, peer)| (peer.advertisement.expires_at <= now_ms).then_some(*key))
            .collect();

        expired_keys
            .into_iter()
            .filter_map(|key| self.peers.remove(&key))
            .collect()
    }

    /// List current peers for the requested app scope.
    pub fn list_peers(&self, app_id: i64) -> Vec<P2pDiscoveryPeer> {
        if app_id != self.app_id {
            return Vec::new();
        }
        let mut peers: Vec<P2pDiscoveryPeer> = self.peers.values().cloned().collect();
        peers.sort_by_key(|peer| peer.key);
        peers
    }

    /// Look up one peer by app/account/device identity.
    pub fn get_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
    ) -> Option<&P2pDiscoveryPeer> {
        if app_id != self.app_id {
            return None;
        }
        self.peers
            .get(&P2pDiscoveryPeerKey::new(app_id, account_id, device_id))
    }
}

fn endpoint_signature(advertisement: &P2pDiscoveryAdvertisement) -> Option<(&str, &str)> {
    advertisement.endpoint.as_ref().map(|endpoint| {
        (
            endpoint.endpoint_id.as_str(),
            endpoint.endpoint_ticket.as_str(),
        )
    })
}
