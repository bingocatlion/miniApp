//! Distributed HTTP limits use the sorted-set scores when a window fills.
#![cfg(feature = "redis-cache")]

use std::time::Duration;

use mp_server::middleware::{
    rate_limit::RedisHttpRateLimitBackend, HttpRateLimitBackend, HttpRateLimitConfig,
    RateLimitBackendResult,
};

/// Resolves the disposable Redis endpoint and configures a deployment namespace.
fn fixture_url() -> String {
    let url = std::env::var("MP_TEST_REDIS_URL")
        .or_else(|_| std::env::var("REDIS_URL"))
        .expect("isolated Redis fixture");
    assert_eq!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1")
    );
    std::env::set_var("RUN_MODE", "staging");
    std::env::remove_var("REDIS_KEY_PREFIX");
    url
}

/// Reads a physical key's TTL directly so the test observes the actual namespace.
fn redis_ttl(url: &str, key: &str) -> i64 {
    let mut connection = mp_infra::redis_state::RedisStateClient::open(url)
        .unwrap()
        .connect()
        .unwrap();
    connection.ttl(key).unwrap()
}

/// The over-limit shared request receives the window's remaining time.
#[test]
fn should_get_the_retry_delay_when_the_redis_window_fills() {
    let url = fixture_url();
    let key = uuid::Uuid::new_v4().to_string();
    std::env::set_var("HTTP_RATE_LIMIT_REDIS_URL", &url);
    std::env::set_var("HTTP_RATE_LIMIT_REDIS_PREFIX", "mp:http:ratelimit:contract");
    let limiter = RedisHttpRateLimitBackend::from_env().expect("connect fixture Redis");
    let window = Duration::from_secs(60);
    let config = HttpRateLimitConfig {
        window,
        max_requests: 1,
    };

    assert!(matches!(
        limiter.check(&key, &config),
        RateLimitBackendResult::Allowed {
            remaining: 0,
            limit: 1
        }
    ));
    match limiter.check(&key, &config) {
        RateLimitBackendResult::Limited {
            retry_after,
            limit: 1,
        } => {
            assert!(retry_after > Duration::ZERO && retry_after <= window);
        }
        other => panic!("expected Redis to return a limit and retry delay, got {other:?}"),
    }
    let ttl = redis_ttl(&url, &format!("mp:staging:http:ratelimit:contract:{key}"));
    assert!((59..=61).contains(&ttl));
    assert_eq!(
        redis_ttl(&url, &format!("mp:http:ratelimit:contract:{key}")),
        -2
    );
}

/// Separate gateway instances share request windows in the deployment namespace.
#[cfg(feature = "im")]
#[test]
fn should_limit_shared_gateway_requests_in_redis() {
    use mp_server::messaging::gateway::rate_limiter::{
        RateLimitConfig, RateLimitResult, RateLimiter,
    };

    let url = fixture_url();
    let user = (uuid::Uuid::new_v4().as_u128() as u64 >> 1) as i64;
    let method = 42;
    std::env::set_var("RATE_LIMIT_BACKEND", "redis");
    std::env::set_var("RATE_LIMIT_REDIS_URL", &url);
    std::env::set_var("RATE_LIMIT_REDIS_PREFIX", "mp:gateway:ratelimit:contract");
    let window = Duration::from_secs(60);
    let config = RateLimitConfig {
        window,
        max_requests: 1,
    };
    let limiter = RateLimiter::from_env(config.clone());
    let other_node = RateLimiter::from_env(config);

    assert!(matches!(
        limiter.check(user, method),
        RateLimitResult::Allowed
    ));
    match other_node.check(user, method) {
        RateLimitResult::Limited { retry_after } => {
            assert!(retry_after > Duration::ZERO && retry_after <= window);
        }
        other => panic!("expected a limited Redis request, got {other:?}"),
    }
    let ttl = redis_ttl(
        &url,
        &format!("mp:staging:gateway:ratelimit:contract:{user}:{method}"),
    );
    assert!((59..=61).contains(&ttl));
}
