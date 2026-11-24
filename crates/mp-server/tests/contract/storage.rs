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

/// Validates multipart completion, part listing and cleanup against the same contract.
pub async fn multipart_lifecycle(backend: &dyn StorageBackend, bucket: &str, key: &str) {
    // given
    backend.init().await.unwrap();
    let upload = backend
        .init_multipart(bucket, key, Some("application/octet-stream"))
        .await
        .unwrap();
    assert!(backend
        .list_parts(bucket, key, &upload)
        .await
        .unwrap()
        .is_empty());
    let prefix = vec![0xa5; 5 * 1024 * 1024];
    let suffix = vec![0x5a; 128 * 1024];

    // when
    let last = backend
        .upload_part(bucket, key, &upload, 2, suffix.clone())
        .await
        .unwrap();
    let first = backend
        .upload_part(bucket, key, &upload, 1, prefix.clone())
        .await
        .unwrap();

    // then
    let parts = backend.list_parts(bucket, key, &upload).await.unwrap();
    assert_eq!(parts.len(), 2);
    for (listed, uploaded) in parts.iter().zip([&first, &last]) {
        assert_eq!(listed.part_number, uploaded.part_number);
        assert_eq!(listed.etag, uploaded.etag);
        assert_eq!(listed.size, uploaded.size);
    }
    let receipt = backend
        .complete_multipart(bucket, key, &upload, parts)
        .await
        .unwrap();
    assert_eq!(receipt.size as usize, prefix.len() + suffix.len());
    let contents = backend.download(bucket, key).await.unwrap();
    assert_eq!(contents, [prefix.as_slice(), suffix.as_slice()].concat());
    assert!(matches!(
        backend.list_parts(bucket, key, &upload).await,
        Err(StorageError::MultipartError(_))
    ));
    backend.delete(bucket, key).await.unwrap();

    let aborted = backend.init_multipart(bucket, key, None).await.unwrap();
    backend
        .upload_part(bucket, key, &aborted, 1, suffix)
        .await
        .unwrap();
    backend
        .abort_multipart(bucket, key, &aborted)
        .await
        .unwrap();
    backend
        .abort_multipart(bucket, key, &aborted)
        .await
        .unwrap();
    assert!(!backend.exists(bucket, key).await.unwrap());
    assert!(matches!(
        backend.list_parts(bucket, key, &aborted).await,
        Err(StorageError::MultipartError(_))
    ));
    assert!(matches!(
        backend.upload_part(bucket, key, &aborted, 1, vec![1]).await,
        Err(StorageError::MultipartError(_))
    ));
    assert!(matches!(
        backend
            .complete_multipart(bucket, key, &aborted, vec![first])
            .await,
        Err(StorageError::MultipartError(_))
    ));
}
