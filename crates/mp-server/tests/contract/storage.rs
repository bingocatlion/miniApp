//! File and object storage behavior shared by every compiled backend.

use mp_server::storage::{StorageBackend, StorageError};

/// Missing objects stay missing across metadata, reading and idempotent deletion.
pub async fn missing_object(backend: &dyn StorageBackend, bucket: &str, key: &str) {
    // given
    backend.init().await.unwrap();
    assert!(!backend.exists(bucket, key).await.unwrap());

    // when
    backend.delete(bucket, key).await.unwrap();

    // then
    assert!(!backend.exists(bucket, key).await.unwrap());
    assert!(matches!(
        backend.download(bucket, key).await,
        Err(StorageError::NotFound(_))
    ));
    assert!(matches!(
        backend.download_stream(bucket, key).await,
        Err(StorageError::NotFound(_))
    ));
    assert!(matches!(
        backend.download_range(bucket, key, 0, Some(1)).await,
        Err(StorageError::NotFound(_))
    ));
    assert!(matches!(
        backend.get_size(bucket, key).await,
        Err(StorageError::NotFound(_))
    ));
    assert!(matches!(
        backend.get_metadata(bucket, key).await,
        Err(StorageError::NotFound(_))
    ));
}
