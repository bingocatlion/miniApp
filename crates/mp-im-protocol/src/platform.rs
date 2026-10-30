//! Platform-specific utilities and helpers
//!
//! This module provides platform-specific functionality that varies between
//! WASM and Native environments. It demonstrates conditional compilation
//! patterns for the message client-server library.

use crate::error::ProtocolResult;

/// Platform information structure
#[derive(Debug, Clone)]
pub struct PlatformInfo {
    pub platform_type: PlatformType,
    pub supports_tcp: bool,
    pub supports_websocket: bool,
    pub supports_server: bool,
    pub default_storage: &'static str,
}

/// Platform type enumeration
#[derive(Debug, Clone, PartialEq)]
pub enum PlatformType {
    Wasm,
    Native,
}

/// Get current platform information
pub fn get_platform_info() -> PlatformInfo {
    #[cfg(target_arch = "wasm32")]
    {
        PlatformInfo {
            platform_type: PlatformType::Wasm,
            supports_tcp: false,
            supports_websocket: true,
            supports_server: false,
            default_storage: "IndexedDB",
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        PlatformInfo {
            platform_type: PlatformType::Native,
            supports_tcp: true,
            supports_websocket: true,
            supports_server: true,
            default_storage: "Redb",
        }
    }
}

/// Platform-specific initialization
pub async fn initialize_platform() -> ProtocolResult<()> {
    #[cfg(target_arch = "wasm32")]
    {
        // WASM-specific initialization
        // Note: Logging is typically handled by the browser console
        // We could add wasm-logger if needed, but for now just use tracing
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        // Native-specific initialization
        // Initialize tracing subscriber if not already initialized
        let _ = tracing_subscriber::fmt::try_init();
        Ok(())
    }
}

/// Get recommended connection type for the platform
pub fn get_recommended_connection_type() -> &'static str {
    #[cfg(target_arch = "wasm32")]
    {
        "WebSocket"
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        "TCP"
    }
}

/// Platform-specific random number generation
pub fn generate_platform_random(size: usize) -> Vec<u8> {
    #[cfg(target_arch = "wasm32")]
    {
        // For WASM, use the standard rand crate which has WASM support
        use rand::RngCore;
        let mut rng = rand::thread_rng();
        let mut bytes = vec![0u8; size];
        rng.fill_bytes(&mut bytes);
        bytes
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        use rand::RngCore;
        let mut rng = rand::thread_rng();
        let mut bytes = vec![0u8; size];
        rng.fill_bytes(&mut bytes);
        bytes
    }
}

/// Platform-specific timestamp generation
pub fn get_platform_timestamp() -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        // For WASM, use standard library time
        crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    }
}

/// Check if current platform supports server functionality
pub const fn supports_server() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        true
    }
}

/// Check if current platform supports TCP connections
pub const fn supports_tcp() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        true
    }
}

/// Platform-specific sleep function
pub async fn platform_sleep(duration_ms: u64) {
    #[cfg(target_arch = "wasm32")]
    {
        use crate::time::Duration;
        gloo_timers::future::sleep(Duration::from_millis(duration_ms)).await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        tokio::time::sleep(crate::time::Duration::from_millis(duration_ms)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_platform_info() {
        let info = get_platform_info();

        #[cfg(target_arch = "wasm32")]
        {
            assert_eq!(info.platform_type, PlatformType::Wasm);
            assert!(!info.supports_tcp);
            assert!(info.supports_websocket);
            assert!(!info.supports_server);
            assert_eq!(info.default_storage, "IndexedDB");
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            assert_eq!(info.platform_type, PlatformType::Native);
            assert!(info.supports_tcp);
            assert!(info.supports_websocket);
            assert!(info.supports_server);
            assert_eq!(info.default_storage, "Redb");
        }
    }

    #[test]
    fn test_recommended_connection_type() {
        let conn_type = get_recommended_connection_type();

        #[cfg(target_arch = "wasm32")]
        assert_eq!(conn_type, "WebSocket");

        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(conn_type, "TCP");
    }

    #[test]
    fn test_platform_constants() {
        #[cfg(target_arch = "wasm32")]
        {
            assert!(!supports_server());
            assert!(!supports_tcp());
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            assert!(supports_server());
            assert!(supports_tcp());
        }
    }

    #[test]
    fn test_generate_platform_random() {
        let random_bytes = generate_platform_random(32);
        assert_eq!(random_bytes.len(), 32);

        // Basic sanity check - not all bytes should be the same
        let first_byte = random_bytes[0];
        let all_same = random_bytes.iter().all(|&b| b == first_byte);
        assert!(!all_same, "Random bytes should not all be the same");
    }

    #[test]
    fn test_get_platform_timestamp() {
        let timestamp = get_platform_timestamp();
        assert!(timestamp > 0, "Timestamp should be positive");

        // Should be a reasonable timestamp (after 2020)
        assert!(
            timestamp > 1_577_836_800_000,
            "Timestamp should be after 2020"
        );
    }

    #[tokio::test]
    async fn test_platform_sleep() {
        let start = crate::time::Instant::now();
        platform_sleep(10).await;
        let elapsed = start.elapsed();

        // Should sleep for at least 10ms (with some tolerance for timing)
        assert!(elapsed.as_millis() >= 8, "Should sleep for at least 8ms");
    }

    #[tokio::test]
    async fn test_initialize_platform() {
        // Should not panic or return error
        let result = initialize_platform().await;
        assert!(result.is_ok());
    }
}
