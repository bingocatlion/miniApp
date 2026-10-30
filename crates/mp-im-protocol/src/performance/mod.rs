//! Performance Optimization Module
//!
//! This module provides performance profiling, benchmarking, and optimization
//! tools for the MessageClient and MessageServer library.
//!
//! # Task 34: Performance Optimization
//! - Profile handshake latency
//! - Profile encryption/decryption throughput
//! - Optimize registry lookups
//! - Optimize broadcast performance
//! - Measure memory usage per device

pub mod benchmarks;
pub mod metrics;
pub mod optimizations;
pub mod profiler;

// Re-export based on platform
#[cfg(not(target_arch = "wasm32"))]
pub use benchmarks::benchmarks_impl::{
    BenchmarkConnection, EncryptionBenchmarkResult, HandshakeBenchmarkResult,
    MemoryBenchmarkResult, PerformanceBenchmarks, RegistryBenchmarkResult,
};

#[cfg(target_arch = "wasm32")]
pub use benchmarks::benchmarks_impl::PerformanceBenchmarks;

pub use metrics::{global_metrics, ErrorType, MetricsSnapshot, PerformanceMetrics};
pub use profiler::{global_profiler, PerformanceProfiler};

#[cfg(all(not(target_arch = "wasm32"), feature = "server"))]
pub use optimizations::optimizations_impl::{
    BroadcastBenchmarkResult, CacheStats, MemoryPool, OptimizedBroadcaster, OptimizedOnlineRegistry,
};

#[cfg(target_arch = "wasm32")]
pub use optimizations::optimizations_impl::{BroadcastBenchmarkResult, CacheStats, MemoryPool};
