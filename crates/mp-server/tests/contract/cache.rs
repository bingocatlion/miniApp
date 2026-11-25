//! The command and TTL contract shared by all Redis deployment modes.

use std::{process::Command, time::Duration};

use mp_infra::cache::{CacheClient, CacheKeyspace, CacheOperationError, CachePolicyError};

/// Run the workload through the cache API and inspect its physical namespace independently.
pub async fn exercise(cache: CacheClient, prefix: &str, node_urls: &[&str]) {
    let mut connection = cache.connect().await.unwrap();
    let plain = "mp:hostkey:hk_ABC";
    let conditional = "mp:hostkey:hk_NX";
    let counter = "mp:manifest:count";
    let near_limit = "mp:manifest:large-count";

    assert_eq!(
        connection.get::<Option<Vec<u8>>>(plain).await.unwrap(),
        None
    );
    connection.set(plain, b"\x00\xff", Some(600)).await.unwrap();
    assert_eq!(connection.get::<Vec<u8>>(plain).await.unwrap(), b"\x00\xff");
    let physical = format!("{prefix}hostkey:hk_ABC");
    assert!((590..=600).contains(&ttl(node_urls[0], &physical)));
    assert_eq!(ttl(node_urls[0], plain), -2);

    assert!(connection
        .set_if_absent(conditional, b"first", Some(600))
        .await
        .unwrap());
    assert!(!connection
        .set_if_absent(conditional, b"second", Some(10))
        .await
        .unwrap());
    assert_eq!(
        connection.get::<Vec<u8>>(conditional).await.unwrap(),
        b"first"
    );
    assert!((590..=600).contains(&ttl(node_urls[0], &format!("{prefix}hostkey:hk_NX"))));

    assert!(!connection
        .expire("mp:hostkey:missing", Some(90))
        .await
        .unwrap());
    assert!(connection.expire(plain, Some(90)).await.unwrap());
    assert!((80..=90).contains(&ttl(node_urls[0], &physical)));

    assert_eq!(connection.increment(counter, Some(600)).await.unwrap(), 1);
    let counter_key = format!("{prefix}manifest:count");
    assert!((590..=600).contains(&ttl(node_urls[0], &counter_key)));
    assert_eq!(connection.increment(counter, Some(90)).await.unwrap(), 2);
    let requests = (0..16).map(|_| {
        let mut connection = connection.clone();
        async move { connection.increment(counter, Some(90)).await.unwrap() }
    });
    let mut results = futures_util::future::join_all(requests).await;
    results.sort_unstable();
    assert_eq!(results, (3..=18).collect::<Vec<_>>());
    assert!((80..=90).contains(&ttl(node_urls[0], &counter_key)));
    connection
        .set(near_limit, b"9007199254740992", Some(600))
        .await
        .unwrap();
    assert_eq!(
        connection.increment(near_limit, Some(90)).await.unwrap(),
        9_007_199_254_740_993
    );

    let overflow = "mp:manifest:overflow";
    connection
        .set(overflow, i64::MAX.to_string().as_bytes(), Some(600))
        .await
        .unwrap();
    assert!(connection.increment(overflow, Some(90)).await.is_err());
    assert_eq!(connection.get::<i64>(overflow).await.unwrap(), i64::MAX);
    assert!((590..=600).contains(&ttl(node_urls[0], &format!("{prefix}manifest:overflow"))));

    assert!(matches!(
        connection
            .set_if_absent("bad:key", b"value", Some(600))
            .await,
        Err(CacheOperationError::Policy(CachePolicyError::InvalidKey)),
    ));
    assert!(matches!(
        connection
            .set_if_absent("mp:no-expiry", b"value", None)
            .await,
        Err(CacheOperationError::Policy(CachePolicyError::MissingTtl)),
    ));
    assert!(matches!(
        connection.expire(plain, Some(0)).await,
        Err(CacheOperationError::Policy(CachePolicyError::InvalidTtl)),
    ));
    assert!(matches!(
        connection.increment("mp:missing-expiry", None).await,
        Err(CacheOperationError::Policy(CachePolicyError::MissingTtl)),
    ));
    assert!(matches!(
        connection
            .increment("mp:unrepresentable-expiry", Some(u64::MAX))
            .await,
        Err(CacheOperationError::Policy(CachePolicyError::InvalidExpiry)),
    ));
    for missing in [
        "mp:no-expiry",
        "mp:missing-expiry",
        "mp:unrepresentable-expiry",
    ] {
        assert_eq!(
            connection.get::<Option<Vec<u8>>>(missing).await.unwrap(),
            None
        );
    }

    let channel = "mp:casbin:reload";
    let mut subscription = cache.subscribe(channel).await.unwrap();
    connection.publish(channel, b"reload").await.unwrap();
    let payload = tokio::time::timeout(Duration::from_secs(1), subscription.next_payload())
        .await
        .expect("one-second notification deadline")
        .unwrap()
        .unwrap();
    assert_eq!(payload, b"reload");

    if node_urls.len() > 1 {
        // The fixture's ranges send the hash tags 3, 1 and 4 to different primaries.
        for key in ["mp:route:{3}", "mp:route:{1}", "mp:route:{4}"] {
            connection.set(key, b"routed", Some(90)).await.unwrap();
        }
        // The original subscription is on the seed. Publish on another primary.
        let keys = CacheKeyspace::new("test", Some(prefix)).unwrap();
        let peer = CacheClient::open(node_urls[2], keys).unwrap();
        peer.connect()
            .await
            .unwrap()
            .publish(channel, b"peer")
            .await
            .unwrap();
        let payload = tokio::time::timeout(Duration::from_secs(1), subscription.next_payload())
            .await
            .expect("cross-node notification deadline")
            .unwrap()
            .unwrap();
        assert_eq!(payload, b"peer");
    }

    connection.delete(plain).await.unwrap();
    connection.delete(plain).await.unwrap();
    assert_eq!(
        connection.get::<Option<Vec<u8>>>(plain).await.unwrap(),
        None
    );
    assert_eq!(ttl(node_urls[0], &physical), -2);

    let pattern = format!("{prefix}*");
    let mut seen = 0;
    for url in node_urls {
        let local = inspect(url, &["--scan", "--pattern", &pattern]);
        assert!(
            !local.trim().is_empty(),
            "each fixture data node must be exercised"
        );
        for key in local.lines() {
            assert_ne!(ttl(url, key), -1, "cache key {key} has no expiry");
            seen += 1;
        }
    }
    assert!(
        seen >= 4,
        "the scan must cover the keys written by the test"
    );
}

/// Inspect physical keys with the fixture CLI. Cluster redirection is enabled for keyed commands.
fn inspect(url: &str, args: &[&str]) -> String {
    let mut command = match std::env::var("MP_TEST_REDIS_TOPOLOGY_CONTAINER") {
        Ok(container) if !container.is_empty() => {
            let mut command = Command::new("docker");
            command.args(["exec", &container, "redis-cli"]);
            command
        }
        _ => Command::new("redis-cli"),
    };
    let output = command
        .args(["-c", "--raw", "--no-auth-warning", "-u", url])
        .args(args)
        .output()
        .expect("run the isolated Redis fixture CLI");
    assert!(
        output.status.success(),
        "redis-cli failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("fixture output is UTF-8")
}

/// Read the expiry directly from the fixture without the logical key wrapper.
fn ttl(url: &str, key: &str) -> i64 {
    inspect(url, &["TTL", key])
        .trim()
        .parse()
        .expect("Redis TTL reply")
}
