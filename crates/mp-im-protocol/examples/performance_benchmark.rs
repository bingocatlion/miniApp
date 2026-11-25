//! Performance Benchmark Example
//!
//! Comprehensive performance benchmarking for the MessageClient and MessageServer library.
//! This example demonstrates how to measure and optimize performance for:
//! - Handshake latency
//! - Encryption/decryption throughput
//! - Registry lookup performance
//! - Broadcast performance
//! - Memory usage per device

use mp_im_protocol::error::ProtocolResult;
use mp_im_protocol::performance::benchmarks::benchmarks_impl::BroadcastBenchmarkResult;
use mp_im_protocol::performance::{global_metrics, global_profiler, PerformanceBenchmarks};
use std::time::Duration;
use tokio;

#[tokio::main]
async fn main() -> ProtocolResult<()> {
    // Initialize logging
    tracing_subscriber::fmt::init();

    println!("🚀 MessageClient/MessageServer Performance Benchmark");
    println!("===================================================");
    println!();

    // Run comprehensive benchmarks
    run_performance_benchmarks().await?;

    // Demonstrate profiler usage
    demonstrate_profiler().await?;

    // Show metrics collection
    demonstrate_metrics().await?;

    println!("\n✅ Performance benchmark completed successfully!");
    Ok(())
}

async fn run_performance_benchmarks() -> ProtocolResult<()> {
    println!("📊 Running Performance Benchmarks...");
    println!("------------------------------------");

    // Run the comprehensive benchmark suite
    PerformanceBenchmarks::run_comprehensive_benchmarks().await?;

    println!("\n📈 Individual Benchmark Details:");
    println!("--------------------------------");

    // Detailed handshake benchmark
    println!("\n🤝 Handshake Latency Benchmark:");
    let handshake_result = PerformanceBenchmarks::benchmark_handshake_latency(1000).await?;
    print_handshake_results(&handshake_result);

    // Detailed encryption benchmark
    println!("\n🔐 Encryption Throughput Benchmark:");
    let message_sizes = vec![64, 256, 1024, 4096, 16384, 65536];
    let encryption_result =
        PerformanceBenchmarks::benchmark_encryption_throughput(500, message_sizes).await?;
    print_encryption_results(&encryption_result);

    // Detailed registry benchmark
    println!("\n📚 Registry Performance Benchmark:");
    let registry_result = PerformanceBenchmarks::benchmark_registry_lookups(50000, 5000, 1000000);
    print_registry_results(&registry_result);

    // Detailed broadcast benchmark
    println!("\n📢 Broadcast Performance Benchmark:");
    let broadcast_result =
        PerformanceBenchmarks::benchmark_broadcast_performance(1000, 2048).await?;
    print_broadcast_results(&broadcast_result);

    // Detailed memory benchmark
    println!("\n💾 Memory Usage Benchmark:");
    let memory_result = PerformanceBenchmarks::benchmark_memory_usage(10000);
    print_memory_results(&memory_result);

    Ok(())
}

async fn demonstrate_profiler() -> ProtocolResult<()> {
    println!("\n🔍 Profiler Demonstration:");
    println!("-------------------------");

    let profiler = global_profiler();

    // Simulate some operations with profiling
    {
        let _timer = profiler.start_timing("simulated_handshake");
        tokio::time::sleep(Duration::from_millis(75)).await;
    }

    {
        let _timer = profiler.start_timing("simulated_encryption");
        tokio::time::sleep(Duration::from_micros(50)).await;
    }

    {
        let _timer = profiler.start_timing("simulated_registry_lookup");
        tokio::time::sleep(Duration::from_nanos(800)).await;
    }

    // Repeat operations to get averages
    for _ in 0..10 {
        let _timer = profiler.start_timing("simulated_encryption");
        tokio::time::sleep(Duration::from_micros(45 + rand::random::<u64>() % 20)).await;
    }

    // Generate and display profiler report
    let report = profiler.generate_report();
    println!("{}", report);

    // Check performance targets
    let summary = profiler.get_performance_summary();
    let targets = summary.check_targets();

    println!("Performance Target Results:");
    println!(
        "  Handshake Target (<100ms): {}",
        if targets.handshake_target_met {
            "✅ PASS"
        } else {
            "❌ FAIL"
        }
    );
    println!(
        "  Encryption Target (>10k msg/s): {}",
        if targets.encryption_target_met {
            "✅ PASS"
        } else {
            "❌ FAIL"
        }
    );
    println!(
        "  Registry Target (<1μs): {}",
        if targets.registry_target_met {
            "✅ PASS"
        } else {
            "❌ FAIL"
        }
    );
    println!(
        "  Broadcast Target (<100μs/device): {}",
        if targets.broadcast_target_met {
            "✅ PASS"
        } else {
            "❌ FAIL"
        }
    );
    println!(
        "  Overall: {}/{} targets met",
        targets.targets_met_count(),
        4
    );

    Ok(())
}

async fn demonstrate_metrics() -> ProtocolResult<()> {
    println!("\n📊 Metrics Collection Demonstration:");
    println!("-----------------------------------");

    let metrics = global_metrics();

    // Simulate various operations
    metrics.record_handshake_success(Duration::from_millis(45));
    metrics.record_handshake_success(Duration::from_millis(55));
    metrics.record_handshake_failure();

    metrics.record_encryption(1024, Duration::from_micros(75));
    metrics.record_decryption(1024, Duration::from_micros(45));

    metrics.record_registry_lookup(Duration::from_nanos(650));
    metrics.record_registry_lookup(Duration::from_nanos(720));

    metrics.record_broadcast(100, Duration::from_millis(8));

    metrics.update_device_count(150);
    metrics.update_user_count(75);

    metrics.record_connection_established();
    metrics.record_connection_established();
    metrics.record_connection_closed();

    // Take a snapshot and display results
    let snapshot = metrics.snapshot();
    print_metrics_snapshot(&snapshot);

    Ok(())
}

fn print_handshake_results(result: &mp_im_protocol::performance::HandshakeBenchmarkResult) {
    println!("  Iterations: {}", result.iterations);
    println!("  Total Duration: {:?}", result.total_duration);
    println!("  Average Latency: {:?}", result.average_latency);
    println!("  Min Latency: {:?}", result.min_latency);
    println!("  Max Latency: {:?}", result.max_latency);
    println!("  P95 Latency: {:?}", result.p95_latency);
    println!("  P99 Latency: {:?}", result.p99_latency);

    let target_met = result.average_latency < Duration::from_millis(100);
    println!(
        "  Target (<100ms): {} {}",
        if target_met { "✅ PASS" } else { "❌ FAIL" },
        if !target_met {
            format!("(actual: {:?})", result.average_latency)
        } else {
            String::new()
        }
    );
}

fn print_encryption_results(result: &mp_im_protocol::performance::EncryptionBenchmarkResult) {
    println!("  Iterations: {}", result.iterations);
    println!("  Total Bytes: {} MB", result.total_bytes / 1_000_000);
    println!("  Total Duration: {:?}", result.total_duration);
    println!("  Overall Throughput: {:.2} Mbps", result.throughput_mbps);
    println!(
        "  Encrypt Throughput: {:.2} Mbps",
        result.encrypt_throughput_mbps
    );
    println!(
        "  Decrypt Throughput: {:.2} Mbps",
        result.decrypt_throughput_mbps
    );
    println!("  Avg Latency/KB: {:?}", result.average_latency_per_kb);

    // Calculate messages per second (assuming 1KB average message)
    let messages_per_second = result.throughput_mbps * 1_000_000.0 / 8.0 / 1024.0;
    let target_met = messages_per_second > 10_000.0;
    println!("  Messages/sec (1KB): {:.0}", messages_per_second);
    println!(
        "  Target (>10k msg/s): {} {}",
        if target_met { "✅ PASS" } else { "❌ FAIL" },
        if !target_met {
            format!("(actual: {:.0} msg/s)", messages_per_second)
        } else {
            String::new()
        }
    );
}

fn print_registry_results(result: &mp_im_protocol::performance::RegistryBenchmarkResult) {
    println!("  Device Count: {}", result.device_count);
    println!("  User Count: {}", result.user_count);
    println!("  Lookup Iterations: {}", result.lookup_iterations);
    println!("  Total Duration: {:?}", result.total_duration);
    println!("  Average Lookup Time: {:?}", result.average_lookup_time);
    println!("  Lookups/Second: {:.0}", result.lookups_per_second);
    println!("  Device Lookup Time: {:?}", result.device_lookup_time);
    println!("  User Lookup Time: {:?}", result.user_lookup_time);

    let target_met = result.average_lookup_time < Duration::from_micros(1);
    println!(
        "  Target (<1μs): {} {}",
        if target_met { "✅ PASS" } else { "❌ FAIL" },
        if !target_met {
            format!("(actual: {:?})", result.average_lookup_time)
        } else {
            String::new()
        }
    );
}

fn print_broadcast_results(result: &BroadcastBenchmarkResult) {
    println!("  Device Count: {}", result.device_count);
    println!("  Message Size: {} bytes", result.message_size);
    println!("  Total Duration: {:?}", result.total_duration);
    println!("  Devices/Second: {:.0}", result.devices_per_second);
    println!("  Throughput: {:.2} Mbps", result.throughput_mbps);
    println!("  Avg Device Latency: {:?}", result.average_device_latency);

    let target_met = result.total_duration < Duration::from_millis(10);
    println!(
        "  Target (<10ms for 100 devices): {} {}",
        if target_met { "✅ PASS" } else { "❌ FAIL" },
        if !target_met {
            format!("(actual: {:?})", result.total_duration)
        } else {
            String::new()
        }
    );
}

fn print_memory_results(result: &mp_im_protocol::performance::MemoryBenchmarkResult) {
    println!("  Device Count: {}", result.device_count);
    println!(
        "  Memory/Device: {} bytes ({:.1} KB)",
        result.memory_per_device_bytes,
        result.memory_per_device_bytes as f64 / 1024.0
    );
    println!(
        "  Total Memory: {} KB ({:.1} MB)",
        result.total_memory_bytes / 1024,
        result.total_memory_bytes as f64 / 1_048_576.0
    );
    println!(
        "  Registry Memory: {} KB",
        result.registry_memory_bytes / 1024
    );
    println!(
        "  Connection Memory: {} KB",
        result.connection_memory_bytes / 1024
    );
    println!(
        "  Encryption Memory: {} KB",
        result.encryption_memory_bytes / 1024
    );

    let target_met = result.memory_per_device_bytes < 10 * 1024; // 10KB
    println!(
        "  Target (<10KB/device): {} {}",
        if target_met { "✅ PASS" } else { "❌ FAIL" },
        if !target_met {
            format!("(actual: {} bytes)", result.memory_per_device_bytes)
        } else {
            String::new()
        }
    );
}

fn print_metrics_snapshot(snapshot: &mp_im_protocol::performance::MetricsSnapshot) {
    println!("  Uptime: {:?}", snapshot.uptime);
    println!(
        "  Handshakes: {} (success rate: {:.1}%)",
        snapshot.handshake_count,
        snapshot.handshake_success_rate * 100.0
    );
    println!(
        "  Avg Handshake Latency: {:?}",
        snapshot.average_handshake_latency
    );
    println!("  Encryptions: {}", snapshot.encryption_count);
    println!("  Decryptions: {}", snapshot.decryption_count);
    println!(
        "  Encryption Throughput: {:.2} Mbps",
        snapshot.encryption_throughput_mbps
    );
    println!(
        "  Decryption Throughput: {:.2} Mbps",
        snapshot.decryption_throughput_mbps
    );
    println!("  Registry Lookups: {}", snapshot.registry_lookup_count);
    println!(
        "  Avg Registry Lookup: {:?}",
        snapshot.average_registry_lookup_time
    );
    println!(
        "  Broadcasts: {} (devices reached: {})",
        snapshot.broadcast_count, snapshot.total_devices_reached
    );
    println!(
        "  Avg Broadcast Latency: {:?}",
        snapshot.average_broadcast_latency
    );
    println!(
        "  Current Devices: {} (peak: {})",
        snapshot.current_device_count, snapshot.peak_device_count
    );
    println!(
        "  Current Users: {} (peak: {})",
        snapshot.current_user_count, snapshot.peak_user_count
    );
    println!("  Active Connections: {}", snapshot.active_connections);
    println!(
        "  Total Errors: {} (rate: {:.2}%)",
        snapshot.total_errors,
        snapshot.error_rate * 100.0
    );
}
