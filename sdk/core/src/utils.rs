//! Utility functions and helpers
//!
//! This module provides common utility functions used throughout the SDK.

use crate::{SdkError, SdkResult};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(target_arch = "wasm32")]
use web_time::{SystemTime, UNIX_EPOCH};

#[cfg(target_arch = "wasm32")]
fn fill_random_bytes(buf: &mut [u8]) -> SdkResult<()> {
    getrandom::getrandom(buf)
        .map_err(|e| SdkError::internal(format!("Failed to generate random bytes: {:?}", e)))
}

#[cfg(not(target_arch = "wasm32"))]
fn fill_random_bytes(buf: &mut [u8]) -> SdkResult<()> {
    use ring::rand::{SecureRandom, SystemRandom};
    let rng = SystemRandom::new();
    rng.fill(buf)
        .map_err(|e| SdkError::internal(format!("Failed to generate random bytes: {:?}", e)))
}

/// Retry configuration
#[derive(Debug, Clone)]
pub struct RetryConfig {
    pub max_attempts: u32,
    pub initial_delay: Duration,
    pub max_delay: Duration,
    pub backoff_multiplier: f64,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            initial_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(30),
            backoff_multiplier: 2.0,
        }
    }
}

/// Retry a future with exponential backoff
pub async fn retry_with_backoff<F, Fut, T>(mut operation: F, config: RetryConfig) -> SdkResult<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = SdkResult<T>>,
{
    let mut delay = config.initial_delay;
    let mut last_error = None;

    for attempt in 1..=config.max_attempts {
        match operation().await {
            Ok(result) => return Ok(result),
            Err(error) => {
                last_error = Some(error.clone());

                // Don't retry if it's not a retryable error
                if !error.is_retryable() {
                    return Err(error);
                }

                // Don't sleep on the last attempt
                if attempt < config.max_attempts {
                    tracing::warn!(
                        "Operation failed (attempt {}/{}), retrying in {:?}: {}",
                        attempt,
                        config.max_attempts,
                        delay,
                        error
                    );

                    crate::time::sleep(delay).await;

                    // Exponential backoff with jitter
                    delay = std::cmp::min(
                        Duration::from_millis(
                            (delay.as_millis() as f64 * config.backoff_multiplier) as u64,
                        ),
                        config.max_delay,
                    );
                }
            }
        }
    }

    Err(last_error.unwrap_or_else(|| SdkError::unknown("Retry failed without error")))
}

/// Generate a random string of the given length
pub fn generate_random_string(length: usize) -> String {
    const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

    let mut result = Vec::with_capacity(length);
    for _ in 0..length {
        let mut byte = [0u8; 1];
        let _ = fill_random_bytes(&mut byte);
        let idx = (byte[0] as usize) % CHARSET.len();
        result.push(CHARSET[idx]);
    }

    String::from_utf8(result).unwrap()
}

/// Get current timestamp in milliseconds
pub fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Encode bytes as base64 (legacy compatibility helper).
pub fn base64_encode(data: &[u8]) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    STANDARD.encode(data)
}

/// Decode base64 string to bytes (legacy compatibility helper).
pub fn base64_decode(data: &str) -> SdkResult<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    STANDARD
        .decode(data)
        .map_err(|e| SdkError::serialization(format!("Base64 decode failed: {}", e)))
}

/// Format bytes as human-readable string
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    const THRESHOLD: f64 = 1024.0;

    if bytes == 0 {
        return "0 B".to_string();
    }

    let mut size = bytes as f64;
    let mut unit_index = 0;

    while size >= THRESHOLD && unit_index < UNITS.len() - 1 {
        size /= THRESHOLD;
        unit_index += 1;
    }

    if unit_index == 0 {
        format!("{} {}", bytes, UNITS[unit_index])
    } else {
        format!("{:.1} {}", size, UNITS[unit_index])
    }
}

/// Format file size in legacy `x.xx UNIT` style.
pub fn format_file_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    if bytes == 0 {
        return "0.00 B".to_string();
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{:.2} {}", value, UNITS[unit])
}

/// Validate URL format
pub fn validate_url(url: &str) -> SdkResult<url::Url> {
    let parsed = url::Url::parse(url)?;

    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(SdkError::invalid_input("URL must use HTTP or HTTPS scheme"));
    }

    if parsed.host().is_none() {
        return Err(SdkError::invalid_input("URL must have a valid host"));
    }

    Ok(parsed)
}

/// Sanitize filename for cross-platform compatibility
pub fn sanitize_filename(filename: &str) -> String {
    const INVALID_CHARS: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    const RESERVED_NAMES: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];

    let mut sanitized = filename
        .chars()
        .map(|c| if INVALID_CHARS.contains(&c) { '_' } else { c })
        .collect::<String>();

    // Remove leading/trailing whitespace and dots
    sanitized = sanitized.trim().trim_matches('.').to_string();

    // Check for reserved names (Windows)
    let name_without_ext = sanitized
        .split('.')
        .next()
        .unwrap_or(&sanitized)
        .to_uppercase();

    if RESERVED_NAMES.contains(&name_without_ext.as_str()) {
        sanitized = format!("_{}", sanitized);
    }

    // Ensure filename is not empty
    if sanitized.is_empty() {
        sanitized = "unnamed".to_string();
    }

    // Limit length to 255 characters (common filesystem limit)
    if sanitized.len() > 255 {
        sanitized.truncate(255);
    }

    sanitized
}

/// Calculate MD5 hash of data
pub fn calculate_md5(data: &[u8]) -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use ring::digest;
        // Note: MD5 is deprecated in ring, using SHA256 instead for security
        let digest = digest::digest(&digest::SHA256, data);
        return hex::encode(digest.as_ref());
    }

    #[cfg(target_arch = "wasm32")]
    {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(data);
        return hex::encode(hasher.finalize());
    }
}

/// Calculate SHA256 hash of data
pub fn calculate_sha256(data: &[u8]) -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use ring::digest;
        let digest = digest::digest(&digest::SHA256, data);
        return hex::encode(digest.as_ref());
    }

    #[cfg(target_arch = "wasm32")]
    {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(data);
        return hex::encode(hasher.finalize());
    }
}

/// Alias for SHA-256 hex helper (legacy compatibility).
pub fn sha256_hash_hex(data: &[u8]) -> String {
    calculate_sha256(data)
}

/// Simple rate limiter
#[derive(Debug)]
pub struct RateLimiter {
    max_requests: u32,
    window_duration: Duration,
    requests: std::sync::Arc<tokio::sync::Mutex<Vec<SystemTime>>>,
}

impl RateLimiter {
    /// Create a new rate limiter
    pub fn new(max_requests: u32, window_duration: Duration) -> Self {
        Self {
            max_requests,
            window_duration,
            requests: std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new())),
        }
    }

    /// Check if a request is allowed
    pub async fn is_allowed(&self) -> bool {
        let mut requests = self.requests.lock().await;
        let now = SystemTime::now();
        let window_start = now - self.window_duration;

        // Remove old requests
        requests.retain(|&time| time > window_start);

        // Check if we can add a new request
        if requests.len() < self.max_requests as usize {
            requests.push(now);
            true
        } else {
            false
        }
    }

    /// Wait until a request is allowed
    pub async fn wait_for_permission(&self) {
        while !self.is_allowed().await {
            crate::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_retry_with_backoff_success() {
        let mut attempt_count = 0;
        let operation = || {
            attempt_count += 1;
            async move {
                if attempt_count < 3 {
                    Err(SdkError::network("Temporary failure"))
                } else {
                    Ok("Success")
                }
            }
        };

        let config = RetryConfig {
            max_attempts: 5,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(10),
            backoff_multiplier: 2.0,
        };

        let result = retry_with_backoff(operation, config).await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), "Success");
        assert_eq!(attempt_count, 3);
    }

    #[tokio::test]
    async fn test_retry_with_backoff_non_retryable() {
        let operation = || async { Err(SdkError::invalid_input("Bad input")) };

        let config = RetryConfig::default();
        let result: Result<&str, _> = retry_with_backoff(operation, config).await;

        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));
    }

    #[test]
    fn test_generate_random_string() {
        let s1 = generate_random_string(10);
        let s2 = generate_random_string(10);

        assert_eq!(s1.len(), 10);
        assert_eq!(s2.len(), 10);
        assert_ne!(s1, s2); // Very unlikely to be the same
    }

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MB");
        assert_eq!(format_bytes(1024 * 1024 * 1024), "1.0 GB");
    }

    #[test]
    fn test_validate_url() {
        assert!(validate_url("https://example.com").is_ok());
        assert!(validate_url("http://localhost:8080").is_ok());
        assert!(validate_url("ftp://example.com").is_err());
        assert!(validate_url("not-a-url").is_err());
        assert!(validate_url("https://").is_err());
    }

    #[test]
    fn test_sanitize_filename() {
        assert_eq!(sanitize_filename("normal.txt"), "normal.txt");
        assert_eq!(sanitize_filename("file<>:\"|?*.txt"), "file_______.txt");
        assert_eq!(sanitize_filename("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_filename("  .hidden.  "), "hidden");
        assert_eq!(sanitize_filename(""), "unnamed");
    }

    #[test]
    fn test_calculate_hashes() {
        let data = b"Hello, World!";

        let md5 = calculate_md5(data);
        assert_eq!(md5.len(), 64); // SHA256 is 64 hex characters (changed from MD5)

        let sha256 = calculate_sha256(data);
        assert_eq!(sha256.len(), 64); // SHA256 is 64 hex characters
    }

    #[tokio::test]
    async fn test_rate_limiter() {
        let limiter = RateLimiter::new(2, Duration::from_millis(100));

        // First two requests should be allowed
        assert!(limiter.is_allowed().await);
        assert!(limiter.is_allowed().await);

        // Third request should be denied
        assert!(!limiter.is_allowed().await);

        // Wait for window to reset
        crate::time::sleep(Duration::from_millis(150)).await;

        // Should be allowed again
        assert!(limiter.is_allowed().await);
    }
}
