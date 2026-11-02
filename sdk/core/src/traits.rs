//! Core trait definitions for the Owl SDK
//!
//! This module defines the core traits and interfaces that components
//! must implement to work with the SDK.

use crate::SdkResult;
use async_trait::async_trait;
use bytes::Bytes;
use serde::{Deserialize, Serialize};

/// Authentication trait for managing user authentication
#[async_trait]
pub trait Authentication: Send + Sync {
    /// Login with username and password
    async fn login(&self, username: &str, password: &str) -> SdkResult<()>;

    /// Logout and clear authentication state
    async fn logout(&self) -> SdkResult<()>;

    /// Get the current authentication token
    async fn get_token(&self) -> Option<String>;

    /// Check if the user is currently authenticated
    async fn is_authenticated(&self) -> bool;

    /// Refresh the authentication token
    async fn refresh_token(&self) -> SdkResult<()>;

    /// Get authorization header value for HTTP requests
    async fn get_auth_header(&self) -> SdkResult<String>;
}

/// Progress callback trait for tracking operation progress
pub trait ProgressCallback: Send + Sync {
    /// Called when progress is updated
    fn on_progress(&self, current: u64, total: u64);
}

/// File operations trait for file management
#[async_trait]
pub trait FileOperations: Send + Sync {
    /// Upload a file with optional progress tracking
    async fn upload_with_progress<P>(
        &self,
        file_data: Bytes,
        filename: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<String>
    where
        P: ProgressCallback + 'static;

    /// Download a file with optional progress tracking
    async fn download_with_progress<P>(
        &self,
        file_id: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<Bytes>
    where
        P: ProgressCallback + 'static;

    /// Cancel an ongoing operation
    async fn cancel_operation(&self, operation_id: &str) -> SdkResult<()>;
}

/// Advanced file management trait
#[async_trait]
pub trait FileManagement: FileOperations {
    /// Upload a large file with chunking support
    async fn upload_large_file<P>(
        &self,
        file_data: Bytes,
        filename: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<String>
    where
        P: ProgressCallback + 'static;

    /// Download a file with caching
    async fn download_file<P>(
        &self,
        file_id: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<Bytes>
    where
        P: ProgressCallback + 'static;

    /// Resume an interrupted upload
    async fn resume_upload<P>(
        &self,
        upload_id: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<()>
    where
        P: ProgressCallback + 'static;

    /// Clear the file cache
    async fn clear_cache(&mut self) -> SdkResult<()>;

    /// Get current cache size in bytes
    async fn get_cache_size(&self) -> u64;
}

/// Message structure for messaging operations
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub id: String,
    pub content: String,
    pub sender: String,
    pub recipient: String,
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

/// Connection state for messaging
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionState {
    Connected,
    Disconnected,
    Connecting,
    Reconnecting,
}

/// Message listener trait for receiving messages
pub trait MessageListener: Send + Sync {
    /// Called when a new message is received
    fn on_message(&self, message: Message);
}

/// Connection state listener trait
pub trait ConnectionStateListener: Send + Sync {
    /// Called when connection state changes
    fn on_state_change(&self, state: ConnectionState);
}

/// Messaging operations trait
#[async_trait]
pub trait MessagingOperations: Send + Sync {
    /// Set message listener
    async fn set_message_listener<L>(&self, listener: Option<L>)
    where
        L: MessageListener + 'static;

    /// Set connection state listener
    async fn set_connection_state_listener<L>(&self, listener: Option<L>)
    where
        L: ConnectionStateListener + 'static;

    /// Send a message
    async fn send_message(&self, content: &str, recipient: &str) -> SdkResult<()>;

    /// Get message history
    async fn get_message_history(&self, limit: u32) -> SdkResult<Vec<Message>>;

    /// Connect to the messaging service
    async fn connect(&self) -> SdkResult<()>;

    /// Disconnect from the messaging service
    async fn disconnect(&mut self) -> SdkResult<()>;

    /// Get current connection state
    async fn get_connection_state(&self) -> ConnectionState;
}

/// Storage operations trait
#[async_trait]
pub trait StorageOperations: Send + Sync {
    /// Get a value by key
    async fn get(&self, key: &str) -> SdkResult<Option<Vec<u8>>>;

    /// Set a value by key
    async fn set(&self, key: &str, value: Vec<u8>) -> SdkResult<()>;

    /// Delete a value by key
    async fn delete(&self, key: &str) -> SdkResult<()>;

    /// Check if a key exists
    async fn exists(&self, key: &str) -> SdkResult<bool>;

    /// List all keys with optional prefix
    async fn list_keys(&self, prefix: Option<&str>) -> SdkResult<Vec<String>>;

    /// Clear all data
    async fn clear(&self) -> SdkResult<()>;

    /// Get storage size in bytes
    async fn size(&self) -> SdkResult<u64>;
}

/// Typed storage operations trait
#[async_trait]
pub trait TypedStorageOperations: StorageOperations {
    /// Get a typed value by key
    async fn get_typed<T>(&self, key: &str) -> SdkResult<Option<T>>
    where
        T: for<'de> Deserialize<'de> + Send;

    /// Set a typed value by key
    async fn set_typed<T>(&self, key: &str, value: &T) -> SdkResult<()>
    where
        T: Serialize + Send + Sync;
}

/// Configuration trait for SDK configuration
pub trait Configuration: Send + Sync {
    /// Validate the configuration
    fn validate(&self) -> SdkResult<()>;

    /// Get the API endpoint
    fn api_endpoint(&self) -> &str;

    /// Get the storage path
    fn storage_path(&self) -> Option<&str>;

    /// Get the cache size limit
    fn cache_size_limit(&self) -> u64;

    /// Get the chunk size
    fn chunk_size(&self) -> u32;

    /// Check if auto retry is enabled
    fn enable_auto_retry(&self) -> bool;
}

/// SDK client trait that provides access to all functionality
#[async_trait]
pub trait SdkClientOperations: Send + Sync {
    /// Initialize the SDK client
    async fn initialize(&mut self) -> SdkResult<()>;

    /// Check if the SDK is ready for use
    fn is_ready(&self) -> bool;

    /// Shutdown the SDK and clean up resources
    async fn shutdown(&mut self) -> SdkResult<()>;
}

/// Error handling trait for consistent error management
pub trait ErrorHandling {
    /// Check if an error is retryable
    fn is_retryable(&self) -> bool;

    /// Get the error category for logging/metrics
    fn category(&self) -> &'static str;

    /// Convert to a user-friendly error message
    fn user_message(&self) -> String;
}

/// Logging trait for structured logging
pub trait Logging: Send + Sync {
    /// Log a trace message
    fn trace(&self, message: &str, fields: Option<&[(&str, &dyn std::fmt::Display)]>);

    /// Log a debug message
    fn debug(&self, message: &str, fields: Option<&[(&str, &dyn std::fmt::Display)]>);

    /// Log an info message
    fn info(&self, message: &str, fields: Option<&[(&str, &dyn std::fmt::Display)]>);

    /// Log a warning message
    fn warn(&self, message: &str, fields: Option<&[(&str, &dyn std::fmt::Display)]>);

    /// Log an error message
    fn error(&self, message: &str, fields: Option<&[(&str, &dyn std::fmt::Display)]>);
}

/// Default logging implementation using tracing
pub struct TracingLogger;

impl Logging for TracingLogger {
    fn trace(&self, message: &str, fields: Option<&[(&str, &dyn std::fmt::Display)]>) {
        if let Some(fields) = fields {
            let span = tracing::trace_span!("sdk_operation");
            let _enter = span.enter();
            for (key, value) in fields {
                tracing::trace!(%key, %value, "{}", message);
            }
        } else {
            tracing::trace!("{}", message);
        }
    }

    fn debug(&self, message: &str, fields: Option<&[(&str, &dyn std::fmt::Display)]>) {
        if let Some(fields) = fields {
            let span = tracing::debug_span!("sdk_operation");
            let _enter = span.enter();
            for (key, value) in fields {
                tracing::debug!(%key, %value, "{}", message);
            }
        } else {
            tracing::debug!("{}", message);
        }
    }

    fn info(&self, message: &str, fields: Option<&[(&str, &dyn std::fmt::Display)]>) {
        if let Some(fields) = fields {
            let span = tracing::info_span!("sdk_operation");
            let _enter = span.enter();
            for (key, value) in fields {
                tracing::info!(%key, %value, "{}", message);
            }
        } else {
            tracing::info!("{}", message);
        }
    }

    fn warn(&self, message: &str, fields: Option<&[(&str, &dyn std::fmt::Display)]>) {
        if let Some(fields) = fields {
            let span = tracing::warn_span!("sdk_operation");
            let _enter = span.enter();
            for (key, value) in fields {
                tracing::warn!(%key, %value, "{}", message);
            }
        } else {
            tracing::warn!("{}", message);
        }
    }

    fn error(&self, message: &str, fields: Option<&[(&str, &dyn std::fmt::Display)]>) {
        if let Some(fields) = fields {
            let span = tracing::error_span!("sdk_operation");
            let _enter = span.enter();
            for (key, value) in fields {
                tracing::error!(%key, %value, "{}", message);
            }
        } else {
            tracing::error!("{}", message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_message_creation() {
        let message = Message {
            id: "test-id".to_string(),
            content: "Hello, World!".to_string(),
            sender: "alice".to_string(),
            recipient: "bob".to_string(),
            timestamp: crate::time::utc_now(),
        };

        assert_eq!(message.id, "test-id");
        assert_eq!(message.content, "Hello, World!");
        assert_eq!(message.sender, "alice");
        assert_eq!(message.recipient, "bob");
    }

    #[test]
    fn test_connection_state() {
        assert_eq!(ConnectionState::Connected, ConnectionState::Connected);
        assert_ne!(ConnectionState::Connected, ConnectionState::Disconnected);
    }

    #[test]
    fn test_tracing_logger() {
        let logger = TracingLogger;

        // These should not panic
        logger.info("Test message", None);
        logger.debug("Debug message", Some(&[("key", &"value")]));
        logger.error("Error message", Some(&[("error_code", &404)]));
    }
}
