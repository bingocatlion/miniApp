//! Property Test for Task 23.1: Ping-Pong Echo Property (wire2)
//!
//! **Feature: message-client-server, Property 9: Ping-Pong Echo Property**
//! **Validates: Requirements 3.1, 10.4**
//!
//! For any PING record (any ping_id / sent_at_us), the server session answers with exactly one PONG record that
//! echoes both fields, without surfacing the PING to the application. Replaces the plaintext MCAV Ping/Pong
//! container property.

#[cfg(feature = "server")]
mod support;

#[cfg(feature = "server")]
mod tests {
    use super::support;
    use mp_im_protocol::wire2::{Fields, WireMessage};
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        #[test]
        fn prop_ping_pong_echo(
            ping_id in any::<u64>(),
            sent_at_us in any::<i64>(),
            device_key in prop::array::uniform32(any::<u8>()),
        ) {
            let (client, server, _) = support::session_pair(device_key);
            let ping = WireMessage::new(Fields::Ping { ping_id, sent_at_us }, Vec::new());
            let frames = client.seal(&ping).unwrap();
            prop_assert_eq!(frames.len(), 1);
            let opened = server.open(&frames[0]).unwrap();
            prop_assert!(opened.messages.is_empty(), "PING is answered by the session");
            prop_assert_eq!(opened.outbound.len(), 1);
            let back = client.open(&opened.outbound[0]).unwrap();
            prop_assert_eq!(back.messages, vec![WireMessage::new(Fields::Pong { ping_id, sent_at_us }, Vec::new())]);
        }
    }
}
