//! Shared identity for IM cluster routing, connection metadata and worker leases.

use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Uses an explicit deployment label when present, or derives a node number from its Pod UID.
pub fn configured_cluster_node_label() -> Option<String> {
    let explicit = std::env::var("UPDATES_CLUSTER_NODE_ID").ok();
    explicit
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            let uid = std::env::var("MP_IM_POD_UID").ok()?.parse::<Uuid>().ok()?;
            Some(node_number(uid).to_string())
        })
}

/// Produces a positive stable number that remains exact in JSON clients.
fn node_number(uid: Uuid) -> u64 {
    const JSON_INTEGER_MASK: u64 = (1 << 53) - 1;
    let mut hash = Sha256::new();
    hash.update(b"mp-im:cluster-node:v1\0");
    hash.update(uid.as_bytes());
    let digest = hash.finalize();
    let prefix = u64::from_be_bytes(digest[..8].try_into().expect("SHA-256 has 32 bytes"));
    (prefix & JSON_INTEGER_MASK).max(1)
}
