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

/// Checks all read shapes against the same bytes, including ranges that reach or exceed EOF.
pub async fn streaming_and_ranges(backend: &dyn StorageBackend, bucket: &str, key: &str) {
    use std::io::Cursor;
    use tokio::io::AsyncReadExt;

    // given
    backend.init().await.unwrap();
    let data: Vec<u8> = (0..1024 * 1024)
        .map(|offset| (offset % 251) as u8)
        .collect();
    let size = data.len() as u64;

    // when
    let receipt = backend
        .upload_stream(
            bucket,
            key,
            Box::new(Cursor::new(data.clone())),
            size,
            Some("application/octet-stream"),
        )
        .await
        .unwrap();

    // then
    assert_eq!(receipt.size, size);
    assert_eq!(backend.get_size(bucket, key).await.unwrap(), size);
    assert_eq!(backend.get_metadata(bucket, key).await.unwrap().size, size);
    assert_eq!(backend.download(bucket, key).await.unwrap(), data);
    let mut streamed = Vec::new();
    backend
        .download_stream(bucket, key)
        .await
        .unwrap()
        .read_to_end(&mut streamed)
        .await
        .unwrap();
    assert_eq!(streamed, data);

    for (start, end, expected_end) in [
        (100, Some(199), 199),
        (size - 12, None, size - 1),
        (size - 12, Some(size + 10), size - 1),
    ] {
        let mut range = backend
            .download_range(bucket, key, start, end)
            .await
            .unwrap();
        assert_eq!(range.start, start);
        assert_eq!(
            range.end, expected_end,
            "inclusive end describes the returned bytes"
        );
        assert_eq!(range.total_size, size);
        assert_eq!(range.content_length, expected_end - start + 1);
        let mut bytes = Vec::new();
        range.stream.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(bytes, data[(start as usize)..=(expected_end as usize)]);
    }

    for (start, end) in [(50, Some(30)), (size, None)] {
        assert!(matches!(
            backend.download_range(bucket, key, start, end).await,
            Err(StorageError::ValidationError(_))
        ));
    }

    let empty_key = format!("{key}.empty");
    backend
        .upload(bucket, &empty_key, Vec::new(), None)
        .await
        .unwrap();
    assert!(matches!(
        backend.download_range(bucket, &empty_key, 0, None).await,
        Err(StorageError::ValidationError(_))
    ));
    backend.delete(bucket, &empty_key).await.unwrap();
    backend.delete(bucket, key).await.unwrap();
}
