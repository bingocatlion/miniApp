//! Stable device bucketing for staged releases.

use uuid::Uuid;
use xxhash_rust::xxh64::xxh64;

use crate::ReleaseSlot;

/// Calculate the stable rollout bucket for a device and miniapp.
pub fn bucket(device_hash: &[u8; 32], miniapp_id: Uuid) -> u8 {
    let mut input = [0; 48];
    input[..32].copy_from_slice(device_hash);
    input[32..].copy_from_slice(miniapp_id.as_bytes());
    (xxh64(&input, 0) % 100) as u8
}

/// Select the candidate when its ratio covers the bucket, or fall back to stable.
pub fn select_slot<'a>(
    stable: Option<&'a ReleaseSlot>,
    candidate: Option<&'a ReleaseSlot>,
    bucket: u8,
) -> Option<&'a ReleaseSlot> {
    candidate
        .filter(|slot| i32::from(bucket) < slot.ratio)
        .or(stable)
}
