#![cfg(feature = "server")]

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use mp_im::p2p::call::{
    MemoryP2pCallStateStore, P2pCallCleanupService, P2pCallCleanupWorker,
    P2pCallCleanupWorkerConfig,
};
use tokio::sync::broadcast;

/// A stop already pending at startup must prevent even the first scope lookup.
#[tokio::test]
async fn should_not_start_p2p_cleanup_after_shutdown_is_pending() {
    let worker = P2pCallCleanupWorker::new(
        P2pCallCleanupService::new(MemoryP2pCallStateStore::default()),
        P2pCallCleanupWorkerConfig {
            app_ids: vec![7],
            retention_ms: 1,
        },
    );
    let resolutions = AtomicUsize::new(0);
    let (shutdown, receiver) = broadcast::channel(1);
    shutdown.send(()).unwrap();

    worker
        .run_until_shutdown_with_app_ids(
            Duration::from_secs(60),
            receiver,
            || {
                resolutions.fetch_add(1, Ordering::SeqCst);
                vec![7]
            },
            |_| {},
        )
        .await
        .unwrap();

    assert_eq!(resolutions.load(Ordering::SeqCst), 0);
    assert_eq!(worker.stats().run_count, 0);
}
