//! Constructor ID Constants Module
//!
//! This module provides centralized constant definitions for all message constructor IDs
//! used throughout the protocol. By organizing these constants in a single location,
//! we eliminate hardcoded numeric values and improve code maintainability.
//!
//! # Organization
//!
//! Constants are organized by category:
//! (The retired ECDH handshake ids 0x20000001–0x20000005 are gone: the wire2 Noise XK handshake has its own
//! frame types and never uses `Message.constructor_id`.)
//! - `heartbeat`: Connection health check messages (Ping/Pong)
//! - `api`: RPC request/response messages
//! - `update`: Server-to-client update messages

/// Heartbeat message constructor IDs
///
/// These constants identify messages used for connection health monitoring.
/// The client sends Ping messages at regular intervals, and the server responds
/// with Pong messages to confirm the connection is alive.
pub mod heartbeat {
    /// Client sends periodic ping to check connection health
    pub const PING: i32 = 0x10000001;

    /// Server responds to ping with matching ping_id
    pub const PONG: i32 = 0x10000002;
}

/// API message constructor IDs
///
/// These constants identify RPC (Remote Procedure Call) messages used for
/// client-server communication after authentication.
pub mod api {
    /// Client sends RPC request to server
    pub const API_REQUEST: i32 = 0x30000001;

    /// Server sends RPC response to client
    pub const API_RESPONSE: i32 = 0x30000002;
}

/// Update message constructor IDs
///
/// These constants identify server-to-client push notification messages.
/// Updates are sent to notify clients of new messages, status changes, etc.
pub mod update {
    /// Server sends list of updates to client
    pub const UPDATE_LIST: i32 = 0x40000001;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_heartbeat_constants_are_unique() {
        assert_ne!(
            heartbeat::PING,
            heartbeat::PONG,
            "Ping and Pong should have different IDs"
        );
    }

    #[test]
    fn test_api_constants_are_unique() {
        assert_ne!(
            api::API_REQUEST,
            api::API_RESPONSE,
            "API request and response should have different IDs"
        );
    }

    #[test]
    fn test_constants_match_expected_values() {
        // Verify heartbeat constants
        assert_eq!(heartbeat::PING, 0x10000001);
        assert_eq!(heartbeat::PONG, 0x10000002);

        // Verify API constants
        assert_eq!(api::API_REQUEST, 0x30000001);
        assert_eq!(api::API_RESPONSE, 0x30000002);

        // Verify update constants
        assert_eq!(update::UPDATE_LIST, 0x40000001);
    }

    #[test]
    fn test_no_overlap_between_categories() {
        // Ensure different categories use different ID ranges
        let heartbeat_ids = vec![heartbeat::PING, heartbeat::PONG];
        let api_ids = vec![api::API_REQUEST, api::API_RESPONSE];
        let update_ids = vec![update::UPDATE_LIST];

        // Check no overlap between categories
        for heartbeat_id in &heartbeat_ids {
            assert!(!api_ids.contains(heartbeat_id));
            assert!(!update_ids.contains(heartbeat_id));
        }

        for api_id in &api_ids {
            assert!(!update_ids.contains(api_id));
        }
    }
}
