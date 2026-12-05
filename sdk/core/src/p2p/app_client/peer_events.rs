//! Online directory changes for one bound application.

use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

use tokio::time::{sleep_until, Instant};

use super::{P2pClient, P2pDiscoveredPeer};
use crate::{app_session::AppLifetime, p2p::P2pDeviceTarget, SdkResult};

const DIRECTORY_INTERVAL: Duration = Duration::from_secs(3);

/// An online status change for a device in the current application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum P2pPeerEvent {
    /// A device appeared in the online directory.
    Found(P2pDiscoveredPeer),
    /// A device is no longer in the online directory.
    Lost(P2pDiscoveredPeer),
}

/// Independent cursor over the current app's online device directory.
pub struct P2pPeerSubscription {
    client: P2pClient,
    lifetime: AppLifetime,
    next_poll: Instant,
    online: HashMap<P2pDeviceTarget, P2pDiscoveredPeer>,
    pending: VecDeque<P2pPeerEvent>,
}

impl P2pClient {
    /// Subscribes to devices appearing or disappearing from the authenticated directory.
    pub fn on_peer(&self) -> SdkResult<P2pPeerSubscription> {
        let sdk = self.session.require_capability("p2p")?;
        let lifetime = self.session.lifetime(&sdk)?;
        Ok(P2pPeerSubscription {
            client: self.clone(),
            lifetime,
            next_poll: Instant::now(),
            online: HashMap::new(),
            pending: VecDeque::new(),
        })
    }
}

impl P2pPeerSubscription {
    /// Awaits the next change, or returns when the application loses authorization.
    pub async fn next(&mut self) -> SdkResult<P2pPeerEvent> {
        loop {
            self.lifetime.check()?;
            if let Some(event) = self.pending.pop_front() {
                return Ok(event);
            }
            let snapshot = tokio::select! {
                biased;
                () = self.lifetime.ended() => return self.lifetime.check().and(Err(crate::SdkError::operation_cancelled())),
                snapshot = async {
                    sleep_until(self.next_poll).await;
                    self.client.discover().await
                } => snapshot,
            };
            self.next_poll = Instant::now() + DIRECTORY_INTERVAL;
            self.lifetime.check()?;
            self.record_snapshot(snapshot?);
        }
    }

    /// Compares devices by their stable account and device, retaining newer address information.
    fn record_snapshot(&mut self, peers: Vec<P2pDiscoveredPeer>) {
        let online: HashMap<_, _> = peers
            .into_iter()
            .map(|peer| {
                let id = &peer.id;
                (
                    P2pDeviceTarget::new(id.app_id, id.account_id, id.device_id),
                    peer,
                )
            })
            .collect();
        let previous = std::mem::replace(&mut self.online, online);
        self.pending.extend(
            self.online
                .iter()
                .filter(|(device, _)| !previous.contains_key(device))
                .map(|(_, peer)| P2pPeerEvent::Found(peer.clone())),
        );
        self.pending.extend(
            previous
                .into_iter()
                .filter(|(device, _)| !self.online.contains_key(device))
                .map(|(_, peer)| P2pPeerEvent::Lost(peer)),
        );
    }
}
