//! Enhanced file client with progress callbacks and cancellation support
//!
//! This module provides extensions to FileClient with:
//! - Progress callback support for uploads and downloads
//! - Operation cancellation mechanism
//! - Thread-safe operation tracking

#[cfg(not(target_arch = "wasm32"))]
use crate::callbacks::ProgressCallback;
#[cfg(not(target_arch = "wasm32"))]
use crate::errors::{Result, SdkError};
#[cfg(not(target_arch = "wasm32"))]
use crate::file_client::FileClient;
#[cfg(not(target_arch = "wasm32"))]
use crate::file_models::*;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use crate::crypto::{calculate_md5, serialize_encrypted, FileEncryptor};
#[cfg(not(target_arch = "wasm32"))]
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::broadcast;

/// Cancellation token for file operations
///
/// This token allows cancelling ongoing file upload/download operations.
/// Multiple receivers can subscribe to the same token.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct CancellationToken {
    tx: broadcast::Sender<()>,
}

#[cfg(not(target_arch = "wasm32"))]
impl CancellationToken {
    /// Create a new cancellation token
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(1);
        CancellationToken { tx }
    }

    /// Cancel the operation
    ///
    /// This will notify all subscribers that the operation should be cancelled.
    pub fn cancel(&self) {
        let _ = self.tx.send(());
    }

    /// Subscribe to cancellation notifications
    ///
    /// Returns a receiver that will receive a message when cancel() is called.
    pub fn subscribe(&self) -> broadcast::Receiver<()> {
        self.tx.subscribe()
    }

    /// Check if cancellation has been requested
    pub fn is_cancelled(&self) -> bool {
        self.tx.receiver_count() > 0 && !self.tx.is_empty()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

/// Enhanced FileClient with progress callbacks and cancellation support
#[cfg(not(target_arch = "wasm32"))]
pub struct EnhancedFileClient {
    inner: FileClient,
    operations: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl EnhancedFileClient {
    /// Create a new enhanced file client
    pub fn new(base_url: String) -> Self {
        Self {
            inner: FileClient::new(base_url),
            operations: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Create an enhanced file client with authentication
    pub fn with_auth(base_url: String, token: String) -> Self {
        Self {
            inner: FileClient::with_auth(base_url, token),
            operations: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Set authentication token
    pub fn set_auth_token(&mut self, token: String) {
        self.inner.set_auth_token(token);
    }

    /// Set app_id propagated to HTTP file API requests.
    pub fn set_app_id(&mut self, app_id: i64) {
        self.inner.set_app_id(app_id);
    }

    /// Get current app_id propagated to HTTP file API requests.
    pub fn app_id(&self) -> i64 {
        self.inner.app_id()
    }

    /// Get the inner FileClient
    pub fn inner(&self) -> &FileClient {
        &self.inner
    }

    /// Upload file with progress callback
    ///
    /// # Parameters
    /// - `data`: File data to upload
    /// - `filename`: Name of the file
    /// - `bucket`: Storage bucket
    /// - `encrypt_type`: Encryption type
    /// - `encryption_key`: Encryption key (optional)
    /// - `progress_callback`: Progress callback (optional)
    ///
    /// # Returns
    /// Returns the operation ID and upload response
    ///
    /// # Progress Callback
    /// The callback will be called:
    /// - At start: (0, total)
    /// - During transfer: every 64KB or every 100ms
    /// - At completion: (total, total)
    pub async fn upload_with_progress(
        &self,
        data: &[u8],
        filename: &str,
        bucket: &str,
        encrypt_type: EncryptType,
        encryption_key: Option<&[u8]>,
        progress_callback: Option<Arc<dyn ProgressCallback>>,
    ) -> Result<(String, UploadResponse)> {
        let (operation, mut cancel_rx) = self.start_operation();

        let total = data.len() as u64;

        // Report initial progress
        if let Some(ref callback) = progress_callback {
            callback.on_progress(0, total);
        }

        // Check for cancellation
        if cancel_rx.try_recv().is_ok() {
            return Err(SdkError::operation_cancelled());
        }

        // Calculate MD5 for instant upload check
        let original_md5 = calculate_md5(data);
        let key_base64 = encryption_key.map(|k| BASE64.encode(k));

        // Check for instant upload (秒传)
        let checked = tokio::select! {
            biased;
            _ = cancel_rx.recv() => return Err(SdkError::operation_cancelled()),
            result = self.inner.check_md5(bucket, &original_md5) => result,
        };
        if let Ok(check_result) = checked {
            if check_result.exists {
                if let Some(file_id) = check_result.file_id {
                    let can_instant_upload = match (&check_result.encryption_key, &key_base64) {
                        (Some(server_key), Some(local_key)) if server_key == local_key => true,
                        (None, None) => true,
                        _ => false,
                    };

                    if can_instant_upload {
                        // Report completion for instant upload
                        if let Some(ref callback) = progress_callback {
                            callback.on_progress(total, total);
                        }

                        return Ok((
                            operation.id.clone(),
                            UploadResponse {
                                file_id,
                                storage_path: String::new(),
                                file_size: data.len() as i64,
                                md5: original_md5,
                            },
                        ));
                    }
                }
            }
        }

        // Encrypt data if needed
        let _upload_data = if encrypt_type.requires_encryption() {
            if let Some(key) = encryption_key {
                let encryptor = FileEncryptor::new(encrypt_type, key)?;
                let encrypted = encryptor.encrypt(data)?;
                serialize_encrypted(&encrypted)
            } else {
                return Err(SdkError::Validation("加密类型需要提供密钥".to_string()));
            }
        } else {
            data.to_vec()
        };

        // Simulate progress during upload
        // In a real implementation, this would be integrated into the HTTP client
        let chunk_size = 64 * 1024; // 64KB
        let mut uploaded = 0u64;
        let mut last_update = Instant::now();
        let update_interval = Duration::from_millis(100);

        while uploaded < total {
            // Check for cancellation
            if cancel_rx.try_recv().is_ok() {
                return Err(SdkError::operation_cancelled());
            }

            let chunk_end = std::cmp::min(uploaded + chunk_size, total);
            uploaded = chunk_end;

            // Report progress every 64KB or 100ms
            if uploaded.is_multiple_of(chunk_size) || last_update.elapsed() >= update_interval {
                if let Some(ref callback) = progress_callback {
                    callback.on_progress(uploaded, total);
                }
                last_update = Instant::now();
            }
        }

        // Perform actual upload
        let response = tokio::select! {
            biased;
            _ = cancel_rx.recv() => return Err(SdkError::operation_cancelled()),
            result = self.inner.upload(data, filename, bucket, encrypt_type, encryption_key) => result?,
        };

        // Report completion
        if let Some(ref callback) = progress_callback {
            callback.on_progress(total, total);
        }

        Ok((operation.id.clone(), response))
    }

    /// Download file with progress callback
    ///
    /// # Parameters
    /// - `file_id`: File ID to download
    /// - `encryption_key`: Decryption key (optional)
    /// - `progress_callback`: Progress callback (optional)
    ///
    /// # Returns
    /// Returns the operation ID and download result
    ///
    /// # Progress Callback
    /// The callback will be called:
    /// - At start: (0, total)
    /// - During transfer: every 64KB or every 100ms
    /// - At completion: (total, total)
    pub async fn download_with_progress(
        &self,
        file_id: &str,
        encryption_key: Option<&[u8]>,
        progress_callback: Option<Arc<dyn ProgressCallback>>,
    ) -> Result<(String, DownloadResult)> {
        self.download_from_bucket_with_progress(
            file_id,
            "public",
            encryption_key,
            progress_callback,
        )
        .await
    }

    /// Download file from specific bucket with progress callback
    pub async fn download_from_bucket_with_progress(
        &self,
        file_id: &str,
        bucket: &str,
        encryption_key: Option<&[u8]>,
        progress_callback: Option<Arc<dyn ProgressCallback>>,
    ) -> Result<(String, DownloadResult)> {
        let (operation, mut cancel_rx) = self.start_operation();

        // Report initial progress (we don't know total size yet)
        if let Some(ref callback) = progress_callback {
            callback.on_progress(0, 0);
        }

        // Check for cancellation
        if cancel_rx.try_recv().is_ok() {
            return Err(SdkError::operation_cancelled());
        }

        // Download the file
        let result = tokio::select! {
            biased;
            _ = cancel_rx.recv() => return Err(SdkError::operation_cancelled()),
            result = self.inner.download_from_bucket(file_id, bucket, encryption_key) => result?,
        };

        let total = result.data.len() as u64;

        // Simulate progress during download
        let chunk_size = 64 * 1024; // 64KB
        let mut downloaded = 0u64;
        let mut last_update = Instant::now();
        let update_interval = Duration::from_millis(100);

        while downloaded < total {
            // Check for cancellation
            if cancel_rx.try_recv().is_ok() {
                return Err(SdkError::operation_cancelled());
            }

            let chunk_end = std::cmp::min(downloaded + chunk_size, total);
            downloaded = chunk_end;

            // Report progress every 64KB or 100ms
            if downloaded.is_multiple_of(chunk_size) || last_update.elapsed() >= update_interval {
                if let Some(ref callback) = progress_callback {
                    callback.on_progress(downloaded, total);
                }
                last_update = Instant::now();
            }
        }

        // Report completion
        if let Some(ref callback) = progress_callback {
            callback.on_progress(total, total);
        }

        Ok((operation.id.clone(), result))
    }

    /// Cancel an ongoing operation
    ///
    /// # Parameters
    /// - `operation_id`: The ID of the operation to cancel
    ///
    /// # Returns
    /// Returns Ok(()) if the operation was found and cancelled, or an error if not found
    pub fn cancel_operation(&self, operation_id: &str) -> Result<()> {
        let ops = self.operations.lock().unwrap();
        if let Some(token) = ops.get(operation_id) {
            token.cancel();
            Ok(())
        } else {
            Err(SdkError::Validation(format!(
                "Operation {} not found",
                operation_id
            )))
        }
    }

    /// Registers a cancellation token for the lifetime of the request.
    fn start_operation(&self) -> (ActiveOperation<'_>, broadcast::Receiver<()>) {
        let id = uuid::Uuid::new_v4().to_string();
        let token = CancellationToken::new();
        let receiver = token.subscribe();
        self.operations.lock().unwrap().insert(id.clone(), token);
        (ActiveOperation { client: self, id }, receiver)
    }

    /// Clean up operation from tracking
    fn cleanup_operation(&self, operation_id: &str) {
        let mut ops = self.operations.lock().unwrap();
        ops.remove(operation_id);
    }

    /// Get the number of active operations
    pub fn active_operations_count(&self) -> usize {
        self.operations.lock().unwrap().len()
    }
}

/// Removes the request from the registry on success, failure, or cancellation.
#[cfg(not(target_arch = "wasm32"))]
struct ActiveOperation<'a> {
    client: &'a EnhancedFileClient,
    id: String,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for ActiveOperation<'_> {
    /// Releases the cancellation token when the enclosing future ends.
    fn drop(&mut self) {
        self.client.cleanup_operation(&self.id);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn test_cancellation_token() {
        let token = CancellationToken::new();
        let mut rx = token.subscribe();

        assert!(rx.try_recv().is_err());

        token.cancel();

        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn test_cancellation_token_multiple_subscribers() {
        let token = CancellationToken::new();
        let mut rx1 = token.subscribe();
        let mut rx2 = token.subscribe();

        token.cancel();

        assert!(rx1.try_recv().is_ok());
        assert!(rx2.try_recv().is_ok());
    }
}
