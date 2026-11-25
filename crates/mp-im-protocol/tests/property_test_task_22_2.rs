//! Property Test for Task 22.2: Device identity binding (wire2)
//!
//! **Feature: message-client-server, Property 11: Device Record Persistence Round-Trip**
//! **Validates: Requirements 3.3**
//!
//! wire2 binds the device identity to the device Noise static key proven in msg3: the device id is a stable
//! function of that key (same key → same id on every connection; different keys → different ids), both ends
//! compute the same value, and no traffic key is persisted. Replaces the retired property that stored the
//! ECDH-derived symmetric key in the device record after the handshake.

#[cfg(feature = "server")]
mod support;

#[cfg(feature = "server")]
mod tests {
    use super::support;
    use mp_im_protocol::wire2::device_id_for_static_key;
    use mp_im_protocol::wire2::keys::x25519_public;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn prop_device_record_persistence(
            key_a in prop::array::uniform32(any::<u8>()),
            key_b in prop::array::uniform32(any::<u8>()),
        ) {
            let (client_a, server_a, id_a) = support::session_pair(key_a);
            let (_, _, id_a_again) = support::session_pair(key_a);
            prop_assert!(id_a > 0);
            prop_assert_eq!(id_a, id_a_again, "same device key → same device id on every connection");
            prop_assert_eq!(id_a, device_id_for_static_key(&x25519_public(&key_a)), "client computes the same id");
            prop_assert_eq!(server_a.session.lock().remote_static(), Some(x25519_public(&key_a)));
            let (ha, hb) = (client_a.session.lock().handshake_hash().to_vec(), server_a.session.lock().handshake_hash().to_vec());
            prop_assert_eq!(ha, hb);
            if x25519_public(&key_a) != x25519_public(&key_b) {
                let (_, _, id_b) = support::session_pair(key_b);
                prop_assert_ne!(id_a, id_b);
            }
        }
    }
}
