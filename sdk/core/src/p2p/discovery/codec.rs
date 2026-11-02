use crate::errors::{Result, SdkError};
use im_protocol::protocol::P2pDiscoveryAdvertisement;
use prost::Message;

/// Prefix that identifies Mp P2P LAN discovery UDP packets.
pub const DISCOVERY_PACKET_MAGIC: &[u8] = b"mp-p2p-discovery-v1";

/// Encode one advertisement into a bounded LAN discovery packet.
pub fn encode_discovery_packet(
    advertisement: &P2pDiscoveryAdvertisement,
    max_packet_bytes: usize,
) -> Result<Vec<u8>> {
    let mut packet = Vec::with_capacity(DISCOVERY_PACKET_MAGIC.len() + advertisement.encoded_len());
    packet.extend_from_slice(DISCOVERY_PACKET_MAGIC);
    advertisement.encode(&mut packet).map_err(|err| {
        SdkError::Serialization(format!("failed to encode p2p discovery packet: {err}"))
    })?;
    if packet.len() > max_packet_bytes {
        return Err(SdkError::InvalidInput(format!(
            "p2p discovery packet exceeds max size: {} > {}",
            packet.len(),
            max_packet_bytes
        )));
    }
    Ok(packet)
}

/// Decode and validate one LAN discovery packet.
pub fn decode_discovery_packet(
    packet: &[u8],
    max_packet_bytes: usize,
) -> Result<P2pDiscoveryAdvertisement> {
    if packet.len() > max_packet_bytes {
        return Err(SdkError::InvalidInput(format!(
            "p2p discovery packet exceeds max size: {} > {}",
            packet.len(),
            max_packet_bytes
        )));
    }
    if !packet.starts_with(DISCOVERY_PACKET_MAGIC) {
        return Err(SdkError::InvalidInput(
            "p2p discovery packet magic mismatch".to_string(),
        ));
    }
    let advertisement = P2pDiscoveryAdvertisement::decode(&packet[DISCOVERY_PACKET_MAGIC.len()..])
        .map_err(|err| {
            SdkError::Parse(format!(
                "failed to decode p2p discovery advertisement: {err}"
            ))
        })?;
    if advertisement.app_id == 0
        || advertisement.account_id == 0
        || advertisement.device_id == 0
        || advertisement.endpoint_id.is_empty()
        || advertisement.endpoint.is_none()
    {
        return Err(SdkError::Parse(
            "p2p discovery advertisement is missing required identity fields".to_string(),
        ));
    }
    Ok(advertisement)
}
