use std::env;
use std::net::SocketAddr;
use std::process::Command;
use std::time::Duration;

use mp_infra::redis_state::RedisStateClient;
use mp_server::cluster::ClusterRuntime;
use uuid::Uuid;

#[path = "support/fixture_proxy.rs"]
mod fixture_proxy;
use fixture_proxy::FixtureProxy;

const NODE_ENV: &str = "MP_TEST_CLUSTER_REGISTRY_NODE";
const EXPECTED_NODES_ENV: &str = "MP_TEST_CLUSTER_REGISTRY_EXPECTED_NODES";
const CONFIGURED_PREFIX_ENV: &str = "MP_TEST_CLUSTER_CONFIGURED_PREFIX";
const CONTRACT: &str = "should_isolate_cluster_nodes_and_shards_when_deployment_prefixes_differ";
const RECOVERY_PROXY_ENV: &str = "MP_TEST_CLUSTER_RECOVERY_PROXY";
const RECOVERY_CONTRACT: &str = "should_rejoin_redis_after_startup_and_connection_failures";

/// Starts the actual cluster runtime in separate processes connected to a single Redis fixture.
#[tokio::test]
async fn should_isolate_cluster_nodes_and_shards_when_deployment_prefixes_differ() {
    if let Ok(node) = env::var(NODE_ENV) {
        let node = node.parse().expect("test node ID");
        let expected: Vec<u64> = env::var(EXPECTED_NODES_ENV)
            .unwrap()
            .split(',')
            .map(|id| id.parse().unwrap())
            .collect();
        let address = format!("http://node{node}.example");
        let cluster = if let Ok(prefix) = env::var(CONFIGURED_PREFIX_ENV) {
            let mut config = mp_server::config::AppConfig::default();
            config.redis.key_prefix = Some(prefix);
            assert!(mp_server::config::init_config(config));
            ClusterRuntime::start_configured(
                node,
                address,
                2,
                30,
                3,
                mp_server::config::redis_cache_keyspace,
            )
        } else {
            ClusterRuntime::start(node, address, 2, 30, 3)
        };
        let mut observed = cluster
            .registry
            .list_nodes()
            .into_iter()
            .map(|node| node.node_id)
            .collect::<Vec<_>>();
        observed.sort_unstable();
        assert_eq!(observed, expected);
        assert_eq!(cluster.registry.get_node_for_shard(0), Some(expected[0]));
        return;
    }

    let redis_url = env::var("MP_TEST_REDIS_URL").expect("start the disposable Redis fixture");
    let key = Uuid::now_v7().simple();
    let first_prefix = format!("mp-test-{key}:first:");
    let second_prefix = format!("mp-test-{key}:second:");
    let explicit_prefix = format!("mp-test-{key}:explicit");
    let executable = env::current_exe().unwrap();
    for (prefix, backend, legacy_override, configured_prefix, node, expected) in [
        (&first_prefix, None, None, None, "10", "10"),
        (&first_prefix, None, None, None, "11", "10,11"),
        (&second_prefix, Some("redis"), None, None, "20", "20"),
        (
            &first_prefix,
            None,
            None,
            Some(&second_prefix),
            "21",
            "20,21",
        ),
        (
            &first_prefix,
            Some("redis"),
            Some(&explicit_prefix),
            Some(&second_prefix),
            "30",
            "30",
        ),
        (&first_prefix, Some("inmemory"), None, None, "40", "40"),
    ] {
        let mut child = Command::new(&executable);
        child
            .args(["--exact", CONTRACT, "--nocapture", "--test-threads=1"])
            .env("REDIS_URL", &redis_url)
            .env("REDIS_KEY_PREFIX", prefix)
            .env_remove("CLUSTER_REGISTRY_BACKEND")
            .env_remove("CLUSTER_REDIS_PREFIX")
            .env_remove(CONFIGURED_PREFIX_ENV)
            .env(NODE_ENV, node)
            .env(EXPECTED_NODES_ENV, expected);
        if let Some(backend) = backend {
            child.env("CLUSTER_REGISTRY_BACKEND", backend);
        }
        if let Some(legacy_override) = legacy_override {
            child.env("CLUSTER_REDIS_PREFIX", legacy_override);
        }
        if let Some(configured_prefix) = configured_prefix {
            child.env(CONFIGURED_PREFIX_ENV, configured_prefix);
        }
        assert!(child.status().unwrap().success(), "cluster process {node}");
    }

    let mut connection = RedisStateClient::open(&redis_url)
        .unwrap()
        .connect()
        .unwrap();
    for (prefix, count, owner) in [
        (format!("{first_prefix}im:cluster"), 2, "10"),
        (format!("{second_prefix}im:cluster"), 2, "20"),
        (explicit_prefix, 1, "30"),
    ] {
        let nodes = connection.hash_entries(&format!("{prefix}:nodes")).unwrap();
        assert_eq!(nodes.len(), count);
        let shards = connection
            .hash_entries(&format!("{prefix}:shards"))
            .unwrap();
        assert_eq!(shards.get("0").map(String::as_str), Some(owner));
    }
}

/// Checks the node's original shared registry before and after a real Redis reconnection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_rejoin_redis_after_startup_and_connection_failures() {
    const LOCAL: u64 = 50;
    const PEER: u64 = 51;
    let upstream_url = env::var("MP_TEST_REDIS_URL").expect("start the disposable Redis fixture");
    let upstream = upstream_url
        .strip_prefix("redis://")
        .and_then(|url| url.split('/').next())
        .and_then(|host| host.parse::<SocketAddr>().ok())
        .expect("loopback Redis fixture URL");
    let Ok(proxy) = env::var(RECOVERY_PROXY_ENV) else {
        let proxy = FixtureProxy::start(upstream).await;
        let address = proxy.address;
        proxy.stop().await;
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", RECOVERY_CONTRACT, "--nocapture"])
            .env(RECOVERY_PROXY_ENV, address.to_string())
            .env("REDIS_URL", format!("redis://{address}/"))
            .env("CLUSTER_REGISTRY_BACKEND", "redis")
            .env(
                "CLUSTER_REDIS_PREFIX",
                format!("test:im:{}", Uuid::now_v7()),
            )
            .status()
            .unwrap();
        assert!(status.success(), "Redis recovery process");
        return;
    };

    let address = proxy.parse::<SocketAddr>().unwrap();
    let prefix = env::var("CLUSTER_REDIS_PREFIX").unwrap();
    let nodes_key = format!("{prefix}:nodes");
    let local_id = LOCAL.to_string();
    let mut observer = RedisStateClient::open(&upstream_url)
        .unwrap()
        .connect()
        .unwrap();
    let (runtime, ()) = mp_im::start(
        Some(|| ClusterRuntime::start(LOCAL, "http://local.example".into(), 2, 1, 3)),
        async |_| Ok(()),
    )
    .await
    .unwrap();
    let registry = runtime.cluster().unwrap().registry.clone();
    assert!(registry.get_node(LOCAL).is_some());
    assert_eq!(registry.push_presence_members(), None);

    let proxy = FixtureProxy::start_at(address, upstream).await;
    wait_for_registration(&mut observer, &nodes_key, &local_id).await;
    assert_eq!(registry.push_presence_members().unwrap(), [LOCAL].into());
    assert_eq!(registry.get_node_for_shard(1), Some(LOCAL));

    let peer = mp_im::cluster::RedisClusterRegistry::new(
        &upstream_url,
        &prefix,
        PEER,
        "http://peer.example".into(),
        2,
    )
    .unwrap();
    use mp_im::cluster::ClusterRegistry;
    peer.assign_shards(&[mp_im::cluster::ShardAssignment {
        shard_id: 1,
        node_id: PEER,
        is_primary: true,
    }]);
    proxy.stop().await;
    assert_eq!(registry.push_presence_members(), None);
    assert!(registry.get_node(LOCAL).is_some());
    observer.hash_delete(&nodes_key, &local_id).unwrap();

    let _proxy = FixtureProxy::start_at(address, upstream).await;
    wait_for_registration(&mut observer, &nodes_key, &local_id).await;
    assert_eq!(
        registry.push_presence_members().unwrap(),
        [LOCAL, PEER].into()
    );
    assert_eq!(registry.get_node_for_shard(1), Some(PEER));
    mp_im::stop(&runtime, async { Ok(()) }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(observer.hash_get(&nodes_key, &local_id).unwrap().is_none());
    assert_eq!(peer.get_node_for_shard(1), Some(PEER));
}

/// Waits for a public heartbeat to register the node in the real Redis namespace.
async fn wait_for_registration(
    observer: &mut mp_infra::redis_state::RedisStateConnection,
    key: &str,
    field: &str,
) {
    tokio::time::timeout(Duration::from_secs(4), async {
        while observer.hash_get(key, field).unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("live cluster runtime must join Redis after the endpoint becomes reachable");
}
