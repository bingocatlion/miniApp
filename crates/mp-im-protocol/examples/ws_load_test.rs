//! WebSocket load test client for backend `/ws` endpoint.
//!
//! Environment variables:
//! - WS_URL (default: ws://127.0.0.1:8080/ws)
//! - WS_CONNECTIONS (default: 100)
//! - WS_RAMP_DELAY_MS (default: 5)
//! - WS_DURATION_SECS (default: 30)
//! - WS_PING_INTERVAL_SECS (default: 10, set 0 to disable pings)
//! - WS_CONNECT_TIMEOUT_SECS (default: 5)
//! - WS_READ_TIMEOUT_SECS (default: 30)
//! - WS_REPORT_PATH (optional: write JSON summary to file)
//!
//! Usage:
//!   WS_CONNECTIONS=500 WS_DURATION_SECS=60 cargo run --example ws_load_test

use futures::{SinkExt, StreamExt};
use serde::Serialize;
use std::env;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use tokio::time::{sleep, Duration, Instant};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

#[derive(Default)]
struct Metrics {
    attempts: AtomicUsize,
    successes: AtomicUsize,
    failures: AtomicUsize,
    open: AtomicUsize,
    pings_sent: AtomicUsize,
    pongs_received: AtomicUsize,
    messages_received: AtomicUsize,
    connect_latency_micros_sum: AtomicU64,
    connect_latency_count: AtomicU64,
    connect_latency_samples: Mutex<Vec<u64>>,
}

fn parse_env_usize(key: &str, default: usize) -> usize {
    env::var(key)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(default)
}

fn parse_env_u64(key: &str, default: u64) -> u64 {
    env::var(key)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(default)
}

fn percentile_from_sorted(samples: &[u64], percentile: f64) -> u64 {
    if samples.is_empty() {
        return 0;
    }
    let clamped = percentile.clamp(0.0, 100.0);
    let index = ((clamped / 100.0) * ((samples.len() - 1) as f64)).round() as usize;
    samples[index]
}

fn micros_to_ms(value: u64) -> f64 {
    value as f64 / 1000.0
}

#[derive(Serialize)]
struct LoadTestReport {
    timestamp_secs: u64,
    url: String,
    connections: usize,
    ramp_delay_ms: u64,
    duration_secs: u64,
    ping_interval_secs: u64,
    connect_timeout_secs: u64,
    read_timeout_secs: u64,
    summary: LoadTestSummary,
}

#[derive(Serialize)]
struct LoadTestSummary {
    duration_secs: f64,
    attempts: u64,
    successes: u64,
    failures: u64,
    open_connections: u64,
    avg_connect_ms: f64,
    p50_connect_ms: f64,
    p95_connect_ms: f64,
    p99_connect_ms: f64,
    pings_sent: u64,
    pongs_received: u64,
    messages_received: u64,
    success_rate: f64,
}

#[tokio::main]
async fn main() {
    let url = env::var("WS_URL").unwrap_or_else(|_| "ws://127.0.0.1:8080/ws".to_string());
    let connections = parse_env_usize("WS_CONNECTIONS", 100);
    let ramp_delay_ms = parse_env_u64("WS_RAMP_DELAY_MS", 5);
    let duration_secs = parse_env_u64("WS_DURATION_SECS", 30);
    let ping_interval_secs = parse_env_u64("WS_PING_INTERVAL_SECS", 10);
    let connect_timeout_secs = parse_env_u64("WS_CONNECT_TIMEOUT_SECS", 5);
    let read_timeout_secs = parse_env_u64("WS_READ_TIMEOUT_SECS", 30);
    let report_path = env::var("WS_REPORT_PATH").ok();

    println!("WebSocket load test starting...");
    println!("  url: {}", url);
    println!("  connections: {}", connections);
    println!("  ramp_delay_ms: {}", ramp_delay_ms);
    println!("  duration_secs: {}", duration_secs);
    println!("  ping_interval_secs: {}", ping_interval_secs);

    let metrics = Arc::new(Metrics::default());
    let failure_samples = Arc::new(AtomicUsize::new(0));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let start = Instant::now();

    let shutdown_trigger = shutdown_tx.clone();
    tokio::spawn(async move {
        sleep(Duration::from_secs(duration_secs)).await;
        let _ = shutdown_trigger.send(true);
    });

    let mut handles = Vec::with_capacity(connections);
    for _ in 0..connections {
        let url = url.clone();
        let metrics = Arc::clone(&metrics);
        let mut shutdown_rx = shutdown_rx.clone();
        let failure_samples = Arc::clone(&failure_samples);
        let handle = tokio::spawn(async move {
            metrics.attempts.fetch_add(1, Ordering::Relaxed);
            let connect_start = Instant::now();

            let connect_future = connect_async(&url);
            let connect_result =
                tokio::time::timeout(Duration::from_secs(connect_timeout_secs), connect_future)
                    .await;

            let (ws_stream, _response) = match connect_result {
                Ok(Ok((stream, response))) => {
                    let status = response.status();
                    if !(status.is_success()
                        || status == tokio_tungstenite::tungstenite::http::StatusCode::SWITCHING_PROTOCOLS)
                    {
                        metrics.failures.fetch_add(1, Ordering::Relaxed);
                        if failure_samples.fetch_add(1, Ordering::Relaxed) < 3 {
                            eprintln!("WebSocket handshake failed with status {}", status);
                        }
                        return;
                    }
                    metrics.successes.fetch_add(1, Ordering::Relaxed);
                    metrics.open.fetch_add(1, Ordering::Relaxed);
                    let latency = connect_start.elapsed().as_micros() as u64;
                    metrics
                        .connect_latency_micros_sum
                        .fetch_add(latency, Ordering::Relaxed);
                    metrics
                        .connect_latency_count
                        .fetch_add(1, Ordering::Relaxed);
                    if let Ok(mut samples) = metrics.connect_latency_samples.lock() {
                        samples.push(latency);
                    }
                    (stream, response)
                }
                Ok(Err(err)) => {
                    metrics.failures.fetch_add(1, Ordering::Relaxed);
                    if failure_samples.fetch_add(1, Ordering::Relaxed) < 3 {
                        eprintln!("WebSocket connect error: {}", err);
                    }
                    return;
                }
                Err(_) => {
                    metrics.failures.fetch_add(1, Ordering::Relaxed);
                    if failure_samples.fetch_add(1, Ordering::Relaxed) < 3 {
                        eprintln!("WebSocket connect timeout after {}s", connect_timeout_secs);
                    }
                    return;
                }
            };

            let (mut write, mut read) = ws_stream.split();
            let enable_ping = ping_interval_secs > 0;
            let mut ping_interval =
                tokio::time::interval(Duration::from_secs(ping_interval_secs.max(1)));

            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        let _ = write.send(Message::Close(None)).await;
                        break;
                    }
                    _ = ping_interval.tick(), if enable_ping => {
                        if write.send(Message::Ping(Vec::new())).await.is_ok() {
                            metrics.pings_sent.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    msg = tokio::time::timeout(Duration::from_secs(read_timeout_secs), read.next()) => {
                        match msg {
                            Ok(Some(Ok(Message::Pong(_)))) => {
                                metrics.pongs_received.fetch_add(1, Ordering::Relaxed);
                            }
                            Ok(Some(Ok(Message::Text(_)))) | Ok(Some(Ok(Message::Binary(_)))) => {
                                metrics.messages_received.fetch_add(1, Ordering::Relaxed);
                            }
                            Ok(Some(Ok(Message::Close(_)))) => break,
                            Ok(Some(Err(_))) | Ok(None) | Err(_) => break,
                            _ => {}
                        }
                    }
                }
            }

            metrics.open.fetch_sub(1, Ordering::Relaxed);
        });
        handles.push(handle);
        if ramp_delay_ms > 0 {
            sleep(Duration::from_millis(ramp_delay_ms)).await;
        }
    }

    for handle in handles {
        let _ = handle.await;
    }

    let duration = start.elapsed().as_secs_f64();
    let attempts = metrics.attempts.load(Ordering::Relaxed) as f64;
    let successes = metrics.successes.load(Ordering::Relaxed) as f64;
    let failures = metrics.failures.load(Ordering::Relaxed) as f64;
    let open = metrics.open.load(Ordering::Relaxed) as f64;
    let ping_sent = metrics.pings_sent.load(Ordering::Relaxed) as f64;
    let pong_received = metrics.pongs_received.load(Ordering::Relaxed) as f64;
    let messages_received = metrics.messages_received.load(Ordering::Relaxed) as f64;
    let latency_sum = metrics.connect_latency_micros_sum.load(Ordering::Relaxed);
    let latency_count = metrics.connect_latency_count.load(Ordering::Relaxed).max(1);
    let avg_connect_ms = (latency_sum as f64 / latency_count as f64) / 1000.0;
    let (p50_connect_ms, p95_connect_ms, p99_connect_ms) = {
        let mut samples = metrics
            .connect_latency_samples
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        samples.sort_unstable();
        (
            micros_to_ms(percentile_from_sorted(&samples, 50.0)),
            micros_to_ms(percentile_from_sorted(&samples, 95.0)),
            micros_to_ms(percentile_from_sorted(&samples, 99.0)),
        )
    };
    let success_rate = if attempts > 0.0 {
        (successes / attempts) * 100.0
    } else {
        0.0
    };

    println!("\nWebSocket load test summary:");
    println!("  duration_secs: {:.2}", duration);
    println!("  attempts: {}", attempts as u64);
    println!("  successes: {}", successes as u64);
    println!("  failures: {}", failures as u64);
    println!("  open_connections: {}", open as u64);
    println!("  avg_connect_ms: {:.2}", avg_connect_ms);
    println!("  p50_connect_ms: {:.2}", p50_connect_ms);
    println!("  p95_connect_ms: {:.2}", p95_connect_ms);
    println!("  p99_connect_ms: {:.2}", p99_connect_ms);
    println!("  pings_sent: {}", ping_sent as u64);
    println!("  pongs_received: {}", pong_received as u64);
    println!("  messages_received: {}", messages_received as u64);
    println!("  success_rate: {:.2}%", success_rate);

    if let Some(path) = report_path {
        if let Some(parent) = Path::new(&path).parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(err) = fs::create_dir_all(parent) {
                    eprintln!(
                        "Failed to create report directory {}: {}",
                        parent.display(),
                        err
                    );
                }
            }
        }
        let timestamp_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let report = LoadTestReport {
            timestamp_secs,
            url,
            connections,
            ramp_delay_ms,
            duration_secs,
            ping_interval_secs,
            connect_timeout_secs,
            read_timeout_secs,
            summary: LoadTestSummary {
                duration_secs: duration,
                attempts: attempts as u64,
                successes: successes as u64,
                failures: failures as u64,
                open_connections: open as u64,
                avg_connect_ms,
                p50_connect_ms,
                p95_connect_ms,
                p99_connect_ms,
                pings_sent: ping_sent as u64,
                pongs_received: pong_received as u64,
                messages_received: messages_received as u64,
                success_rate,
            },
        };
        match serde_json::to_string_pretty(&report) {
            Ok(json) => {
                if let Err(err) = fs::write(&path, json) {
                    eprintln!("Failed to write report {}: {}", path, err);
                } else {
                    println!("Report written to {}", path);
                }
            }
            Err(err) => eprintln!("Failed to serialize report: {}", err),
        }
    }
}
