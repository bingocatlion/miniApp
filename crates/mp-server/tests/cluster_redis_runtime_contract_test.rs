use std::env;
use std::process::Command;

use mp_infra::redis_state::RedisStateClient;
use mp_server::cluster::ClusterRuntime;
use uuid::Uuid;

const NODE_ENV: &str = "MP_TEST_CLUSTER_REGISTRY_NODE";
const EXPECTED_NODES_ENV: &str = "MP_TEST_CLUSTER_REGISTRY_EXPECTED_NODES";
const CONFIGURED_PREFIX_ENV: &str = "MP_TEST_CLUSTER_CONFIGURED_PREFIX";
const CONTRACT: &str = "should_isolate_cluster_nodes_and_shards_when_deployment_prefixes_differ";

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
