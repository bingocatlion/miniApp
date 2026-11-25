//! Platform-Specific Conditional Compilation Demo
//!
//! This example demonstrates the platform-specific conditional compilation
//! features added to the message-client-server library.
//!
//! Features demonstrated:
//! - Platform detection and information
//! - Platform-specific type aliases
//! - Platform-specific initialization
//! - Platform-specific functionality checks

use mp_im_protocol::{
    get_platform_info, get_recommended_connection_type, initialize_platform, supports_server,
    supports_tcp, PlatformType,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    run_demo().await
}

/// Demonstrates the platform capabilities on the caller's async runtime.
async fn run_demo() -> Result<(), Box<dyn std::error::Error>> {
    println!("🚀 Platform-Specific Conditional Compilation Demo");
    println!("═══════════════════════════════════════════════════");

    // Initialize platform-specific functionality
    initialize_platform().await?;

    // Get platform information
    let platform_info = get_platform_info();
    println!("\n📋 Platform Information:");
    println!("   Platform Type: {:?}", platform_info.platform_type);
    println!("   Supports TCP: {}", platform_info.supports_tcp);
    println!(
        "   Supports WebSocket: {}",
        platform_info.supports_websocket
    );
    println!("   Supports Server: {}", platform_info.supports_server);
    println!("   Default Storage: {}", platform_info.default_storage);

    // Show recommended connection type
    let recommended_conn = get_recommended_connection_type();
    println!("\n🔗 Recommended Connection Type: {}", recommended_conn);

    // Demonstrate platform-specific constants
    println!("\n🔧 Platform Capabilities:");
    println!("   Server functionality: {}", supports_server());
    println!("   TCP connections: {}", supports_tcp());

    // Show platform-specific type aliases
    println!("\n📦 Platform-Specific Type Aliases:");

    #[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
    {
        println!("   DefaultClientStorage: IndexedDbClientStorage (WASM)");
    }

    #[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
    {
        println!("   DefaultClientStorage: RedbClientStorage (Native)");
    }

    #[cfg(target_arch = "wasm32")]
    {
        println!("   DefaultConnection: Connection trait (WebSocket recommended)");
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        println!("   DefaultConnection: Connection trait (TCP recommended)");
    }

    // Platform-specific code paths
    println!("\n⚙️  Platform-Specific Code Paths:");

    #[cfg(target_arch = "wasm32")]
    {
        println!("   ✅ WASM platform detected");
        println!("   • WebSocket connections available");
        println!("   • IndexedDB storage available");
        println!("   • Server functionality NOT available");
        println!("   • Browser-based environment");

        // WASM-specific functionality demo
        demo_wasm_features().await?;
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        println!("   ✅ Native platform detected");
        println!("   • TCP connections available");
        println!("   • WebSocket connections available");
        println!("   • Redb storage available");
        println!("   • Server functionality available");
        println!("   • Full desktop/server environment");

        // Native-specific functionality demo
        demo_native_features().await?;
    }

    // Generate some platform-specific random data
    let random_data = mp_im_protocol::platform::generate_platform_random(16);
    println!("\n🎲 Platform Random Data (16 bytes): {:?}", random_data);

    // Get platform timestamp
    let timestamp = mp_im_protocol::platform::get_platform_timestamp();
    println!("⏰ Platform Timestamp: {}", timestamp);

    // Test platform sleep
    println!("\n💤 Testing platform sleep (100ms)...");
    let start = std::time::Instant::now();
    mp_im_protocol::platform::platform_sleep(100).await;
    let elapsed = start.elapsed();
    println!("   Slept for: {:?}", elapsed);

    println!("\n✅ Platform demo completed successfully!");
    println!("   This demonstrates that conditional compilation is working correctly");
    println!("   and the library can adapt to different target platforms.");

    Ok(())
}

/// WASM-specific functionality demonstration
#[cfg(target_arch = "wasm32")]
async fn demo_wasm_features() -> Result<(), Box<dyn std::error::Error>> {
    println!("\n🌐 WASM-Specific Features:");
    println!("   • Running in browser environment");
    println!("   • Limited to client-side functionality");
    println!("   • Uses WebSocket for network communication");
    println!("   • Uses IndexedDB for persistent storage");

    // In a real WASM environment, you might:
    // - Initialize IndexedDB storage
    // - Set up WebSocket connections
    // - Handle browser-specific APIs

    println!("   ⚠️  Note: Server creation would fail on WASM");

    Ok(())
}

/// Native-specific functionality demonstration
#[cfg(not(target_arch = "wasm32"))]
async fn demo_native_features() -> Result<(), Box<dyn std::error::Error>> {
    println!("\n🖥️  Native-Specific Features:");
    println!("   • Running in native environment");
    println!("   • Full client and server functionality available");
    println!("   • Can use TCP and WebSocket connections");
    println!("   • Uses Redb for persistent storage");
    println!("   • Can access file system and network directly");

    // Demonstrate that we can create server components on native
    use mp_im_protocol::server::{InMemoryServerStorage, MessageServer, ServerConfig};
    use std::sync::Arc;

    let storage = Arc::new(InMemoryServerStorage::new());
    let config = ServerConfig::default();
    let mut server = MessageServer::new(storage, config);

    // Initialize platform-specific server functionality
    match server.initialize_platform().await {
        Ok(()) => println!("   ✅ Server platform initialization successful"),
        Err(e) => println!("   ❌ Server platform initialization failed: {}", e),
    }

    println!("   ✅ MessageServer created successfully (Native only)");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_platform_demo() {
        // Test that the demo runs without panicking
        let result = run_demo().await;
        assert!(result.is_ok(), "Platform demo should run successfully");
    }

    #[test]
    fn test_platform_detection() {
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
    fn test_recommended_connection() {
        let conn_type = get_recommended_connection_type();

        #[cfg(target_arch = "wasm32")]
        assert_eq!(conn_type, "WebSocket");

        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(conn_type, "TCP");
    }

    #[tokio::test]
    async fn test_platform_initialization() {
        let result = initialize_platform().await;
        assert!(result.is_ok(), "Platform initialization should succeed");
    }
}
