use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use im_protocol::protocol::P2pDiscoveryAdvertisement;
use tokio::{
    net::UdpSocket,
    sync::{broadcast, Mutex},
    task::JoinHandle,
    time::{self, Duration},
};

use crate::{
    errors::{Result as SdkResult, SdkError},
    p2p::discovery::{decode_discovery_packet, encode_discovery_packet, P2pDiscoveryConfig},
};

use super::{P2pDiscoveryBackend, P2pDiscoveryBackendEvent};

/// Native UDP backend configuration for P2P LAN discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeUdpP2pDiscoveryConfig {
    pub bind_addr: SocketAddr,
    pub target_addr: SocketAddr,
    pub advertise_interval_ms: u64,
    pub max_packet_bytes: usize,
}

impl NativeUdpP2pDiscoveryConfig {
    /// Build a native UDP config from the SDK discovery config.
    pub fn from_discovery_config(config: &P2pDiscoveryConfig) -> SdkResult<Self> {
        let target_addr: SocketAddr = config.multicast_addr.parse().map_err(|err| {
            SdkError::InvalidInput(format!(
                "invalid p2p discovery multicast addr {}: {err}",
                config.multicast_addr
            ))
        })?;
        let bind_addr = match target_addr {
            SocketAddr::V4(addr) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), addr.port()),
            SocketAddr::V6(addr) => {
                SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), addr.port())
            }
        };
        Ok(Self {
            bind_addr,
            target_addr,
            advertise_interval_ms: config.advertise_interval_ms,
            max_packet_bytes: config.max_packet_bytes,
        })
    }

    /// Build a loopback-friendly config for deterministic tests.
    pub fn loopback(bind_addr: SocketAddr, target_addr: SocketAddr) -> Self {
        Self {
            bind_addr,
            target_addr,
            advertise_interval_ms: 50,
            max_packet_bytes: 8 * 1024,
        }
    }

    /// Returns true when the target address is an IPv4 multicast group.
    pub fn uses_ipv4_multicast(&self) -> bool {
        matches!(self.target_addr, SocketAddr::V4(addr) if addr.ip().is_multicast())
    }
}

/// Native UDP discovery backend.
#[derive(Clone)]
pub struct NativeUdpP2pDiscoveryBackend {
    config: NativeUdpP2pDiscoveryConfig,
    state: Arc<Mutex<NativeUdpDiscoveryState>>,
    events: Arc<Mutex<Vec<P2pDiscoveryBackendEvent>>>,
}

#[derive(Default)]
struct NativeUdpDiscoveryState {
    advertise_task: Option<JoinHandle<()>>,
    browse_task: Option<JoinHandle<()>>,
    shutdown_tx: Option<broadcast::Sender<()>>,
    local_advertisement: Option<P2pDiscoveryAdvertisement>,
}

impl NativeUdpP2pDiscoveryBackend {
    /// Create a native UDP backend.
    pub fn new(config: NativeUdpP2pDiscoveryConfig) -> Self {
        Self {
            config,
            state: Arc::new(Mutex::new(NativeUdpDiscoveryState::default())),
            events: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

#[async_trait(?Send)]
impl P2pDiscoveryBackend for NativeUdpP2pDiscoveryBackend {
    async fn start_advertise(&self, advertisement: P2pDiscoveryAdvertisement) -> SdkResult<()> {
        let mut state = self.state.lock().await;
        state.local_advertisement = Some(advertisement.clone());
        if state.shutdown_tx.is_none() {
            let (shutdown_tx, _) = broadcast::channel(2);
            state.shutdown_tx = Some(shutdown_tx);
        }
        if state.advertise_task.is_some() {
            return Ok(());
        }
        let shutdown_rx = state
            .shutdown_tx
            .as_ref()
            .expect("shutdown tx initialized")
            .subscribe();
        let config = self.config.clone();
        tracing::info!(
            bind_addr = %config.bind_addr,
            target_addr = %config.target_addr,
            "starting p2p discovery advertiser"
        );
        state.advertise_task = Some(tokio::spawn(async move {
            advertise_loop(config, advertisement, shutdown_rx).await;
        }));
        Ok(())
    }

    async fn start_browse(&self) -> SdkResult<()> {
        let mut state = self.state.lock().await;
        if state.shutdown_tx.is_none() {
            let (shutdown_tx, _) = broadcast::channel(2);
            state.shutdown_tx = Some(shutdown_tx);
        }
        if state.browse_task.is_some() {
            return Ok(());
        }
        let shutdown_rx = state
            .shutdown_tx
            .as_ref()
            .expect("shutdown tx initialized")
            .subscribe();
        let config = self.config.clone();
        let events = Arc::clone(&self.events);
        let local_advertisement = state.local_advertisement.clone();
        tracing::info!(
            bind_addr = %config.bind_addr,
            target_addr = %config.target_addr,
            "starting p2p discovery browser"
        );
        state.browse_task = Some(tokio::spawn(async move {
            browse_loop(config, local_advertisement, events, shutdown_rx).await;
        }));
        Ok(())
    }

    async fn stop(&self) -> SdkResult<()> {
        let (advertise_task, browse_task) = {
            let mut state = self.state.lock().await;
            if let Some(shutdown_tx) = state.shutdown_tx.take() {
                let _ = shutdown_tx.send(());
            }
            (state.advertise_task.take(), state.browse_task.take())
        };
        if let Some(task) = advertise_task {
            let _ = time::timeout(Duration::from_secs(1), task).await;
        }
        if let Some(task) = browse_task {
            let _ = time::timeout(Duration::from_secs(1), task).await;
        }
        Ok(())
    }

    async fn poll_events(&self) -> SdkResult<Vec<P2pDiscoveryBackendEvent>> {
        Ok(std::mem::take(&mut *self.events.lock().await))
    }
}

async fn advertise_loop(
    config: NativeUdpP2pDiscoveryConfig,
    advertisement: P2pDiscoveryAdvertisement,
    mut shutdown_rx: broadcast::Receiver<()>,
) {
    let socket = match UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)).await
    {
        Ok(socket) => {
            tracing::info!(
                target_addr = %config.target_addr,
                "p2p discovery advertiser socket bound"
            );
            socket
        }
        Err(err) => {
            tracing::warn!("failed to bind p2p discovery advertiser socket: {err}");
            return;
        }
    };
    let packet = match encode_discovery_packet(&advertisement, config.max_packet_bytes) {
        Ok(packet) => packet,
        Err(err) => {
            tracing::warn!("failed to encode p2p discovery advertisement: {err}");
            return;
        }
    };
    let interval_ms = config.advertise_interval_ms.max(10);
    let mut ticker = time::interval(Duration::from_millis(interval_ms));
    loop {
        tokio::select! {
            _ = shutdown_rx.recv() => break,
            _ = ticker.tick() => {
                if let Err(err) = socket.send_to(&packet, config.target_addr).await {
                    tracing::warn!(
                        target_addr = %config.target_addr,
                        "failed to send p2p discovery packet: {err}"
                    );
                }
            }
        }
    }
}

async fn browse_loop(
    config: NativeUdpP2pDiscoveryConfig,
    local_advertisement: Option<P2pDiscoveryAdvertisement>,
    events: Arc<Mutex<Vec<P2pDiscoveryBackendEvent>>>,
    mut shutdown_rx: broadcast::Receiver<()>,
) {
    let socket = match UdpSocket::bind(config.bind_addr).await {
        Ok(socket) => {
            tracing::info!(
                bind_addr = %config.bind_addr,
                target_addr = %config.target_addr,
                "p2p discovery browser socket bound"
            );
            socket
        }
        Err(err) => {
            tracing::warn!(
                "failed to bind p2p discovery browser socket {}: {err}",
                config.bind_addr
            );
            return;
        }
    };
    join_multicast_if_needed(&socket, config.target_addr);
    let mut buf = vec![0u8; config.max_packet_bytes.saturating_add(1).max(1)];
    loop {
        tokio::select! {
            _ = shutdown_rx.recv() => break,
            received = socket.recv_from(&mut buf) => {
                let Ok((size, peer_addr)) = received else {
                    tracing::warn!("failed to receive p2p discovery packet");
                    continue;
                };
                let packet = &buf[..size];
                let Ok(advertisement) = decode_discovery_packet(packet, config.max_packet_bytes) else {
                    tracing::debug!(
                        peer_addr = %peer_addr,
                        size,
                        "ignored invalid p2p discovery packet"
                    );
                    continue;
                };
                if local_advertisement
                    .as_ref()
                    .map(|local| same_peer(local, &advertisement))
                    .unwrap_or(false)
                {
                    continue;
                }
                tracing::info!(
                    peer_addr = %peer_addr,
                    app_id = advertisement.app_id,
                    account_id = advertisement.account_id,
                    device_id = advertisement.device_id,
                    "received p2p discovery advertisement"
                );
                events.lock().await.push(P2pDiscoveryBackendEvent::AdvertisementReceived {
                    advertisement,
                    observed_at: now_ms(),
                });
            }
        }
    }
}

fn join_multicast_if_needed(socket: &UdpSocket, target_addr: SocketAddr) {
    let SocketAddr::V4(target_v4) = target_addr else {
        return;
    };
    if !target_v4.ip().is_multicast() {
        return;
    }
    let interfaces = candidate_ipv4_multicast_interfaces(target_addr);
    let joined = join_multicast_on_interfaces(socket, *target_v4.ip(), &interfaces);
    if joined == 0 {
        match socket.join_multicast_v4(*target_v4.ip(), Ipv4Addr::UNSPECIFIED) {
            Ok(()) => {
                tracing::info!(
                    group = %target_v4.ip(),
                    "joined p2p discovery multicast group on default interface"
                );
            }
            Err(err) => {
                tracing::warn!(
                    group = %target_v4.ip(),
                    "failed to join p2p discovery multicast group on default interface: {err}"
                );
            }
        }
    }
}

fn join_multicast_on_interfaces(
    socket: &UdpSocket,
    multicast_addr: Ipv4Addr,
    interfaces: &[Ipv4Addr],
) -> usize {
    let mut joined = 0usize;
    for interface_addr in interfaces {
        match socket.join_multicast_v4(multicast_addr, *interface_addr) {
            Ok(()) => {
                joined += 1;
                tracing::info!(
                    group = %multicast_addr,
                    interface_addr = %interface_addr,
                    "joined p2p discovery multicast group"
                );
            }
            Err(err) => {
                tracing::warn!(
                    group = %multicast_addr,
                    interface_addr = %interface_addr,
                    "failed to join p2p discovery multicast group: {err}"
                );
            }
        }
    }
    joined
}

fn candidate_ipv4_multicast_interfaces(target_addr: SocketAddr) -> Vec<Ipv4Addr> {
    let mut interfaces = route_selected_ipv4_interface(target_addr)
        .into_iter()
        .collect::<Vec<_>>();
    interfaces.retain(|addr| {
        !addr.is_unspecified()
            && !addr.is_loopback()
            && !addr.is_broadcast()
            && !addr.is_multicast()
            && !addr.is_link_local()
    });
    interfaces.sort_unstable();
    interfaces.dedup();
    interfaces
}

fn route_selected_ipv4_interface(target_addr: SocketAddr) -> Option<Ipv4Addr> {
    let socket =
        std::net::UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)).ok()?;
    socket.connect(target_addr).ok()?;
    let SocketAddr::V4(local_addr) = socket.local_addr().ok()? else {
        return None;
    };
    Some(*local_addr.ip())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multicast_config_reports_ipv4_multicast_target() {
        let config = NativeUdpP2pDiscoveryConfig::from_discovery_config(&P2pDiscoveryConfig {
            multicast_addr: "239.255.42.99:45455".to_string(),
            ..P2pDiscoveryConfig::default()
        })
        .expect("valid multicast config");

        assert!(config.uses_ipv4_multicast());
    }

    #[test]
    fn candidate_multicast_interfaces_exclude_invalid_addresses() {
        let interfaces = candidate_ipv4_multicast_interfaces(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(239, 255, 42, 99)),
            45455,
        ));

        assert!(interfaces.iter().all(|addr| {
            !addr.is_unspecified()
                && !addr.is_loopback()
                && !addr.is_broadcast()
                && !addr.is_multicast()
                && !addr.is_link_local()
        }));
    }
}

fn same_peer(left: &P2pDiscoveryAdvertisement, right: &P2pDiscoveryAdvertisement) -> bool {
    left.app_id == right.app_id
        && left.account_id == right.account_id
        && left.device_id == right.device_id
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or_default()
}
