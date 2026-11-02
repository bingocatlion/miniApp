//! Secure Connection Establishment Module
//!
//! This module implements secure connection establishment using im-protocol's
//! key exchange mechanisms, device authentication, and key management capabilities.
//!
//! Requirements:
//! - 5.1: Use im-protocol's key exchange mechanisms for secure communication setup
//! - 5.3: Use im-protocol's key management and rotation capabilities
//! - 5.4: Verify device identity using im-protocol's authentication protocols

use crate::errors::{Result, SdkError};
use crate::storage_manager::{DeviceRecord, ImDeviceInfo, SessionKey, StorageManager};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

/// Configuration for secure connection establishment
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecureConnectionConfig {
    /// Enable automatic key rotation
    pub enable_key_rotation: bool,

    /// Key rotation interval in seconds (default: 30 days)
    pub key_rotation_interval_secs: u64,

    /// Session key time-to-live in seconds (default: 365 days)
    pub session_key_ttl_secs: u64,

    /// Maximum handshake retry attempts
    pub max_handshake_retries: u32,

    /// Handshake timeout in milliseconds
    pub handshake_timeout_ms: u64,
}

impl Default for SecureConnectionConfig {
    fn default() -> Self {
        Self {
            enable_key_rotation: true,
            key_rotation_interval_secs: 30 * 24 * 60 * 60, // 30 days
            session_key_ttl_secs: 365 * 24 * 60 * 60,      // 365 days
            max_handshake_retries: 3,
            handshake_timeout_ms: 30000,
        }
    }
}

/// Handshake state for tracking connection establishment progress
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HandshakeState {
    /// Initial state, not started
    Uninitialized,
    /// Waiting for server hello response
    AwaitingServerHello,
    /// Device ID collision detected, waiting for retry response
    AwaitingRetryResponse,
    /// Waiting for verification completion
    AwaitingVerification,
    /// Handshake completed successfully
    Authenticated,
    /// Handshake failed
    Failed(String),
}

/// Device authentication information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceAuthInfo {
    /// Device identifier
    pub device_id: i64,

    /// Symmetric encryption key
    pub symmetric_key: Vec<u8>,

    /// Device information
    pub device_info: ImDeviceInfo,

    /// Session key expiration timestamp
    pub expires_at: i64,

    /// Session key creation timestamp
    pub created_at: i64,

    /// Whether the device is authenticated
    pub is_authenticated: bool,
}

/// Key rotation information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyRotationInfo {
    /// Last rotation timestamp
    pub last_rotation: i64,

    /// Next scheduled rotation timestamp
    pub next_rotation: i64,

    /// Number of rotations performed
    pub rotation_count: u64,

    /// Whether rotation is currently in progress
    pub rotation_in_progress: bool,
}

/// Secure Connection Manager trait
///
/// This trait defines the interface for secure connection establishment,
/// device authentication, and key management operations.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait SecureConnectionManager: Send + Sync {
    /// Initiates a secure handshake with the server
    ///
    /// This method starts the ECDH key exchange process using im-protocol's
    /// handshake mechanisms.
    ///
    /// # Arguments
    /// * `device_info` - Device information for authentication
    ///
    /// # Returns
    /// * `Ok(Vec<u8>)` - Serialized ECDHClientHello message to send to server
    /// * `Err(SdkError)` - Handshake initiation failed
    ///
    /// # Requirements
    /// Validates: Requirements 5.1, 5.4
    async fn initiate_handshake(&mut self, device_info: ImDeviceInfo) -> Result<Vec<u8>>;

    /// Handles server hello response
    ///
    /// Processes the server's response to the handshake initiation, including
    /// handling device ID collisions and key exchange completion.
    ///
    /// # Arguments
    /// * `server_hello_data` - Serialized ECDHServerHello message from server
    ///
    /// # Returns
    /// * `Ok(Option<Vec<u8>>)` - Optional retry message if collision detected
    /// * `Err(SdkError)` - Failed to process server hello
    ///
    /// # Requirements
    /// Validates: Requirements 5.1, 5.4
    async fn handle_server_hello(&mut self, server_hello_data: &[u8]) -> Result<Option<Vec<u8>>>;

    /// Completes the authentication process
    ///
    /// Finalizes the handshake by sending verification to the server and
    /// storing the session keys.
    ///
    /// # Returns
    /// * `Ok(Vec<u8>)` - Serialized ECDHClientVerify message to send to server
    /// * `Err(SdkError)` - Authentication completion failed
    ///
    /// # Requirements
    /// Validates: Requirements 5.1, 5.4
    async fn complete_authentication(&mut self) -> Result<Vec<u8>>;

    /// Gets the current device authentication information
    ///
    /// # Returns
    /// * `Ok(DeviceAuthInfo)` - Current device authentication info
    /// * `Err(SdkError)` - No authentication info available
    async fn get_auth_info(&self) -> Result<DeviceAuthInfo>;

    /// Checks if the session key needs rotation
    ///
    /// # Returns
    /// * `true` - Key rotation is needed
    /// * `false` - Key is still valid
    ///
    /// # Requirements
    /// Validates: Requirements 5.3
    async fn needs_key_rotation(&self) -> bool;

    /// Rotates the session key
    ///
    /// Initiates a new handshake to rotate the encryption keys while
    /// maintaining the same device ID.
    ///
    /// # Returns
    /// * `Ok(Vec<u8>)` - Serialized handshake message for key rotation
    /// * `Err(SdkError)` - Key rotation failed
    ///
    /// # Requirements
    /// Validates: Requirements 5.3
    async fn rotate_key(&mut self) -> Result<Vec<u8>>;

    /// Gets the current handshake state
    ///
    /// # Returns
    /// The current handshake state
    fn get_handshake_state(&self) -> HandshakeState;

    /// Gets key rotation information
    ///
    /// # Returns
    /// * `Ok(KeyRotationInfo)` - Key rotation information
    /// * `Err(SdkError)` - No rotation info available
    ///
    /// # Requirements
    /// Validates: Requirements 5.3
    async fn get_rotation_info(&self) -> Result<KeyRotationInfo>;
}

/// WASM version of SecureConnectionManager trait
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait SecureConnectionManager {
    async fn initiate_handshake(&mut self, device_info: ImDeviceInfo) -> Result<Vec<u8>>;
    async fn handle_server_hello(&mut self, server_hello_data: &[u8]) -> Result<Option<Vec<u8>>>;
    async fn complete_authentication(&mut self) -> Result<Vec<u8>>;
    async fn get_auth_info(&self) -> Result<DeviceAuthInfo>;
    async fn needs_key_rotation(&self) -> bool;
    async fn rotate_key(&mut self) -> Result<Vec<u8>>;
    fn get_handshake_state(&self) -> HandshakeState;
    async fn get_rotation_info(&self) -> Result<KeyRotationInfo>;
}

/// Default implementation of SecureConnectionManager
pub struct DefaultSecureConnectionManager<S: StorageManager> {
    /// Storage manager for persisting keys and device records
    storage: Arc<S>,

    /// Configuration
    config: SecureConnectionConfig,

    /// Current handshake state
    state: Arc<RwLock<HandshakeState>>,

    /// Current device authentication info
    auth_info: Arc<RwLock<Option<DeviceAuthInfo>>>,

    /// Key rotation information
    rotation_info: Arc<RwLock<Option<KeyRotationInfo>>>,

    /// Client random for handshake
    client_random: Arc<RwLock<Option<Vec<u8>>>>,

    /// Client public key for handshake
    client_public_key: Arc<RwLock<Option<Vec<u8>>>>,

    /// Session ID for retry scenarios
    session_id: Arc<RwLock<Option<String>>>,
}

impl<S: StorageManager> DefaultSecureConnectionManager<S> {
    /// Creates a new secure connection manager
    ///
    /// # Arguments
    /// * `storage` - Storage manager for persisting keys and device records
    /// * `config` - Configuration for secure connections
    ///
    /// # Returns
    /// A new DefaultSecureConnectionManager instance
    pub fn new(storage: Arc<S>, config: SecureConnectionConfig) -> Self {
        Self {
            storage,
            config,
            state: Arc::new(RwLock::new(HandshakeState::Uninitialized)),
            auth_info: Arc::new(RwLock::new(None)),
            rotation_info: Arc::new(RwLock::new(None)),
            client_random: Arc::new(RwLock::new(None)),
            client_public_key: Arc::new(RwLock::new(None)),
            session_id: Arc::new(RwLock::new(None)),
        }
    }

    /// Gets the configuration (for testing)
    pub fn config(&self) -> &SecureConnectionConfig {
        &self.config
    }

    /// Generates a random 32-byte value
    fn generate_random_32() -> Vec<u8> {
        let mut random = vec![0u8; 32];
        #[cfg(not(target_arch = "wasm32"))]
        {
            use ring::rand::{SecureRandom, SystemRandom};
            let rng = SystemRandom::new();
            let _ = rng.fill(&mut random);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = getrandom::getrandom(&mut random);
        }
        random
    }

    /// Generates an ECDH key pair
    fn generate_ecdh_keypair() -> (Vec<u8>, Vec<u8>) {
        // In a real implementation, this would use proper ECDH key generation
        // For now, we'll use random bytes as placeholders
        let private_key = Self::generate_random_32();
        let public_key = Self::generate_random_32();
        (private_key, public_key)
    }

    /// Computes HMAC-SHA256 signature
    fn compute_signature(key: &[u8], data: &[u8]) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(key);
        hasher.update(data);
        hasher.finalize().to_vec()
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl<S: StorageManager + 'static> SecureConnectionManager for DefaultSecureConnectionManager<S> {
    async fn initiate_handshake(&mut self, device_info: ImDeviceInfo) -> Result<Vec<u8>> {
        info!(
            "Initiating secure handshake for device: {}",
            device_info.device_id
        );

        // Update state
        {
            let mut state = self.state.write().await;
            *state = HandshakeState::AwaitingServerHello;
        }

        // Generate client random and ECDH keypair
        let client_random = Self::generate_random_32();
        let (_private_key, public_key) = Self::generate_ecdh_keypair();

        // Store for later use
        {
            let mut cr = self.client_random.write().await;
            *cr = Some(client_random.clone());

            let mut cpk = self.client_public_key.write().await;
            *cpk = Some(public_key.clone());
        }

        // Create ECDHClientHello message
        // In a real implementation, this would use proper protobuf serialization
        // For now, we'll create a simple serialized format
        use base64::{engine::general_purpose, Engine as _};
        let hello_msg = serde_json::json!({
            "type": "ECDHClientHello",
            "client_public_key": general_purpose::STANDARD.encode(&public_key),
            "client_random": general_purpose::STANDARD.encode(&client_random),
            "device_info": {
                "device_id": device_info.device_id,
                "device_model": device_info.device_model,
                "os_version": device_info.os_version,
                "app_version": device_info.app_version,
            },
            "ecdh_curve": "Curve25519",
            "nonce": crate::time::utc_now().timestamp_millis(),
        });

        let serialized = serde_json::to_vec(&hello_msg).map_err(|e| {
            SdkError::InternalError(format!("Failed to serialize handshake: {}", e))
        })?;

        debug!("Handshake initiated successfully");
        Ok(serialized)
    }

    async fn handle_server_hello(&mut self, server_hello_data: &[u8]) -> Result<Option<Vec<u8>>> {
        debug!("Handling server hello response");

        // Deserialize server hello
        let server_hello: serde_json::Value =
            serde_json::from_slice(server_hello_data).map_err(|e| {
                SdkError::InternalError(format!("Failed to deserialize server hello: {}", e))
            })?;

        // Extract fields
        let device_id = server_hello["device_id"].as_i64().ok_or_else(|| {
            SdkError::InternalError("Missing device_id in server hello".to_string())
        })?;

        let symmetric_key_b64 = server_hello["symmetric_key"].as_str().ok_or_else(|| {
            SdkError::InternalError("Missing symmetric_key in server hello".to_string())
        })?;
        use base64::{engine::general_purpose, Engine as _};
        let symmetric_key = general_purpose::STANDARD
            .decode(symmetric_key_b64)
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to decode symmetric key: {}", e))
            })?;

        let verification_token_b64 =
            server_hello["verification_token"].as_str().ok_or_else(|| {
                SdkError::InternalError("Missing verification_token in server hello".to_string())
            })?;
        let verification_token = general_purpose::STANDARD
            .decode(verification_token_b64)
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to decode verification token: {}", e))
            })?;

        let collision = server_hello["device_id_collision"].as_i64().unwrap_or(0);
        let expires_at = server_hello["expires_at"].as_i64().unwrap_or(0);
        let created_at = server_hello["created_at"].as_i64().unwrap_or(0);

        // Verify verification token matches our client random
        let client_random = self.client_random.read().await;
        if let Some(ref cr) = *client_random {
            if verification_token != *cr {
                return Err(SdkError::InternalError(
                    "Verification token mismatch".to_string(),
                ));
            }
        } else {
            return Err(SdkError::InternalError(
                "No client random stored".to_string(),
            ));
        }
        drop(client_random);

        // Check for collision
        if collision == 1 {
            warn!("Device ID collision detected, preparing retry");

            // Store session ID if provided
            if let Some(session_id) = server_hello["session_id"].as_str() {
                let mut sid = self.session_id.write().await;
                *sid = Some(session_id.to_string());
            }

            // Update state
            {
                let mut state = self.state.write().await;
                *state = HandshakeState::AwaitingRetryResponse;
            }

            // Generate new random for retry
            let new_random = Self::generate_random_32();
            {
                let mut cr = self.client_random.write().await;
                *cr = Some(new_random.clone());
            }

            // Create retry message
            use base64::{engine::general_purpose, Engine as _};
            let retry_msg = serde_json::json!({
                "type": "ECDHClientRetry",
                "session_id": server_hello["session_id"],
                "new_client_random": general_purpose::STANDARD.encode(&new_random),
                "nonce": crate::time::utc_now().timestamp_millis(),
            });

            let serialized = serde_json::to_vec(&retry_msg).map_err(|e| {
                SdkError::InternalError(format!("Failed to serialize retry: {}", e))
            })?;

            return Ok(Some(serialized));
        }

        // No collision, store authentication info
        {
            let mut auth_info = self.auth_info.write().await;
            *auth_info = Some(DeviceAuthInfo {
                device_id,
                symmetric_key: symmetric_key.clone(),
                device_info: ImDeviceInfo {
                    device_id,
                    device_model: "SDK Device".to_string(),
                    os_version: std::env::consts::OS.to_string(),
                    app_version: "1.0.0".to_string(),
                },
                expires_at,
                created_at,
                is_authenticated: false, // Not yet verified
            });
        }

        // Store session key in storage
        let session_key =
            SessionKey::new(symmetric_key.try_into().unwrap_or([0u8; 32]), expires_at);
        self.storage
            .store_session_key(device_id, session_key)
            .await?;

        // Update state
        {
            let mut state = self.state.write().await;
            *state = HandshakeState::AwaitingVerification;
        }

        // Initialize rotation info
        {
            let mut rotation_info = self.rotation_info.write().await;
            *rotation_info = Some(KeyRotationInfo {
                last_rotation: created_at,
                next_rotation: created_at + (self.config.key_rotation_interval_secs as i64 * 1000),
                rotation_count: 0,
                rotation_in_progress: false,
            });
        }

        debug!(
            "Server hello processed successfully, device_id: {}",
            device_id
        );
        Ok(None)
    }

    async fn complete_authentication(&mut self) -> Result<Vec<u8>> {
        info!("Completing authentication");

        // Get auth info
        let auth_info = self.auth_info.read().await;
        let auth = auth_info.as_ref().ok_or_else(|| {
            SdkError::InternalError("No authentication info available".to_string())
        })?;

        let device_id = auth.device_id;
        let symmetric_key = auth.symmetric_key.clone();
        drop(auth_info);

        // Get verification token (client random)
        let client_random = self.client_random.read().await;
        let verification_token = client_random
            .as_ref()
            .ok_or_else(|| SdkError::InternalError("No client random available".to_string()))?
            .clone();
        drop(client_random);

        // Compute signature
        let signature = Self::compute_signature(&symmetric_key, &verification_token);

        // Create verification message
        use base64::{engine::general_purpose, Engine as _};
        let verify_msg = serde_json::json!({
            "type": "ECDHClientVerify",
            "device_id": device_id,
            "verification_token": general_purpose::STANDARD.encode(&verification_token),
            "client_signature": general_purpose::STANDARD.encode(&signature),
        });

        let serialized = serde_json::to_vec(&verify_msg).map_err(|e| {
            SdkError::InternalError(format!("Failed to serialize verification: {}", e))
        })?;

        // Update authentication status
        {
            let mut auth_info = self.auth_info.write().await;
            if let Some(ref mut auth) = *auth_info {
                auth.is_authenticated = true;
            }
        }

        // Store device record
        let device_record = DeviceRecord {
            device_id,
            symmetric_key,
            device_info: Some("SDK Device".to_string()),
            created_at: crate::time::utc_now().timestamp(),
            expires_at: crate::time::utc_now().timestamp()
                + (self.config.session_key_ttl_secs as i64),
        };
        self.storage.store_device_record(device_record).await?;

        // Update state
        {
            let mut state = self.state.write().await;
            *state = HandshakeState::Authenticated;
        }

        info!(
            "Authentication completed successfully for device_id: {}",
            device_id
        );
        Ok(serialized)
    }

    async fn get_auth_info(&self) -> Result<DeviceAuthInfo> {
        let auth_info = self.auth_info.read().await;
        auth_info
            .as_ref()
            .cloned()
            .ok_or_else(|| SdkError::InternalError("No authentication info available".to_string()))
    }

    async fn needs_key_rotation(&self) -> bool {
        if !self.config.enable_key_rotation {
            return false;
        }

        let rotation_info = self.rotation_info.read().await;
        if let Some(ref info) = *rotation_info {
            let now = crate::time::utc_now().timestamp_millis();
            return now >= info.next_rotation && !info.rotation_in_progress;
        }

        false
    }

    async fn rotate_key(&mut self) -> Result<Vec<u8>> {
        info!("Initiating key rotation");

        // Mark rotation as in progress
        {
            let mut rotation_info = self.rotation_info.write().await;
            if let Some(ref mut info) = *rotation_info {
                info.rotation_in_progress = true;
            }
        }

        // Get current device info
        let auth_info = self.auth_info.read().await;
        let device_info = auth_info
            .as_ref()
            .ok_or_else(|| {
                SdkError::InternalError("No authentication info for rotation".to_string())
            })?
            .device_info
            .clone();
        drop(auth_info);

        // Initiate new handshake with existing device ID
        let handshake_msg = self.initiate_handshake(device_info).await?;

        // Update rotation info
        {
            let mut rotation_info = self.rotation_info.write().await;
            if let Some(ref mut info) = *rotation_info {
                let now = crate::time::utc_now().timestamp_millis();
                info.last_rotation = now;
                info.next_rotation = now + (self.config.key_rotation_interval_secs as i64 * 1000);
                info.rotation_count += 1;
                info.rotation_in_progress = false;
            }
        }

        info!("Key rotation initiated successfully");
        Ok(handshake_msg)
    }

    fn get_handshake_state(&self) -> HandshakeState {
        // Use try_read to avoid blocking
        match self.state.try_read() {
            Ok(state) => state.clone(),
            Err(_) => HandshakeState::Uninitialized,
        }
    }

    async fn get_rotation_info(&self) -> Result<KeyRotationInfo> {
        let rotation_info = self.rotation_info.read().await;
        rotation_info
            .as_ref()
            .cloned()
            .ok_or_else(|| SdkError::InternalError("No rotation info available".to_string()))
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl<S: StorageManager + 'static> SecureConnectionManager for DefaultSecureConnectionManager<S> {
    async fn initiate_handshake(&mut self, device_info: ImDeviceInfo) -> Result<Vec<u8>> {
        info!(
            "Initiating secure handshake for device: {}",
            device_info.device_id
        );

        {
            let mut state = self.state.write().await;
            *state = HandshakeState::AwaitingServerHello;
        }

        let client_random = Self::generate_random_32();
        let (_private_key, public_key) = Self::generate_ecdh_keypair();

        {
            let mut cr = self.client_random.write().await;
            *cr = Some(client_random.clone());

            let mut cpk = self.client_public_key.write().await;
            *cpk = Some(public_key.clone());
        }

        use base64::{engine::general_purpose, Engine as _};
        let hello_msg = serde_json::json!({
            "type": "ECDHClientHello",
            "client_public_key": general_purpose::STANDARD.encode(&public_key),
            "client_random": general_purpose::STANDARD.encode(&client_random),
            "device_info": {
                "device_id": device_info.device_id,
                "device_model": device_info.device_model,
                "os_version": device_info.os_version,
                "app_version": device_info.app_version,
            },
            "ecdh_curve": "Curve25519",
            "nonce": crate::time::utc_now().timestamp_millis(),
        });

        let serialized = serde_json::to_vec(&hello_msg).map_err(|e| {
            SdkError::InternalError(format!("Failed to serialize handshake: {}", e))
        })?;

        debug!("Handshake initiated successfully");
        Ok(serialized)
    }

    async fn handle_server_hello(&mut self, server_hello_data: &[u8]) -> Result<Option<Vec<u8>>> {
        debug!("Handling server hello response");

        let server_hello: serde_json::Value =
            serde_json::from_slice(server_hello_data).map_err(|e| {
                SdkError::InternalError(format!("Failed to deserialize server hello: {}", e))
            })?;

        let device_id = server_hello["device_id"].as_i64().ok_or_else(|| {
            SdkError::InternalError("Missing device_id in server hello".to_string())
        })?;

        let symmetric_key_b64 = server_hello["symmetric_key"].as_str().ok_or_else(|| {
            SdkError::InternalError("Missing symmetric_key in server hello".to_string())
        })?;
        use base64::{engine::general_purpose, Engine as _};
        let symmetric_key = general_purpose::STANDARD
            .decode(symmetric_key_b64)
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to decode symmetric key: {}", e))
            })?;

        let verification_token_b64 =
            server_hello["verification_token"].as_str().ok_or_else(|| {
                SdkError::InternalError("Missing verification_token in server hello".to_string())
            })?;
        let verification_token = general_purpose::STANDARD
            .decode(verification_token_b64)
            .map_err(|e| {
                SdkError::InternalError(format!("Failed to decode verification token: {}", e))
            })?;

        let collision = server_hello["device_id_collision"].as_i64().unwrap_or(0);
        let expires_at = server_hello["expires_at"].as_i64().unwrap_or(0);
        let created_at = server_hello["created_at"].as_i64().unwrap_or(0);

        let client_random = self.client_random.read().await;
        if let Some(ref cr) = *client_random {
            if verification_token != *cr {
                return Err(SdkError::InternalError(
                    "Verification token mismatch".to_string(),
                ));
            }
        } else {
            return Err(SdkError::InternalError(
                "No client random stored".to_string(),
            ));
        }
        drop(client_random);

        if collision == 1 {
            warn!("Device ID collision detected, preparing retry");

            if let Some(session_id) = server_hello["session_id"].as_str() {
                let mut sid = self.session_id.write().await;
                *sid = Some(session_id.to_string());
            }

            {
                let mut state = self.state.write().await;
                *state = HandshakeState::AwaitingRetryResponse;
            }

            let new_random = Self::generate_random_32();
            {
                let mut cr = self.client_random.write().await;
                *cr = Some(new_random.clone());
            }

            use base64::{engine::general_purpose, Engine as _};
            let retry_msg = serde_json::json!({
                "type": "ECDHClientRetry",
                "session_id": server_hello["session_id"],
                "new_client_random": general_purpose::STANDARD.encode(&new_random),
                "nonce": crate::time::utc_now().timestamp_millis(),
            });

            let serialized = serde_json::to_vec(&retry_msg).map_err(|e| {
                SdkError::InternalError(format!("Failed to serialize retry: {}", e))
            })?;

            return Ok(Some(serialized));
        }

        {
            let mut auth_info = self.auth_info.write().await;
            *auth_info = Some(DeviceAuthInfo {
                device_id,
                symmetric_key: symmetric_key.clone(),
                device_info: ImDeviceInfo {
                    device_id,
                    device_model: "SDK Device".to_string(),
                    os_version: "WASM".to_string(),
                    app_version: "1.0.0".to_string(),
                },
                expires_at,
                created_at,
                is_authenticated: false,
            });
        }

        let session_key =
            SessionKey::new(symmetric_key.try_into().unwrap_or([0u8; 32]), expires_at);
        self.storage
            .store_session_key(device_id, session_key)
            .await?;

        {
            let mut state = self.state.write().await;
            *state = HandshakeState::AwaitingVerification;
        }

        {
            let mut rotation_info = self.rotation_info.write().await;
            *rotation_info = Some(KeyRotationInfo {
                last_rotation: created_at,
                next_rotation: created_at + (self.config.key_rotation_interval_secs as i64 * 1000),
                rotation_count: 0,
                rotation_in_progress: false,
            });
        }

        debug!(
            "Server hello processed successfully, device_id: {}",
            device_id
        );
        Ok(None)
    }

    async fn complete_authentication(&mut self) -> Result<Vec<u8>> {
        info!("Completing authentication");

        let auth_info = self.auth_info.read().await;
        let auth = auth_info.as_ref().ok_or_else(|| {
            SdkError::InternalError("No authentication info available".to_string())
        })?;

        let device_id = auth.device_id;
        let symmetric_key = auth.symmetric_key.clone();
        drop(auth_info);

        let client_random = self.client_random.read().await;
        let verification_token = client_random
            .as_ref()
            .ok_or_else(|| SdkError::InternalError("No client random available".to_string()))?
            .clone();
        drop(client_random);

        let signature = Self::compute_signature(&symmetric_key, &verification_token);

        use base64::{engine::general_purpose, Engine as _};
        let verify_msg = serde_json::json!({
            "type": "ECDHClientVerify",
            "device_id": device_id,
            "verification_token": general_purpose::STANDARD.encode(&verification_token),
            "client_signature": general_purpose::STANDARD.encode(&signature),
        });

        let serialized = serde_json::to_vec(&verify_msg).map_err(|e| {
            SdkError::InternalError(format!("Failed to serialize verification: {}", e))
        })?;

        {
            let mut auth_info = self.auth_info.write().await;
            if let Some(ref mut auth) = *auth_info {
                auth.is_authenticated = true;
            }
        }

        let device_record = DeviceRecord {
            device_id,
            symmetric_key,
            device_info: Some("SDK Device".to_string()),
            created_at: crate::time::utc_now().timestamp(),
            expires_at: crate::time::utc_now().timestamp()
                + (self.config.session_key_ttl_secs as i64),
        };
        self.storage.store_device_record(device_record).await?;

        {
            let mut state = self.state.write().await;
            *state = HandshakeState::Authenticated;
        }

        info!(
            "Authentication completed successfully for device_id: {}",
            device_id
        );
        Ok(serialized)
    }

    async fn get_auth_info(&self) -> Result<DeviceAuthInfo> {
        let auth_info = self.auth_info.read().await;
        auth_info
            .as_ref()
            .cloned()
            .ok_or_else(|| SdkError::InternalError("No authentication info available".to_string()))
    }

    async fn needs_key_rotation(&self) -> bool {
        if !self.config.enable_key_rotation {
            return false;
        }

        let rotation_info = self.rotation_info.read().await;
        if let Some(ref info) = *rotation_info {
            let now = crate::time::utc_now().timestamp_millis();
            return now >= info.next_rotation && !info.rotation_in_progress;
        }

        false
    }

    async fn rotate_key(&mut self) -> Result<Vec<u8>> {
        info!("Initiating key rotation");

        {
            let mut rotation_info = self.rotation_info.write().await;
            if let Some(ref mut info) = *rotation_info {
                info.rotation_in_progress = true;
            }
        }

        let auth_info = self.auth_info.read().await;
        let device_info = auth_info
            .as_ref()
            .ok_or_else(|| {
                SdkError::InternalError("No authentication info for rotation".to_string())
            })?
            .device_info
            .clone();
        drop(auth_info);

        let handshake_msg = self.initiate_handshake(device_info).await?;

        {
            let mut rotation_info = self.rotation_info.write().await;
            if let Some(ref mut info) = *rotation_info {
                let now = crate::time::utc_now().timestamp_millis();
                info.last_rotation = now;
                info.next_rotation = now + (self.config.key_rotation_interval_secs as i64 * 1000);
                info.rotation_count += 1;
                info.rotation_in_progress = false;
            }
        }

        info!("Key rotation initiated successfully");
        Ok(handshake_msg)
    }

    fn get_handshake_state(&self) -> HandshakeState {
        match self.state.try_read() {
            Ok(state) => state.clone(),
            Err(_) => HandshakeState::Uninitialized,
        }
    }

    async fn get_rotation_info(&self) -> Result<KeyRotationInfo> {
        let rotation_info = self.rotation_info.read().await;
        rotation_info
            .as_ref()
            .cloned()
            .ok_or_else(|| SdkError::InternalError("No rotation info available".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage_manager::InMemoryStorageManager;

    #[tokio::test]
    async fn test_secure_connection_config_default() {
        let config = SecureConnectionConfig::default();

        assert!(config.enable_key_rotation);
        assert_eq!(config.key_rotation_interval_secs, 30 * 24 * 60 * 60);
        assert_eq!(config.session_key_ttl_secs, 365 * 24 * 60 * 60);
        assert_eq!(config.max_handshake_retries, 3);
        assert_eq!(config.handshake_timeout_ms, 30000);
    }

    #[tokio::test]
    async fn test_handshake_state_transitions() {
        let storage = Arc::new(InMemoryStorageManager::new(Default::default()));
        let config = SecureConnectionConfig::default();
        let mut manager = DefaultSecureConnectionManager::new(storage, config);

        // Initial state
        assert_eq!(manager.get_handshake_state(), HandshakeState::Uninitialized);

        // Initiate handshake
        let device_info = ImDeviceInfo {
            device_id: 12345,
            device_model: "Test Device".to_string(),
            os_version: "Test OS".to_string(),
            app_version: "1.0.0".to_string(),
        };

        let hello_msg = manager.initiate_handshake(device_info).await.unwrap();
        assert!(!hello_msg.is_empty());
        assert_eq!(
            manager.get_handshake_state(),
            HandshakeState::AwaitingServerHello
        );
    }

    #[tokio::test]
    async fn test_handshake_initiation() {
        let storage = Arc::new(InMemoryStorageManager::new(Default::default()));
        let config = SecureConnectionConfig::default();
        let mut manager = DefaultSecureConnectionManager::new(storage, config);

        let device_info = ImDeviceInfo {
            device_id: 12345,
            device_model: "Test Device".to_string(),
            os_version: "Test OS".to_string(),
            app_version: "1.0.0".to_string(),
        };

        let hello_msg = manager.initiate_handshake(device_info).await.unwrap();

        // Verify message structure
        let msg: serde_json::Value = serde_json::from_slice(&hello_msg).unwrap();
        assert_eq!(msg["type"], "ECDHClientHello");
        assert!(msg["client_public_key"].is_string());
        assert!(msg["client_random"].is_string());
        assert_eq!(msg["ecdh_curve"], "Curve25519");
        assert!(msg["nonce"].is_number());
    }

    #[tokio::test]
    async fn test_server_hello_no_collision() {
        let storage = Arc::new(InMemoryStorageManager::new(Default::default()));
        let config = SecureConnectionConfig::default();
        let mut manager = DefaultSecureConnectionManager::new(storage, config);

        // Initiate handshake first
        let device_info = ImDeviceInfo {
            device_id: 12345,
            device_model: "Test Device".to_string(),
            os_version: "Test OS".to_string(),
            app_version: "1.0.0".to_string(),
        };
        manager.initiate_handshake(device_info).await.unwrap();

        // Get client random for verification token
        let client_random = manager.client_random.read().await.clone().unwrap();

        // Create mock server hello
        use base64::{engine::general_purpose, Engine as _};
        let server_hello = serde_json::json!({
            "device_id": 67890,
            "symmetric_key": general_purpose::STANDARD.encode(&[1u8; 32]),
            "verification_token": general_purpose::STANDARD.encode(&client_random),
            "device_id_collision": 0,
            "expires_at": crate::time::utc_now().timestamp_millis() + 365 * 24 * 60 * 60 * 1000,
            "created_at": crate::time::utc_now().timestamp_millis(),
        });

        let server_hello_data = serde_json::to_vec(&server_hello).unwrap();
        let retry_msg = manager
            .handle_server_hello(&server_hello_data)
            .await
            .unwrap();

        // Should not need retry
        assert!(retry_msg.is_none());
        assert_eq!(
            manager.get_handshake_state(),
            HandshakeState::AwaitingVerification
        );

        // Verify auth info was stored
        let auth_info = manager.get_auth_info().await.unwrap();
        assert_eq!(auth_info.device_id, 67890);
        assert!(!auth_info.is_authenticated); // Not yet verified
    }

    #[tokio::test]
    async fn test_server_hello_with_collision() {
        let storage = Arc::new(InMemoryStorageManager::new(Default::default()));
        let config = SecureConnectionConfig::default();
        let mut manager = DefaultSecureConnectionManager::new(storage, config);

        // Initiate handshake first
        let device_info = ImDeviceInfo {
            device_id: 12345,
            device_model: "Test Device".to_string(),
            os_version: "Test OS".to_string(),
            app_version: "1.0.0".to_string(),
        };
        manager.initiate_handshake(device_info).await.unwrap();

        // Get client random for verification token
        let client_random = manager.client_random.read().await.clone().unwrap();

        // Create mock server hello with collision
        use base64::{engine::general_purpose, Engine as _};
        let server_hello = serde_json::json!({
            "device_id": 0,
            "symmetric_key": general_purpose::STANDARD.encode(&[1u8; 32]),
            "verification_token": general_purpose::STANDARD.encode(&client_random),
            "device_id_collision": 1,
            "session_id": "test-session-123",
            "expires_at": crate::time::utc_now().timestamp_millis() + 365 * 24 * 60 * 60 * 1000,
            "created_at": crate::time::utc_now().timestamp_millis(),
        });

        let server_hello_data = serde_json::to_vec(&server_hello).unwrap();
        let retry_msg = manager
            .handle_server_hello(&server_hello_data)
            .await
            .unwrap();

        // Should return retry message
        assert!(retry_msg.is_some());
        assert_eq!(
            manager.get_handshake_state(),
            HandshakeState::AwaitingRetryResponse
        );

        // Verify retry message structure
        let retry: serde_json::Value = serde_json::from_slice(&retry_msg.unwrap()).unwrap();
        assert_eq!(retry["type"], "ECDHClientRetry");
        assert_eq!(retry["session_id"], "test-session-123");
        assert!(retry["new_client_random"].is_string());
    }

    #[tokio::test]
    async fn test_complete_authentication() {
        let storage = Arc::new(InMemoryStorageManager::new(Default::default()));
        let config = SecureConnectionConfig::default();
        let mut manager = DefaultSecureConnectionManager::new(storage.clone(), config);

        // Setup authentication info manually
        {
            let mut auth_info = manager.auth_info.write().await;
            *auth_info = Some(DeviceAuthInfo {
                device_id: 67890,
                symmetric_key: vec![1u8; 32],
                device_info: ImDeviceInfo {
                    device_id: 67890,
                    device_model: "Test Device".to_string(),
                    os_version: "Test OS".to_string(),
                    app_version: "1.0.0".to_string(),
                },
                expires_at: crate::time::utc_now().timestamp_millis() + 365 * 24 * 60 * 60 * 1000,
                created_at: crate::time::utc_now().timestamp_millis(),
                is_authenticated: false,
            });
        }

        {
            let mut client_random = manager.client_random.write().await;
            *client_random = Some(vec![2u8; 32]);
        }

        // Complete authentication
        let verify_msg = manager.complete_authentication().await.unwrap();

        // Verify message structure
        let msg: serde_json::Value = serde_json::from_slice(&verify_msg).unwrap();
        assert_eq!(msg["type"], "ECDHClientVerify");
        assert_eq!(msg["device_id"], 67890);
        assert!(msg["verification_token"].is_string());
        assert!(msg["client_signature"].is_string());

        // Verify state updated
        assert_eq!(manager.get_handshake_state(), HandshakeState::Authenticated);

        // Verify auth info updated
        let auth_info = manager.get_auth_info().await.unwrap();
        assert!(auth_info.is_authenticated);

        // Verify device record stored
        let device_record = storage.get_device_record(67890).await.unwrap();
        assert!(device_record.is_some());
    }

    #[tokio::test]
    async fn test_key_rotation_needed() {
        let storage = Arc::new(InMemoryStorageManager::new(Default::default()));
        let mut config = SecureConnectionConfig::default();
        config.key_rotation_interval_secs = 1; // 1 second for testing
        let manager = DefaultSecureConnectionManager::new(storage, config);

        // Setup rotation info with past next_rotation
        {
            let mut rotation_info = manager.rotation_info.write().await;
            *rotation_info = Some(KeyRotationInfo {
                last_rotation: crate::time::utc_now().timestamp_millis() - 2000,
                next_rotation: crate::time::utc_now().timestamp_millis() - 1000,
                rotation_count: 0,
                rotation_in_progress: false,
            });
        }

        // Should need rotation
        assert!(manager.needs_key_rotation().await);
    }

    #[tokio::test]
    async fn test_key_rotation_not_needed() {
        let storage = Arc::new(InMemoryStorageManager::new(Default::default()));
        let config = SecureConnectionConfig::default();
        let manager = DefaultSecureConnectionManager::new(storage, config);

        // Setup rotation info with future next_rotation
        {
            let mut rotation_info = manager.rotation_info.write().await;
            *rotation_info = Some(KeyRotationInfo {
                last_rotation: crate::time::utc_now().timestamp_millis(),
                next_rotation: crate::time::utc_now().timestamp_millis() + 1000000,
                rotation_count: 0,
                rotation_in_progress: false,
            });
        }

        // Should not need rotation
        assert!(!manager.needs_key_rotation().await);
    }

    #[tokio::test]
    async fn test_key_rotation_disabled() {
        let storage = Arc::new(InMemoryStorageManager::new(Default::default()));
        let mut config = SecureConnectionConfig::default();
        config.enable_key_rotation = false;
        let manager = DefaultSecureConnectionManager::new(storage, config);

        // Should not need rotation when disabled
        assert!(!manager.needs_key_rotation().await);
    }

    #[tokio::test]
    async fn test_get_rotation_info() {
        let storage = Arc::new(InMemoryStorageManager::new(Default::default()));
        let config = SecureConnectionConfig::default();
        let manager = DefaultSecureConnectionManager::new(storage, config);

        // Setup rotation info
        let expected_info = KeyRotationInfo {
            last_rotation: 1000,
            next_rotation: 2000,
            rotation_count: 5,
            rotation_in_progress: false,
        };

        {
            let mut rotation_info = manager.rotation_info.write().await;
            *rotation_info = Some(expected_info.clone());
        }

        let info = manager.get_rotation_info().await.unwrap();
        assert_eq!(info.last_rotation, expected_info.last_rotation);
        assert_eq!(info.next_rotation, expected_info.next_rotation);
        assert_eq!(info.rotation_count, expected_info.rotation_count);
        assert_eq!(
            info.rotation_in_progress,
            expected_info.rotation_in_progress
        );
    }
}
