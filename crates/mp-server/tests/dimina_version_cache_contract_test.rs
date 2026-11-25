use mp_dist::DiminaVersion;
use mp_infra::{
    cache::{CacheClient, CacheKeyspace},
    redis_state::RedisStateClient,
};
use mp_server::services::dimina_version::DiminaVersionCache;
use uuid::Uuid;

/// Verifies the device-specific key, its real expiry and separation of deployment prefixes.
#[tokio::test]
async fn should_record_the_device_version_for_30_days_in_the_deployment_keyspace() {
    // given
    let url = std::env::var("MP_TEST_REDIS_URL").expect("start the disposable Redis fixture");
    let prefix = format!("mp-test-{}:dist:", Uuid::now_v7().simple());
    let client = |prefix: &str| {
        CacheClient::open(&url, CacheKeyspace::new("test", Some(prefix)).unwrap()).unwrap()
    };
    let redis = client(&prefix);
    let versions = DiminaVersionCache::new(redis.clone());
    let other_deployment = DiminaVersionCache::new(client(&format!("{prefix}other:")));
    let device = Uuid::now_v7();
    let version = DiminaVersion::new(1, 8, 2);

    // when
    versions.record(device, &version).await.unwrap();

    // then
    assert_eq!(versions.read(device).await.unwrap(), Some(version));
    assert_eq!(versions.read(Uuid::now_v7()).await.unwrap(), None);
    assert_eq!(other_deployment.read(device).await.unwrap(), None);
    let logical = format!("mp:dimina:{device}");
    let physical = format!("{prefix}dimina:{device}");
    let mut inspect = RedisStateClient::open(&url).unwrap().connect().unwrap();
    let ttl = inspect.ttl(&physical).unwrap();
    assert!((2_591_995..=2_592_000).contains(&ttl), "{ttl}");
    redis
        .connect()
        .await
        .unwrap()
        .set(&logical, b"old-invalid-version", Some(30))
        .await
        .unwrap();
    assert_eq!(versions.read(device).await.unwrap(), None);
}
