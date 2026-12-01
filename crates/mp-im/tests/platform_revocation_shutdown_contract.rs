#![cfg(all(feature = "postgres", feature = "websocket", feature = "redis-cache"))]

use std::{sync::Arc, time::Duration};

use diesel::r2d2::{ConnectionManager, Pool};
use mp_im::protocol::{
    platform_auth::PlatformSessionAuthenticator,
    websocket::platform_revocation::PlatformRevocations,
};
use mp_infra::{
    cache::{CacheClient, CacheKeyspace},
    redis_state::RedisStateClient,
};
use mp_kernel::im_session::IM_REVOCATION_CHANNEL;
use tokio::{sync::broadcast, time};

/// A gateway stop signal disconnects Redis even while the host still owns the workers.
#[tokio::test]
#[ignore = "requires a disposable MP_TEST_REDIS_URL"]
async fn should_disconnect_revocation_listener_when_gateway_shutdown_is_signalled() {
    let url = std::env::var("MP_TEST_REDIS_URL").expect("disposable Redis fixture URL");
    let keyspace =
        CacheKeyspace::new("test", Some(&uuid::Uuid::new_v4().simple().to_string())).unwrap();
    let channel = keyspace.key(IM_REVOCATION_CHANNEL).unwrap();
    let cache = CacheClient::open(&url, keyspace).unwrap();
    let mut publisher = RedisStateClient::open(&url).unwrap().connect().unwrap();
    let pool = Pool::builder()
        .min_idle(Some(0))
        .build_unchecked(ConnectionManager::new("postgresql://127.0.0.1:1/unused"));
    let authority = PlatformSessionAuthenticator::new(pool, &[7; 32], chrono::Utc::now);
    let (shutdown, receiver) = broadcast::channel(1);
    let workers =
        PlatformRevocations::start(Arc::default(), authority, Some(receiver), Some(cache));

    time::timeout(Duration::from_secs(2), async {
        while publisher.publish(channel.as_str(), b"").unwrap() != 1 {
            time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("online revocation listener should subscribe");

    shutdown.send(()).unwrap();
    time::timeout(Duration::from_secs(2), async {
        while publisher.publish(channel.as_str(), b"").unwrap() != 0 {
            time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("online revocation listener should disconnect on gateway shutdown");
    time::timeout(Duration::from_secs(2), workers.shutdown())
        .await
        .expect("online revocation workers should complete shutdown");
}
