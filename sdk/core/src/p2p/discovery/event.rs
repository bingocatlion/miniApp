use crate::errors::{Result, SdkError};
use im_protocol::protocol::{
    uk_update, uk_updates, P2pDevicePeer, P2pDiscoveryAdvertisement, P2pDiscoveryCapability,
    P2pEndpointInfo, UkUpdate, UkUpdates, UpdateP2pEndpointChangedCtor,
    UpdateP2pPeerCapabilityChangedCtor, UpdateP2pPeerDiscoveredCtor, UpdateP2pPeerExpiredCtor,
    UpdateShortCtor,
};
use serde_json::{json, Value};

use super::{P2pDiscoveryCacheEvent, P2pDiscoveryPeer, P2pSdkLocalUpdate};

/// Convert one LAN discovery cache transition to an im-protocol local update.
pub fn discovery_event_to_uk_updates(
    event: &P2pDiscoveryCacheEvent,
    date: i64,
) -> Result<UkUpdates> {
    let update = match event {
        P2pDiscoveryCacheEvent::Discovered { peer } => UkUpdate {
            kind: Some(uk_update::Kind::UpdateP2pPeerDiscovered(
                UpdateP2pPeerDiscoveredCtor {
                    advertisement: Some(peer.advertisement.clone()),
                    date,
                },
            )),
        },
        P2pDiscoveryCacheEvent::Expired { peer, reason } => UkUpdate {
            kind: Some(uk_update::Kind::UpdateP2pPeerExpired(
                UpdateP2pPeerExpiredCtor {
                    peer: Some(peer_to_protocol(peer)),
                    date,
                    reason: reason.clone(),
                },
            )),
        },
        P2pDiscoveryCacheEvent::EndpointChanged { old_peer, new_peer } => UkUpdate {
            kind: Some(uk_update::Kind::UpdateP2pEndpointChanged(
                UpdateP2pEndpointChangedCtor {
                    old_peer: Some(peer_to_protocol(old_peer)),
                    new_peer: Some(peer_to_protocol(new_peer)),
                    date,
                },
            )),
        },
        P2pDiscoveryCacheEvent::CapabilityChanged { peer, capability } => UkUpdate {
            kind: Some(uk_update::Kind::UpdateP2pPeerCapabilityChanged(
                UpdateP2pPeerCapabilityChangedCtor {
                    peer: Some(peer_to_protocol(peer)),
                    capability: Some(capability.clone()),
                    date,
                },
            )),
        },
        P2pDiscoveryCacheEvent::IgnoredDifferentApp { .. } | P2pDiscoveryCacheEvent::Noop => {
            return Err(SdkError::InvalidInput(
                "p2p discovery cache event does not produce an update".to_string(),
            ));
        }
    };

    Ok(UkUpdates {
        kind: Some(uk_updates::Kind::UpdateShort(UpdateShortCtor {
            update: Some(update),
            date: saturating_i32_date(date),
        })),
    })
}

/// Convert one LAN discovery cache transition to SDK-local JSON event payload.
pub fn discovery_event_to_sdk_update_json(
    event: &P2pDiscoveryCacheEvent,
    date: i64,
) -> Result<P2pSdkLocalUpdate> {
    let (kind, app_id, payload) = match event {
        P2pDiscoveryCacheEvent::Discovered { peer } => (
            "p2p.peer_discovered",
            peer.key.app_id,
            json!({ "peer": peer_json(peer) }),
        ),
        P2pDiscoveryCacheEvent::Expired { peer, reason } => (
            "p2p.peer_expired",
            peer.key.app_id,
            json!({ "peer": peer_json(peer), "reason": reason }),
        ),
        P2pDiscoveryCacheEvent::EndpointChanged { old_peer, new_peer } => (
            "p2p.endpoint_changed",
            new_peer.key.app_id,
            json!({ "old_peer": peer_json(old_peer), "new_peer": peer_json(new_peer) }),
        ),
        P2pDiscoveryCacheEvent::CapabilityChanged { peer, capability } => (
            "p2p.peer_capability_changed",
            peer.key.app_id,
            json!({ "peer": peer_json(peer), "capability": capability_json(capability) }),
        ),
        P2pDiscoveryCacheEvent::IgnoredDifferentApp { .. } | P2pDiscoveryCacheEvent::Noop => {
            return Err(SdkError::InvalidInput(
                "p2p discovery cache event does not produce an SDK update".to_string(),
            ));
        }
    };

    let mut payload_json = json!({
        "kind": kind,
        "origin": "sdk_local",
        "authority": "local_observation",
        "app_id": app_id,
        "date": date,
    });
    if let (Some(target), Some(source)) = (payload_json.as_object_mut(), payload.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }

    Ok(P2pSdkLocalUpdate {
        kind: kind.to_string(),
        payload_json: payload_json.to_string(),
    })
}

fn peer_to_protocol(peer: &P2pDiscoveryPeer) -> P2pDevicePeer {
    P2pDevicePeer {
        app_id: peer.key.app_id,
        account_id: peer.key.account_id,
        device_id: peer.key.device_id,
        endpoint: peer.advertisement.endpoint.clone(),
        device_name: peer.advertisement.device_name.clone(),
        platform: peer.advertisement.platform.clone(),
        // LAN observation alone cannot establish an authenticated account match.
        same_user: false,
    }
}

fn peer_json(peer: &P2pDiscoveryPeer) -> Value {
    json!({
        "key": {
            "app_id": peer.key.app_id,
            "account_id": peer.key.account_id,
            "device_id": peer.key.device_id,
        },
        "advertisement": advertisement_json(&peer.advertisement),
        "endpoint": peer.advertisement.endpoint.as_ref().map(endpoint_json),
        "first_seen_at": peer.first_seen_at,
        "last_seen_at": peer.last_seen_at,
    })
}

fn advertisement_json(advertisement: &P2pDiscoveryAdvertisement) -> Value {
    json!({
        "app_id": advertisement.app_id,
        "account_id": advertisement.account_id,
        "device_id": advertisement.device_id,
        "endpoint_id": advertisement.endpoint_id,
        "endpoint": advertisement.endpoint.as_ref().map(endpoint_json),
        "device_name": advertisement.device_name,
        "platform": advertisement.platform,
        "capability": advertisement.capability.as_ref().map(capability_json),
        "issued_at": advertisement.issued_at,
        "expires_at": advertisement.expires_at,
        "nonce": advertisement.nonce,
        "signature_len": advertisement.signature.len(),
    })
}

fn endpoint_json(endpoint: &P2pEndpointInfo) -> Value {
    json!({
        "endpoint_id": endpoint.endpoint_id,
        "endpoint_ticket": endpoint.endpoint_ticket,
        "relay_url": endpoint.relay_url,
        "direct_addrs": endpoint.direct_addrs,
        "updated_at": endpoint.updated_at,
        "web_relay_only": endpoint.web_relay_only,
    })
}

fn capability_json(capability: &P2pDiscoveryCapability) -> Value {
    json!({
        "direct_p2p_supported": capability.direct_p2p_supported,
        "relay_supported": capability.relay_supported,
        "lan_discovery_supported": capability.lan_discovery_supported,
        "background_listen_supported": capability.background_listen_supported,
        "web_relay_only": capability.web_relay_only,
        "protocols": capability.protocols,
    })
}

fn saturating_i32_date(date: i64) -> i32 {
    let seconds = if date > i32::MAX as i64 {
        date / 1_000
    } else {
        date
    };
    seconds.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}
