//! wire2 server key management (wire2-spec §4.3): key_id, signed key-set, rotation with overlap, revocation.
//!
//! Replaces the retired device symmetric-key cache example.
//!
//! Run: `cargo run -p im-protocol --features server --example server_key_manager`

use mp_im_protocol::server::ServerKeyManager;
use mp_im_protocol::wire2::channel::now_us;
use mp_im_protocol::wire2::keys::{
    KeyState, ServerKeySet, ServerStaticKey, DAY_US, OVERLAP_DAYS, ROTATION_PERIOD_DAYS,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let now = now_us();
    let manager = ServerKeyManager::new(ServerKeySet::single_active([1u8; 32], now - 1));
    let first = manager.pinned_key().expect("active key");
    println!("active key_id {}", hex::encode(first.key_id));

    // the offline wire root signs the key-set that SDKs fetch via bootstrap and pin
    let root = ed25519_dalek::SigningKey::from_bytes(&[42u8; 32]);
    let doc = manager.signed_key_set(1, &root);
    println!("signed key-set: {}", serde_json::to_string_pretty(&doc)?);
    assert_eq!(doc.select_active(&root.verifying_key(), now)?, first);

    // publish the next key ≥ 30 days ahead, then promote it; the old key stays accepted for the overlap
    let activate_at = now + OVERLAP_DAYS * DAY_US;
    manager.update_key_set(|set| {
        set.publish_next(ServerStaticKey::generate(
            KeyState::Next,
            activate_at,
            activate_at + ROTATION_PERIOD_DAYS * DAY_US,
        ))
    })?;
    let promoted = manager.update_key_set(|set| set.promote_next(activate_at));
    println!(
        "promoted {promoted} key(s); old key still accepted: {}",
        manager
            .key_set()
            .lookup_for_handshake(&first.key_id, activate_at)
            .is_ok()
    );

    // emergency revocation is immediate
    manager.update_key_set(|set| set.revoke(&first.key_id));
    println!(
        "revoked key accepted: {}",
        manager
            .key_set()
            .lookup_for_handshake(&first.key_id, activate_at)
            .is_ok()
    );
    Ok(())
}
