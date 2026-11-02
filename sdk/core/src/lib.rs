//! Owl SDK Core
//!
//! This crate provides the core functionality for the Owl SDK, including
//! authentication, file management, and messaging capabilities.
//!
//! # Features
//!
//! - **Authentication**: Secure user authentication and token management
//! - **File Operations**: Upload, download, and manage files with progress tracking
//! - **Messaging**: Real-time messaging with WebSocket connectivity
//! - **Cross-platform**: Designed to work across multiple platforms via FFI bindings
//! - **Logging**: Comprehensive logging and tracing infrastructure
//! - **Storage**: Pluggable storage backends (SQLite, IndexedDB, Memory)
//!
//! # Example
//!
//! ```rust,no_run
//! use mp_sdk_core::{SdkClient, SdkConfig, init_logging};
//!
//! # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
//!     // Initialize logging
//!     init_logging()?;
//!
//!     let config = SdkConfig::new("https://api.owl.example.com")
//!         .with_storage_path("./storage")
//!         .with_allow_placeholder_rpc_transport(true);
//!
//!     let mut client = SdkClient::new(config).await?;
//!     client.initialize().await?;
//!
//!     // Use the client...
//!
//!     client.shutdown().await?;
//!     Ok(())
//! # }
//! ```

pub mod animation;
pub mod api_client;
pub mod app_kv;
pub mod auth;
pub mod cache;
pub mod callbacks;
pub mod config;
#[cfg(feature = "p2p")]
pub mod conversations;
pub mod crypto;
pub mod data_models;
pub mod dialog_id;
pub mod error;
pub mod errors;
pub mod file;
pub mod file_client;
pub mod file_client_enhanced;
pub mod file_manager;
pub mod file_models;
pub mod file_protocol_client;
pub mod file_resource_task;
pub mod file_transfer;
pub mod group_channel_session;
pub mod im_protocol_adapter;
pub mod integrated_sdk;
pub mod lock;
pub mod media;
pub mod messaging_client;
/// SDK peer-to-peer messaging (kept, disabled by default). Enable with the `p2p` cargo feature;
/// with it off nothing P2P is compiled or exported (user decision 2026-10-27).
#[cfg(feature = "p2p")]
pub mod p2p;
pub mod platform_adapter;
pub mod sdk_api;
pub mod secure_connection;
pub mod storage;
pub mod storage_layout;
pub mod storage_legacy;
pub mod storage_manager;
pub mod sync_manager;
pub mod time;
pub mod traits;
pub mod transport;
pub mod transport_manager;
pub mod update_state;
pub mod updates;
pub mod utils;
pub mod wire2_config;

#[cfg(test)]
mod group_channel_session_tests;

pub use im_protocol::protocol::FeedContentKindValue;

// Re-export logging initialization
pub use tracing;
pub use tracing_subscriber;

// Re-export main types for convenience
pub use animation::{
    AnimationAssetId, AnimationCacheStats, AnimationFormat, AnimationManager,
    AnimationManagerConfig, AnimationMetadata, AnimationPixelFormat, AnimationPlaybackState,
    AnimationPlayerId, AnimationPlayerOptions, AnimationPlayerSnapshot, AnimationRenderFrame,
    AnimationRendererBackend, AnimationSource, MockAnimationRendererBackend,
    WebAnimationRendererBackend,
};
pub use auth::{AuthManager, AuthToken, Credentials, SessionInfo};
pub use callbacks::ConnectionStateCallback;
pub use callbacks::MessageCallback;
pub use config::{
    FileTransferConnectionConfig, FileTransportMode, LoggingConfig, SdkConfig, SdkDeviceMetadata,
    TimeoutConfig,
};
#[cfg(feature = "p2p")]
pub use conversations::{
    list_unified_conversations, UnifiedConversationPeerType, UnifiedConversationSource,
    UnifiedConversationSummary,
};
pub use dialog_id::{DialogId, PeerType as DialogPeerType};
pub use error::{SdkError, SdkResult};
pub use file::{FileClient, FileManager, FileSendRecord, ProgressCallback, ProgressHandler};
#[cfg(not(target_arch = "wasm32"))]
pub use file_client_enhanced::{CancellationToken, EnhancedFileClient};
pub use file_protocol_client::FileProtocolClient;
pub use file_resource_task::{
    FileResourceTask, FileResourceTaskKind, FileResourceTaskStatus, FileResourceTaskStore,
    MemoryFileResourceTaskStore,
};
pub use file_transfer::{
    FileMultipartTransferStateStore, FileTransferExecutor, FileTransferKind, FileTransferQueue,
    FileTransferRequest, FileTransferStatus, FileTransferTask, FileTransferTaskStore,
    MemoryFileMultipartTransferStateStore, MemoryFileTransferTaskStore, MultipartPartStatus,
    MultipartTransferPart, MultipartTransferSession, MultipartTransferSessionStatus,
    SdkStorageFileMultipartTransferStateStore, SdkStorageFileTransferTaskStore,
    TransferExecutionContext,
};
pub use group_channel_session::{
    AccountSession, AllStickerSummary, ArchivedStickerSummary, AssistantCommandOptions,
    AssistantCommandResponse, AttachedStickerSetSummary, BotCommandInfo,
    ChannelForwardMessagesOptions, ChannelParticipantSummary, ChannelParticipantsSummary,
    ChannelSession, ChatAdminRights, ChatListSummary, CustomEmojiDocumentSummary,
    DialogFilterSummary, DialogUnreadMarkSummary, DiscussionSummary, EmojiGroupSummary,
    EmojiListDocumentSummary, FavedStickerSummary, FeaturedStickerSummary, FeedMediaPublishOptions,
    GroupSession, MatchmakingActionResponse, MatchmakingCardOptions, MatchmakingCreateOptions,
    MatchmakingCreateResponse, MatchmakingGetResponse, MatchmakingSearchOptions,
    MatchmakingSearchResponse, MatchmakingSortOption, MatchmakingStatusFilter, MessageViewSummary,
    PeerDialogSummary, PeerId, PeerSession, PeerSettingsSummary, PeerType, ReactionSummary,
    RecentLocationSummary, RecentStickerSummary, ReplySummary, SavedDialogSummary, SavedGifSummary,
    SlowMode, StickerSetDocumentSummary, StickerSetSearchSummary, SuggestedDialogFilterSummary,
    TmpPasswordToken, UnreadMentionSummary,
};
pub use im_protocol_adapter::{
    FileProtocolRpcTransport, FileProtocolRuntime, FileRuntimeDiagnostic,
};
pub use media::{MediaTask, MediaTaskInput, MediaTaskRequest, MediaTaskStatus};
pub use messaging_client::{ClientDeviceInfo, Message as MessagingMessage};
#[cfg(feature = "p2p")]
pub use p2p::{P2pConfig, P2pServerState, P2pService};
pub use platform_adapter::{get_current_platform, PlatformType, TransportType};
pub use sdk_api::{SdkApi, SdkDialogPage, SdkDialogSummary};
pub use storage::{
    MemorySdkStorage, SdkStorage, SdkStorageConfig, SdkStorageStats, StorageBackend,
    StorageFactory, UnifiedStorageManager,
};
pub use storage_manager::create_storage_manager;
#[cfg(not(target_arch = "wasm32"))]
pub use storage_manager::RusqliteStorageManager;
pub use storage_manager::{
    DeviceRecord, InMemoryStorageManager, SessionKey, StorageConfig, StorageStats,
};
pub use storage_manager::{ImProtocolClientStorage, StorageManager};
pub use transport_manager::{TransportConfig, TransportManager, TransportState};
pub use update_state::{
    StateSyncHandler, UpdateApplyOutcome, UpdateStateMachine, UpdatesStateSnapshot,
};

#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
pub use storage_manager::NativeStorageManager;

#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
pub use storage_manager::WasmStorageManager;

#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
pub use storage_manager::WasmSqliteStorageManager;
pub use traits::*;
pub type Result<T> = SdkResult<T>;

use crate::group_channel_session::{ProtocolClientRpcTransport, SessionRpcTransport};
use crate::im_protocol_adapter::{ProtocolClientRuntime, TransportManagerConnection};
use crate::updates::sync_manager::RpcTimeoutChecker;
use async_trait::async_trait;
use im_protocol::client::{InMemoryClientStorage, InMemoryStateManager, MessageClient};
use im_protocol::protocol::ApiInvokeModeValue;
use std::sync::{Arc, Once};

static INIT: Once = Once::new();

#[derive(Default)]
struct SdkClientLocalRpcTransport;

#[async_trait(?Send)]
impl SessionRpcTransport for SdkClientLocalRpcTransport {
    async fn call(&self, method_id: i32, _payload: Vec<u8>) -> crate::errors::Result<i64> {
        Err(crate::errors::SdkError::InternalError(format!(
            "sdk local rpc transport is placeholder-only (method_id={}); wire real transport via initialize_with_protocol_runtime()/initialize_with_rpc_transport()/rewire_sdk_api_with_protocol_runtime()",
            method_id
        )))
    }
}

/// CWD-relative messaging database used when `storage_path` is unset (documented default).
#[cfg(not(target_arch = "wasm32"))]
const DEFAULT_NATIVE_MESSAGING_DB_PATH: &str = "./messaging_storage.db";

/// Updates sidecar derived from an explicit messaging database path (`":memory:"` stays).
#[cfg(not(target_arch = "wasm32"))]
fn derive_updates_native_sidecar_path(base_path: &str) -> String {
    storage_layout::sidecar_path(base_path, ".updates.sqlite")
}

/// Updates database name derived from a wasm database name prefix (`P_updates`).
#[cfg(target_arch = "wasm32")]
fn derive_updates_wasm_database_name(base_name: &str) -> String {
    storage_layout::wasm_store_name(base_name, "updates")
}

/// Parses `SdkConfig::storage_path` with the single storage-directory rule and, on native
/// platforms, creates the directory (D-SDK-FFI-01). `Ok(None)` keeps the binding defaults.
fn resolve_storage_layout(config: &SdkConfig) -> SdkResult<Option<storage_layout::StorageLayout>> {
    let layout = storage_layout::StorageLayout::parse(config.storage_path.as_deref())?;
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(layout) = layout.as_ref() {
        layout.prepare()?;
    }
    tracing::debug!(input = ?config.storage_path, output = ?layout, "resolve_storage_layout");
    Ok(layout)
}

/// Native messaging database path: `D/messaging_storage.db` for a storage directory, else the
/// documented default. An unparsable `storage_path` is reported by `resolve_storage_layout`.
#[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
fn native_messaging_db_path(config: &SdkConfig) -> String {
    storage_layout::StorageLayout::parse(config.storage_path.as_deref())
        .ok()
        .flatten()
        .map(|layout| layout.messaging_db_path())
        .unwrap_or_else(|| DEFAULT_NATIVE_MESSAGING_DB_PATH.to_string())
}

#[cfg(feature = "p2p")]
#[cfg(not(target_arch = "wasm32"))]
fn resolve_sdk_storage_backend(config: &SdkConfig) -> StorageBackend {
    config
        .storage_backend
        .clone()
        .unwrap_or_else(|| StorageBackend::Rusqlite {
            path: native_messaging_db_path(config),
        })
}

#[cfg(feature = "p2p")]
#[cfg(target_arch = "wasm32")]
fn resolve_sdk_storage_backend(config: &SdkConfig) -> StorageBackend {
    config
        .storage_backend
        .clone()
        .unwrap_or_else(|| StorageBackend::IndexedDb {
            database_name: config
                .storage_path
                .clone()
                .unwrap_or_else(|| "mp_messaging".to_string()),
        })
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_updates_storage_backend(config: &SdkConfig) -> updates::UpdatesStorageBackend {
    if let Some(explicit_backend) = config.updates_storage_backend.clone() {
        return explicit_backend;
    }

    if let Some(updates_config) = config.updates.as_ref() {
        let db_path = updates_config.db_path.trim();
        if !db_path.is_empty() {
            return updates::UpdatesStorageBackend::Rusqlite {
                path: db_path.to_string(),
            };
        }
    }

    if let Some(storage_backend) = config.storage_backend.as_ref() {
        match storage_backend {
            StorageBackend::Memory => updates::UpdatesStorageBackend::Memory,
            StorageBackend::Rusqlite { path } => updates::UpdatesStorageBackend::Rusqlite {
                path: derive_updates_native_sidecar_path(path),
            },
            StorageBackend::Redb { path } => {
                updates::UpdatesStorageBackend::Redb { path: path.clone() }
            }
        }
    } else {
        // storage_path = D -> D/updates_storage.db; unset keeps the documented default sidecar.
        let path = match storage_layout::StorageLayout::parse(config.storage_path.as_deref())
            .ok()
            .flatten()
        {
            Some(layout) => layout.updates_db_path(),
            None => derive_updates_native_sidecar_path(DEFAULT_NATIVE_MESSAGING_DB_PATH),
        };
        updates::UpdatesStorageBackend::Rusqlite { path }
    }
}

#[cfg(feature = "p2p")]
fn p2p_storage_backend(backend: &StorageBackend) -> StorageBackend {
    match backend {
        #[cfg(not(target_arch = "wasm32"))]
        StorageBackend::Rusqlite { path } => StorageBackend::Rusqlite {
            path: storage_layout::sidecar_path(path, storage_layout::P2P_SQLITE_SUFFIX),
        },
        #[cfg(not(target_arch = "wasm32"))]
        StorageBackend::Redb { path } => StorageBackend::Redb {
            path: format!("{path}.p2p.redb"),
        },
        #[cfg(target_arch = "wasm32")]
        StorageBackend::IndexedDb { database_name } => StorageBackend::IndexedDb {
            database_name: storage_layout::wasm_store_name(database_name, "p2p"),
        },
        #[cfg(target_arch = "wasm32")]
        StorageBackend::SqliteWasm { database_name } => StorageBackend::SqliteWasm {
            database_name: storage_layout::wasm_store_name(database_name, "p2p"),
        },
        StorageBackend::Memory => StorageBackend::Memory,
    }
}

#[cfg(target_arch = "wasm32")]
fn resolve_updates_storage_backend(config: &SdkConfig) -> updates::UpdatesStorageBackend {
    if let Some(explicit_backend) = config.updates_storage_backend.clone() {
        return explicit_backend;
    }

    if let Some(updates_config) = config.updates.as_ref() {
        let db_name = updates_config.db_path.trim();
        if !db_name.is_empty() {
            return updates::UpdatesStorageBackend::SqliteWasm {
                database_name: db_name.to_string(),
            };
        }
    }

    if let Some(storage_backend) = config.storage_backend.as_ref() {
        match storage_backend {
            StorageBackend::Memory => updates::UpdatesStorageBackend::Memory,
            StorageBackend::IndexedDb { database_name } => {
                updates::UpdatesStorageBackend::IndexedDb {
                    database_name: derive_updates_wasm_database_name(database_name),
                }
            }
            StorageBackend::SqliteWasm { database_name } => {
                updates::UpdatesStorageBackend::SqliteWasm {
                    database_name: derive_updates_wasm_database_name(database_name),
                }
            }
        }
    } else {
        let fallback_db_name = config.storage_path.as_deref().unwrap_or("mp_messaging");
        updates::UpdatesStorageBackend::IndexedDb {
            database_name: derive_updates_wasm_database_name(fallback_db_name),
        }
    }
}

fn create_updates_storage(config: &SdkConfig) -> SdkResult<Arc<dyn updates::UpdatesStorage>> {
    let backend = resolve_updates_storage_backend(config);
    let app_id = config.app_id;
    tracing::info!(
        "Initializing updates storage backend: {:?}, app_id={}",
        backend,
        app_id
    );

    match updates::UpdatesStorageFactory::create(&backend, app_id) {
        Ok(storage) => Ok(storage),
        Err(err) => {
            tracing::warn!(
                "Failed to initialize updates storage backend {:?} for app_id={}: {}. Falling back to in-memory updates storage.",
                backend,
                app_id,
                err
            );

            updates::UpdatesStorageFactory::create(&updates::UpdatesStorageBackend::Memory, app_id)
                .map_err(|fallback_err| {
                    SdkError::storage(format!(
                        "failed to initialize updates storage (backend={:?}, app_id={}) and memory fallback: {}",
                        backend, app_id, fallback_err
                    ))
                })
        }
    }
}

#[cfg(feature = "p2p")]
async fn create_p2p_mailbox_storage(
    config: &SdkConfig,
) -> SdkResult<Arc<dyn p2p::P2pMailboxStore>> {
    let backend = p2p_storage_backend(&resolve_sdk_storage_backend(config));
    let app_id = config.app_id;
    tracing::info!(
        "Initializing P2P mailbox storage backend: {:?}, app_id={}",
        backend,
        app_id
    );

    match StorageFactory::create_p2p_mailbox_storage_with_app_id(&backend, app_id).await {
        Ok(storage) => Ok(storage),
        Err(err) => {
            tracing::warn!(
                "Failed to initialize P2P mailbox storage backend {:?} for app_id={}: {}. Falling back to in-memory P2P mailbox storage.",
                backend,
                app_id,
                err
            );
            StorageFactory::create_p2p_mailbox_storage_with_app_id(&StorageBackend::Memory, app_id)
                .await
                .map_err(|fallback_err| {
                    SdkError::storage(format!(
                        "failed to initialize P2P mailbox storage (backend={:?}, app_id={}) and memory fallback: {}",
                        backend, app_id, fallback_err
                    ))
                })
        }
    }
}

fn protocol_runtime_transport(runtime: &ProtocolClientRuntime) -> Arc<dyn SessionRpcTransport> {
    Arc::new(ProtocolClientRpcTransport::from_runtime(runtime))
}

type ProtocolRuntimeClient =
    MessageClient<TransportManagerConnection, InMemoryClientStorage, InMemoryStateManager>;

struct ProtocolRuntimeRpcTimeoutChecker {
    client: Arc<ProtocolRuntimeClient>,
}

impl ProtocolRuntimeRpcTimeoutChecker {
    fn from_runtime(runtime: &ProtocolClientRuntime) -> Self {
        Self {
            client: runtime.client(),
        }
    }
}

impl RpcTimeoutChecker for ProtocolRuntimeRpcTimeoutChecker {
    fn check_and_invoke_timeouts(&self) -> std::result::Result<usize, crate::errors::SdkError> {
        self.client
            .rpc_client()
            .check_and_invoke_timeouts()
            .map_err(|err| {
                crate::errors::SdkError::network(format!("rpc timeout checker failed: {}", err))
            })
    }
}

fn protocol_runtime_timeout_checker(runtime: &ProtocolClientRuntime) -> Arc<dyn RpcTimeoutChecker> {
    Arc::new(ProtocolRuntimeRpcTimeoutChecker::from_runtime(runtime))
}

/// Initialize logging and tracing infrastructure
///
/// This function sets up the tracing subscriber with appropriate filters
/// and formatting for the SDK. It should be called once at the start of
/// the application.
pub fn init_logging() -> SdkResult<()> {
    INIT.call_once(|| {
        let subscriber = tracing_subscriber::FmtSubscriber::builder()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("mp_sdk_core=info")),
            )
            .with_target(false)
            .with_thread_ids(true)
            .with_file(true)
            .with_line_number(true)
            .finish();

        tracing::subscriber::set_global_default(subscriber)
            .expect("Failed to set tracing subscriber");
    });

    Ok(())
}

/// Initialize logging with custom level
pub fn init_logging_with_level(level: &str) -> SdkResult<()> {
    INIT.call_once(|| {
        let filter = format!("mp_sdk_core={}", level);
        let subscriber = tracing_subscriber::FmtSubscriber::builder()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(&filter)),
            )
            .with_target(false)
            .with_thread_ids(true)
            .with_file(true)
            .with_line_number(true)
            .finish();

        tracing::subscriber::set_global_default(subscriber)
            .expect("Failed to set tracing subscriber");
    });

    Ok(())
}

/// Main SDK client that provides access to all functionality
pub struct SdkClient {
    config: SdkConfig,
    auth_manager: Option<AuthManager>,
    file_manager: Option<FileManager>,
    storage_manager: Option<Arc<dyn StorageManager>>,
    updates_storage: Option<Arc<dyn updates::UpdatesStorage>>,
    sdk_api: Option<sdk_api::SdkApi>,
    initialized: bool,
}

impl SdkClient {
    /// Create a new SDK client with the given configuration
    pub async fn new(config: SdkConfig) -> SdkResult<Self> {
        // Validate configuration
        config.validate()?;

        tracing::info!(
            "Creating new SDK client with endpoint: {}",
            config.api_endpoint
        );

        Ok(Self {
            config,
            auth_manager: None,
            file_manager: None,
            storage_manager: None,
            updates_storage: None,
            sdk_api: None,
            initialized: false,
        })
    }

    async fn initialize_with_transport_override(
        &mut self,
        rpc_transport_override: Option<Arc<dyn SessionRpcTransport>>,
    ) -> SdkResult<()> {
        if self.initialized {
            tracing::warn!("SDK client already initialized");
            return Ok(());
        }

        tracing::info!("Initializing SDK client components");
        // One storage-directory rule for every store (D-SDK-FFI-01); fails fast on a file path.
        let storage_layout = resolve_storage_layout(&self.config)?;

        // Initialize storage manager with runtime backend preference support.
        #[cfg(not(target_arch = "wasm32"))]
        let storage_manager: Arc<dyn StorageManager> = {
            let mut storage_config = StorageConfig::default();
            storage_config.app_id = self.config.app_id.max(0);
            if let Some(layout) = storage_layout.as_ref() {
                storage_config.storage_path = Some(layout.messaging_db_path());
            }
            storage_config.preferred_backend = self.config.storage_backend.clone();

            if matches!(
                self.config.storage_backend.as_ref(),
                Some(StorageBackend::Memory)
            ) {
                Arc::new(InMemoryStorageManager::new(storage_config))
            } else {
                match crate::storage_manager::create_storage_manager(storage_config.clone()) {
                    Ok(manager) => Arc::from(manager),
                    Err(err) => {
                        tracing::warn!(
                            "Failed to initialize configured storage manager: {}. Falling back to in-memory storage.",
                            err
                        );
                        Arc::new(InMemoryStorageManager::new(storage_config))
                    }
                }
            }
        };

        #[cfg(target_arch = "wasm32")]
        let storage_manager: Arc<dyn StorageManager> = {
            let mut storage_config = StorageConfig::default();
            storage_config.app_id = self.config.app_id.max(0);
            if let Some(storage_name) = &self.config.storage_path {
                storage_config.database_name = Some(storage_name.clone());
            }
            storage_config.preferred_backend = self.config.storage_backend.clone();

            match crate::storage_manager::create_storage_manager(storage_config.clone()).await {
                Ok(manager) => Arc::from(manager),
                Err(err) => {
                    tracing::warn!(
                        "Failed to initialize configured wasm storage manager: {}. Falling back to in-memory storage.",
                        err
                    );
                    Arc::new(InMemoryStorageManager::new(storage_config))
                }
            }
        };

        // Initialize updates storage with explicit/fallback backend resolution.
        #[cfg(feature = "p2p")]
        let p2p_mailbox_storage = create_p2p_mailbox_storage(&self.config).await?;
        let updates_storage = create_updates_storage(&self.config)?;
        let updates_config = self.config.updates.clone().unwrap_or_default();
        let use_local_rpc_placeholder = rpc_transport_override.is_none();
        if use_local_rpc_placeholder && !self.config.allow_placeholder_rpc_transport {
            return Err(SdkError::config(
                "placeholder rpc transport is disabled; initialize with initialize_with_protocol_runtime()/initialize_with_rpc_transport(), or explicitly enable allow_placeholder_rpc_transport in SdkConfig",
            ));
        }
        let rpc_transport: Arc<dyn SessionRpcTransport> = rpc_transport_override
            .unwrap_or_else(|| Arc::new(SdkClientLocalRpcTransport::default()));
        if use_local_rpc_placeholder {
            tracing::warn!(
                "SDK initialized without explicit RPC transport; sdk_api RPC calls will fail fast until transport is wired via initialize_with_protocol_runtime()/initialize_with_rpc_transport()/rewire_sdk_api_with_protocol_runtime()"
            );
        }
        let sdk_api = sdk_api::SdkApi::with_updates_runtime(
            updates_storage.clone(),
            rpc_transport.clone(),
            &updates_config,
        )
        .with_app_id(self.config.app_id);
        #[cfg(feature = "p2p")]
        let sdk_api = sdk_api.with_p2p_mailbox_storage(p2p_mailbox_storage);

        // Initialize authentication manager with storage
        let auth_manager =
            AuthManager::with_storage(self.config.api_endpoint.clone(), storage_manager.clone())
                .await?;

        // Initialize file client and manager
        let file_client =
            FileClient::new(self.config.api_endpoint.clone(), auth_manager.clone()).await?;
        #[cfg(not(target_arch = "wasm32"))]
        let file_cache_root = storage_layout
            .as_ref()
            .and_then(storage_layout::StorageLayout::file_cache_root);
        #[cfg(target_arch = "wasm32")]
        let file_cache_root = {
            let _ = &storage_layout;
            self.config.storage_path.clone()
        };
        let file_manager = FileManager::new_with_storage_options_and_app_id(
            file_client,
            file_cache_root,
            self.config.storage_backend.clone(),
            self.config.app_id,
        )
        .await?;
        file_manager.set_file_transport_mode(self.config.file_transport_mode);
        if !use_local_rpc_placeholder {
            tracing::info!(
                "Skipping main RPC transport binding for FileManager; file RPC requires a dedicated file-transfer runtime"
            );
        }

        self.auth_manager = Some(auth_manager);
        self.file_manager = Some(file_manager);
        self.storage_manager = Some(storage_manager);
        self.updates_storage = Some(updates_storage);
        self.sdk_api = Some(sdk_api);
        self.initialized = true;

        tracing::info!("SDK client initialized successfully");
        Ok(())
    }

    /// Initialize the SDK client and all its components
    pub async fn initialize(&mut self) -> SdkResult<()> {
        self.initialize_with_transport_override(None).await
    }

    /// Initialize with an injected RPC transport for updates runtime.
    ///
    /// This allows callers to bind a real protocol transport at initialization
    /// time instead of using the default local request-id transport.
    pub async fn initialize_with_rpc_transport(
        &mut self,
        rpc_transport: Arc<dyn SessionRpcTransport>,
    ) -> SdkResult<()> {
        self.initialize_with_transport_override(Some(rpc_transport))
            .await
    }

    /// Initialize with a real `ProtocolClientRuntime`.
    ///
    /// This is a convenience wrapper over `initialize_with_rpc_transport(...)`
    /// that auto-builds `ProtocolClientRpcTransport` from runtime.
    pub async fn initialize_with_protocol_runtime(
        &mut self,
        runtime: &ProtocolClientRuntime,
    ) -> SdkResult<()> {
        runtime.set_app_id(self.config.app_id)?;
        runtime.set_invoke_mode(ApiInvokeModeValue::ApiInvokeModeWithLayer)?;
        runtime.set_invoke_layer(self.config.invoke_layer)?;
        self.initialize_with_transport_override(Some(protocol_runtime_transport(runtime)))
            .await?;
        self.sdk_api()?
            .attach_rpc_timeout_checker(protocol_runtime_timeout_checker(runtime))
            .map_err(|err| SdkError::internal(err.to_string()))?;
        Ok(())
    }

    /// Get the authentication manager
    pub fn auth_manager(&self) -> SdkResult<&AuthManager> {
        self.auth_manager.as_ref().ok_or(SdkError::NotInitialized)
    }

    /// Get the file manager
    pub fn file_manager(&self) -> SdkResult<&FileManager> {
        self.file_manager.as_ref().ok_or(SdkError::NotInitialized)
    }

    /// Get the storage manager
    pub fn storage_manager(&self) -> SdkResult<&Arc<dyn StorageManager>> {
        self.storage_manager
            .as_ref()
            .ok_or(SdkError::NotInitialized)
    }

    /// Set application KV entry.
    pub async fn kv_set(&self, key: &str, value: &[u8]) -> SdkResult<()> {
        let storage = self.storage_manager()?;
        crate::app_kv::kv_set(storage, self.config.app_id, key, value).await
    }

    /// Get application KV entry.
    pub async fn kv_get(&self, key: &str) -> SdkResult<Option<Vec<u8>>> {
        let storage = self.storage_manager()?;
        crate::app_kv::kv_get(storage, self.config.app_id, key).await
    }

    /// Set TTL for existing application KV entry.
    pub async fn kv_set_ttl(&self, key: &str, ttl_secs: u64) -> SdkResult<()> {
        let storage = self.storage_manager()?;
        crate::app_kv::kv_set_ttl(storage, self.config.app_id, key, ttl_secs).await
    }

    /// Set application KV entry with TTL.
    pub async fn kv_set_with_ttl(&self, key: &str, value: &[u8], ttl_secs: u64) -> SdkResult<()> {
        let storage = self.storage_manager()?;
        crate::app_kv::kv_set_with_ttl(storage, self.config.app_id, key, value, ttl_secs).await
    }

    /// Delete application KV entry.
    pub async fn kv_delete(&self, key: &str) -> SdkResult<()> {
        let storage = self.storage_manager()?;
        crate::app_kv::kv_delete(storage, self.config.app_id, key).await
    }

    /// Get the updates storage manager
    pub fn updates_storage(&self) -> SdkResult<&Arc<dyn updates::UpdatesStorage>> {
        self.updates_storage
            .as_ref()
            .ok_or(SdkError::NotInitialized)
    }

    /// Get the wired SDK API facade.
    pub fn sdk_api(&self) -> SdkResult<&sdk_api::SdkApi> {
        self.sdk_api.as_ref().ok_or(SdkError::NotInitialized)
    }

    /// Rewire SDK API runtime with an injected RPC transport.
    ///
    /// This keeps the existing updates storage and configuration, and rebuilds
    /// the `SdkApi` runtime so callers can replace the default local transport
    /// with a real protocol transport after initialization.
    pub fn rewire_sdk_api_with_transport(
        &mut self,
        rpc_transport: Arc<dyn SessionRpcTransport>,
    ) -> SdkResult<()> {
        let updates_storage = self
            .updates_storage
            .as_ref()
            .cloned()
            .ok_or(SdkError::NotInitialized)?;
        let updates_config = self.config.updates.clone().unwrap_or_default();
        #[cfg(feature = "p2p")]
        let p2p_mailbox_storage = self
            .sdk_api
            .as_ref()
            .and_then(|api| api.p2p_mailbox_storage().cloned())
            .ok_or(SdkError::NotInitialized)?;
        self.sdk_api = Some(
            sdk_api::SdkApi::with_updates_runtime(updates_storage, rpc_transport, &updates_config)
                .with_app_id(self.config.app_id),
        );
        #[cfg(feature = "p2p")]
        {
            self.sdk_api = self
                .sdk_api
                .take()
                .map(|api| api.with_p2p_mailbox_storage(p2p_mailbox_storage));
        }
        Ok(())
    }

    /// Rewire SDK API runtime with explicit updates storage and RPC transport.
    ///
    /// App bindings use this when the SDK-level storage path is a directory for
    /// file/cache data while the updates runtime must use a concrete SQLite file.
    pub fn rewire_sdk_api_with_updates_storage_and_transport(
        &mut self,
        updates_storage: Arc<dyn updates::UpdatesStorage>,
        rpc_transport: Arc<dyn SessionRpcTransport>,
    ) -> SdkResult<()> {
        let updates_config = self.config.updates.clone().unwrap_or_default();
        #[cfg(feature = "p2p")]
        let p2p_mailbox_storage = self
            .sdk_api
            .as_ref()
            .and_then(|api| api.p2p_mailbox_storage().cloned())
            .ok_or(SdkError::NotInitialized)?;
        self.updates_storage = Some(updates_storage.clone());
        self.sdk_api = Some(
            sdk_api::SdkApi::with_updates_runtime(updates_storage, rpc_transport, &updates_config)
                .with_app_id(self.config.app_id),
        );
        #[cfg(feature = "p2p")]
        {
            self.sdk_api = self
                .sdk_api
                .take()
                .map(|api| api.with_p2p_mailbox_storage(p2p_mailbox_storage));
        }
        Ok(())
    }

    /// Rewire SDK API runtime with transport derived from `ProtocolClientRuntime`.
    ///
    /// This avoids manual `ProtocolClientRpcTransport` construction at call sites.
    pub fn rewire_sdk_api_with_protocol_runtime(
        &mut self,
        runtime: &ProtocolClientRuntime,
    ) -> SdkResult<()> {
        runtime.set_app_id(self.config.app_id)?;
        runtime.set_invoke_mode(ApiInvokeModeValue::ApiInvokeModeWithLayer)?;
        runtime.set_invoke_layer(self.config.invoke_layer)?;
        self.rewire_sdk_api_with_transport(protocol_runtime_transport(runtime))?;
        self.sdk_api()?
            .attach_rpc_timeout_checker(protocol_runtime_timeout_checker(runtime))
            .map_err(|err| SdkError::internal(err.to_string()))?;
        Ok(())
    }

    /// Attach a dedicated file-transfer protocol client to FileManager.
    pub fn set_file_protocol_client(&self, file_client: FileProtocolClient) -> SdkResult<()> {
        self.file_manager()?
            .try_set_protocol_client(file_client)
            .map_err(|err| SdkError::internal(err.to_string()))
    }

    /// Drain diagnostic events captured by the dedicated file-transfer runtime.
    pub fn drain_file_runtime_diagnostics(&self) -> SdkResult<Vec<FileRuntimeDiagnostic>> {
        Ok(self.file_manager()?.drain_file_runtime_diagnostics())
    }

    /// Register update listener for `SdkUpdate` callback events.
    pub fn register_update_listener(
        &self,
        listener: Arc<dyn updates::UpdateListener>,
    ) -> SdkResult<()> {
        self.sdk_api()?
            .register_update_listener(listener)
            .map_err(|err| SdkError::internal(err.to_string()))
    }

    /// Unregister update listener.
    pub fn unregister_update_listener(
        &self,
        listener: &Arc<dyn updates::UpdateListener>,
    ) -> SdkResult<()> {
        self.sdk_api()?
            .unregister_update_listener(listener)
            .map_err(|err| SdkError::internal(err.to_string()))
    }

    /// Trigger one updates sync cycle.
    pub async fn trigger_updates_sync_once(&self) -> SdkResult<()> {
        self.sdk_api()?
            .trigger_updates_sync_once()
            .await
            .map_err(|err| SdkError::internal(err.to_string()))
    }

    /// List all pending requests from updates storage.
    pub async fn get_pending_requests(&self) -> SdkResult<Vec<updates::PendingRequest>> {
        self.sdk_api()?
            .get_pending_requests()
            .await
            .map_err(|err| SdkError::internal(err.to_string()))
    }

    /// Get pending request count.
    pub async fn pending_request_count(&self) -> SdkResult<u64> {
        self.sdk_api()?
            .pending_request_count()
            .await
            .map_err(|err| SdkError::internal(err.to_string()))
    }

    /// Retry all failed requests and return retried count.
    pub async fn retry_all_failed_requests(&self) -> SdkResult<u32> {
        self.sdk_api()?
            .retry_all_failed_requests()
            .await
            .map_err(|err| SdkError::internal(err.to_string()))
    }

    /// Retry one failed request.
    pub async fn retry_failed_request(&self, local_request_id: i64) -> SdkResult<()> {
        self.sdk_api()?
            .retry_failed_request(local_request_id)
            .await
            .map_err(|err| SdkError::internal(err.to_string()))
    }

    /// Cancel one failed request.
    pub async fn cancel_failed_request(&self, local_request_id: i64) -> SdkResult<()> {
        self.sdk_api()?
            .cancel_failed_request(local_request_id)
            .await
            .map_err(|err| SdkError::internal(err.to_string()))
    }

    /// Get the current configuration
    pub fn config(&self) -> &SdkConfig {
        &self.config
    }

    /// Check if the SDK is ready for use
    pub fn is_ready(&self) -> bool {
        self.initialized
    }

    /// Shutdown the SDK and clean up resources
    pub async fn shutdown(&mut self) -> SdkResult<()> {
        if !self.initialized {
            tracing::warn!("SDK client not initialized, nothing to shutdown");
            return Ok(());
        }

        tracing::info!("Shutting down SDK client");

        if let Some(file_manager) = &mut self.file_manager {
            file_manager.clear_cache().await?;
        }

        if let Some(_storage_manager) = &self.storage_manager {
            // Storage manager doesn't need explicit cleanup
            tracing::debug!("Storage manager cleanup completed");
        }

        self.auth_manager = None;
        self.file_manager = None;
        self.storage_manager = None;
        self.updates_storage = None;
        self.sdk_api = None;
        self.initialized = false;

        tracing::info!("SDK client shutdown completed");
        Ok(())
    }
}

impl std::fmt::Debug for SdkClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut dbg = f.debug_struct("SdkClient");
        dbg.field("config", &self.config)
            .field("initialized", &self.initialized)
            .field("auth_manager", &self.auth_manager.is_some())
            .field("file_manager", &self.file_manager.is_some());
        dbg.field("storage_manager", &self.storage_manager.is_some())
            .field("updates_storage", &self.updates_storage.is_some())
            .field("sdk_api", &self.sdk_api.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::Result as CoreResult;
    use crate::file::ProgressCallback;
    #[cfg(not(target_arch = "wasm32"))]
    use bytes::Bytes;
    use im_protocol::protocol::ApiMethodId;
    use std::sync::Mutex as StdMutex;

    struct NoProgress;

    impl ProgressCallback for NoProgress {
        fn on_progress(&self, _uploaded: u64, _total: u64) {}
    }

    #[derive(Default)]
    struct RecordingRpcTransport {
        called_method_ids: Arc<StdMutex<Vec<i32>>>,
    }

    #[async_trait(?Send)]
    impl SessionRpcTransport for RecordingRpcTransport {
        async fn call(&self, method_id: i32, _payload: Vec<u8>) -> CoreResult<i64> {
            self.called_method_ids.lock().unwrap().push(method_id);
            Ok(42)
        }
    }

    #[tokio::test]
    async fn test_logging_initialization() {
        let result = init_logging();
        assert!(result.is_ok());

        // Test that we can log after initialization
        tracing::info!("Test log message");
    }

    #[tokio::test]
    async fn test_sdk_client_creation() {
        let config = SdkConfig::new("https://api.example.com")
            .with_cache_size_limit(1024 * 1024)
            .with_chunk_size(1024);

        let client = SdkClient::new(config).await;
        assert!(client.is_ok());

        let client = client.unwrap();
        assert!(!client.is_ready());
    }

    #[tokio::test]
    async fn test_sdk_client_initialization_requires_explicit_rpc_when_placeholder_disabled() {
        // Default backend, but stored in a tempdir instead of the CWD-relative product default
        // `./messaging_storage.db` (BugFix-20261028-sdk-file-task-store-isolation, follow-up 2).
        // `storage_path` is the storage directory (D-SDK-FFI-01).
        let dir = tempfile::tempdir().unwrap();
        let config = SdkConfig::new("https://api.example.com")
            .with_storage_path(dir.path().to_string_lossy().to_string());
        let mut client = SdkClient::new(config).await.unwrap();
        let err = client
            .initialize()
            .await
            .expect_err("default config should reject placeholder rpc transport");
        assert!(matches!(err, SdkError::ConfigurationError(_)));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn initialize_with_protocol_runtime_does_not_send_automatic_init_connection_request() {
        use futures::{SinkExt, StreamExt};
        use tokio::net::TcpListener;
        use tokio::sync::oneshot;
        use tokio::time::{timeout, Duration};
        use tokio_tungstenite::{accept_async, tungstenite::Message};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (observed_tx, observed_rx) = oneshot::channel();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut websocket = accept_async(stream).await.unwrap();
            let observed = timeout(Duration::from_millis(200), websocket.next())
                .await
                .ok()
                .and_then(|message| message)
                .and_then(|message| message.ok())
                .and_then(|message| match message {
                    Message::Binary(bytes) => Some(bytes),
                    _ => None,
                });
            let _ = observed_tx.send(observed);
            let _ = websocket.send(Message::Close(None)).await;
        });

        let runtime = ProtocolClientRuntime::connect(TransportConfig {
            server_url: format!("ws://{address}"),
            preferred_transport: Some(crate::platform_adapter::TransportType::WebSocket),
            ..Default::default()
        })
        .await
        .unwrap();
        let config = SdkConfig::new("https://api.example.com")
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
        let mut client = SdkClient::new(config).await.unwrap();
        client
            .initialize_with_protocol_runtime(&runtime)
            .await
            .unwrap();

        assert!(observed_rx.await.unwrap().is_none());
        runtime.disconnect().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn test_sdk_client_initialization() {
        let _ = init_logging();

        let config = SdkConfig::new("https://api.example.com")
            .with_allow_placeholder_rpc_transport(true)
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
        let mut client = SdkClient::new(config).await.unwrap();

        let result = client.initialize().await;
        assert!(result.is_ok());
        assert!(client.is_ready());

        // Test that components are accessible
        assert!(client.auth_manager().is_ok());
        assert!(client.file_manager().is_ok());
        assert!(client.storage_manager().is_ok());
        assert!(client.updates_storage().is_ok());
        assert!(client.sdk_api().is_ok());
        #[cfg(feature = "p2p")]
        assert!(client.sdk_api().unwrap().p2p_mailbox_storage().is_some());
        let failed = client
            .sdk_api()
            .unwrap()
            .get_failed_requests()
            .await
            .unwrap();
        assert!(failed.is_empty());

        // Test shutdown
        let result = client.shutdown().await;
        assert!(result.is_ok());
        assert!(!client.is_ready());
    }

    #[tokio::test]
    async fn test_sdk_client_app_kv_roundtrip() {
        let config = SdkConfig::new("https://api.example.com")
            .with_allow_placeholder_rpc_transport(true)
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
        let mut client = SdkClient::new(config).await.unwrap();
        client.initialize().await.unwrap();

        client.kv_set("k", b"v").await.unwrap();
        assert_eq!(client.kv_get("k").await.unwrap(), Some(b"v".to_vec()));

        client.kv_set_ttl("k", 0).await.unwrap();
        assert_eq!(client.kv_get("k").await.unwrap(), None);

        client.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn test_invalid_config() {
        let config = SdkConfig::new("") // Invalid empty endpoint
            .with_cache_size_limit(1024)
            .with_chunk_size(1024);

        let result = SdkClient::new(config).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_sdk_client_initialization_with_explicit_updates_memory_backend() {
        let config = SdkConfig::new("https://api.example.com")
            .with_allow_placeholder_rpc_transport(true)
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
        let mut client = SdkClient::new(config).await.unwrap();

        client.initialize().await.unwrap();

        let updates_storage = client.updates_storage().unwrap().clone();
        let state = crate::updates::LocalUpdatesState {
            app_id: 0,
            pts: 7,
            qts: 8,
            date: 9,
            seq: 10,
        };
        updates_storage.save_updates_state(&state).await.unwrap();
        let loaded = updates_storage.get_updates_state().await.unwrap();
        assert_eq!(loaded.pts, 7);
        assert_eq!(loaded.qts, 8);
        assert_eq!(loaded.date, 9);
        assert_eq!(loaded.seq, 10);

        client.shutdown().await.unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_sdk_client_updates_storage_defaults_to_redb_without_eager_sidecar_creation() {
        let dir = tempfile::tempdir().unwrap();
        let redb_path = dir.path().join("main_storage.redb");
        let redb_path_str = redb_path.to_string_lossy().to_string();
        let updates_sidecar_path = format!("{redb_path_str}.updates.sqlite");

        let config = SdkConfig::new("https://api.example.com")
            .with_storage_backend(StorageBackend::Redb {
                path: redb_path_str.clone(),
            })
            .with_allow_placeholder_rpc_transport(true);

        let mut client = SdkClient::new(config).await.unwrap();
        client.initialize().await.unwrap();

        let updates_storage = client.updates_storage().unwrap().clone();
        let state = crate::updates::LocalUpdatesState {
            app_id: 0,
            pts: 88,
            qts: 66,
            date: 44,
            seq: 22,
        };
        updates_storage.save_updates_state(&state).await.unwrap();
        let loaded = updates_storage.get_updates_state().await.unwrap();
        assert_eq!(loaded.pts, 88);
        assert_eq!(loaded.qts, 66);
        assert_eq!(loaded.date, 44);
        assert_eq!(loaded.seq, 22);
        assert!(!std::path::Path::new(updates_sidecar_path.as_str()).exists());

        client.shutdown().await.unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_updates_storage_respects_configured_app_id_scope() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("updates_scope.sqlite");
        let db_path_str = db_path.to_string_lossy().to_string();

        let config_a = SdkConfig::new("https://api.example.com")
            .with_app_id(1001)
            .with_allow_placeholder_rpc_transport(true)
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Rusqlite {
                path: db_path_str.clone(),
            });
        let mut client_a = SdkClient::new(config_a).await.unwrap();
        client_a.initialize().await.unwrap();
        assert_eq!(client_a.sdk_api().unwrap().app_id(), 1001);

        let storage_a = client_a.updates_storage().unwrap().clone();
        storage_a
            .save_updates_state(&crate::updates::LocalUpdatesState {
                app_id: 1001,
                pts: 91,
                qts: 92,
                date: 93,
                seq: 94,
            })
            .await
            .unwrap();
        client_a.shutdown().await.unwrap();

        let config_b = SdkConfig::new("https://api.example.com")
            .with_app_id(2002)
            .with_allow_placeholder_rpc_transport(true)
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Rusqlite {
                path: db_path_str.clone(),
            });
        let mut client_b = SdkClient::new(config_b).await.unwrap();
        client_b.initialize().await.unwrap();
        assert_eq!(client_b.sdk_api().unwrap().app_id(), 2002);

        let state_b = client_b
            .updates_storage()
            .unwrap()
            .get_updates_state()
            .await
            .unwrap();
        assert_eq!(state_b.pts, 0);
        assert_eq!(state_b.qts, 0);
        assert_eq!(state_b.date, 0);
        assert_eq!(state_b.seq, 0);
        client_b.shutdown().await.unwrap();

        let config_a_reopen = SdkConfig::new("https://api.example.com")
            .with_app_id(1001)
            .with_allow_placeholder_rpc_transport(true)
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Rusqlite {
                path: db_path_str,
            });
        let mut client_a_reopen = SdkClient::new(config_a_reopen).await.unwrap();
        client_a_reopen.initialize().await.unwrap();
        let state_a_reopen = client_a_reopen
            .updates_storage()
            .unwrap()
            .get_updates_state()
            .await
            .unwrap();
        assert_eq!(state_a_reopen.pts, 91);
        assert_eq!(state_a_reopen.qts, 92);
        assert_eq!(state_a_reopen.date, 93);
        assert_eq!(state_a_reopen.seq, 94);
        client_a_reopen.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn test_rewire_sdk_api_with_transport_requires_initialization() {
        let config = SdkConfig::new("https://api.example.com");
        let mut client = SdkClient::new(config).await.unwrap();

        let rpc: Arc<dyn SessionRpcTransport> = Arc::new(RecordingRpcTransport::default());
        let result = client.rewire_sdk_api_with_transport(rpc);
        assert!(matches!(result, Err(SdkError::NotInitialized)));
    }

    #[tokio::test]
    async fn test_rewire_sdk_api_with_transport_uses_injected_transport_for_send_message() {
        let config = SdkConfig::new("https://api.example.com")
            .with_allow_placeholder_rpc_transport(true)
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
        let mut client = SdkClient::new(config).await.unwrap();
        client.initialize().await.unwrap();

        let recording_transport = Arc::new(RecordingRpcTransport::default());
        let rpc: Arc<dyn SessionRpcTransport> = recording_transport.clone();
        client.rewire_sdk_api_with_transport(rpc).unwrap();

        let local_request_id = client
            .sdk_api()
            .unwrap()
            .send_message(1, 9527, "hello transport")
            .await
            .unwrap();
        assert!(local_request_id > 0);
        assert!(recording_transport
            .called_method_ids
            .lock()
            .unwrap()
            .contains(&(ApiMethodId::ApiMessagesSendmessage as i32)));

        client.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn test_initialize_with_rpc_transport_wires_sdk_api_send_message() {
        let config = SdkConfig::new("https://api.example.com")
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
        let mut client = SdkClient::new(config).await.unwrap();

        let recording_transport = Arc::new(RecordingRpcTransport::default());
        let rpc: Arc<dyn SessionRpcTransport> = recording_transport.clone();
        client.initialize_with_rpc_transport(rpc).await.unwrap();

        let local_request_id = client
            .sdk_api()
            .unwrap()
            .send_message(1, 9527, "hello during init")
            .await
            .unwrap();
        assert!(local_request_id > 0);
        assert!(recording_transport
            .called_method_ids
            .lock()
            .unwrap()
            .contains(&(ApiMethodId::ApiMessagesSendmessage as i32)));

        client.shutdown().await.unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_initialize_with_rpc_transport_does_not_wire_file_rpc() {
        let config = SdkConfig::new("https://api.example.com")
            .with_file_transport_mode(FileTransportMode::Rpc)
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
        let mut client = SdkClient::new(config).await.unwrap();

        let recording_transport = Arc::new(RecordingRpcTransport::default());
        let rpc: Arc<dyn SessionRpcTransport> = recording_transport.clone();
        client.initialize_with_rpc_transport(rpc).await.unwrap();

        let err = client
            .file_manager()
            .unwrap()
            .prepare_and_upload_file_from_bytes::<NoProgress>(
                Bytes::from_static(b"hello"),
                "hello.txt",
                Some("text/plain"),
                None,
                None,
            )
            .await
            .expect_err("file RPC requires dedicated file runtime");
        assert!(matches!(err, SdkError::FileOperationError(_)));
        assert!(recording_transport
            .called_method_ids
            .lock()
            .unwrap()
            .is_empty());

        client.shutdown().await.unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_rewire_sdk_api_with_protocol_runtime_does_not_wire_file_rpc() {
        let config = SdkConfig::new("https://api.example.com")
            .with_file_transport_mode(FileTransportMode::Rpc)
            .with_allow_placeholder_rpc_transport(true)
            .with_storage_backend(StorageBackend::Memory)
            .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
        let mut client = SdkClient::new(config).await.unwrap();
        client.initialize().await.unwrap();

        let err = client
            .file_manager()
            .unwrap()
            .prepare_and_upload_file_from_bytes::<NoProgress>(
                Bytes::from_static(b"hello"),
                "hello.txt",
                Some("text/plain"),
                None,
                None,
            )
            .await
            .expect_err("main protocol runtime cannot be used for file RPC");
        assert!(matches!(err, SdkError::FileOperationError(_)));

        client.shutdown().await.unwrap();
    }

    /// D-SDK-FFI-01: `storage_path` is a directory. With the default backend the client creates
    /// the directory and keeps the messaging db, the updates db and the file cache inside it.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_sdk_client_storage_path_directory_holds_every_store() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("sdk");
        let config = SdkConfig::new("https://api.example.com")
            .with_storage_path(dir.to_string_lossy().to_string())
            .with_allow_placeholder_rpc_transport(true);
        let mut client = SdkClient::new(config).await.unwrap();
        client
            .initialize()
            .await
            .expect("initialize with storage dir");
        client.kv_set("k", b"v").await.unwrap();
        assert_eq!(client.kv_get("k").await.unwrap(), Some(b"v".to_vec()));
        client.shutdown().await.unwrap();

        assert!(dir.join("messaging_storage.db").is_file());
        assert!(dir.join("updates_storage.db").is_file());
        assert!(dir.join("file_cache").is_dir());
    }

    /// D-SDK-FFI-01: an existing file passed as `storage_path` is a configuration error.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_sdk_client_rejects_existing_file_storage_path() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("legacy");
        std::fs::write(&file, b"x").unwrap();
        let config = SdkConfig::new("https://api.example.com")
            .with_storage_path(file.to_string_lossy().to_string())
            .with_allow_placeholder_rpc_transport(true);
        let mut client = SdkClient::new(config).await.unwrap();
        let err = client
            .initialize()
            .await
            .expect_err("file must be rejected");
        assert!(matches!(err, SdkError::ConfigurationError(_)), "{err:?}");
        assert!(err.to_string().contains("storage_path must be a directory"));
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
    }

    /// D-SDK-FFI-01: `SdkConfig::validate` rejects a database file name as `storage_path`.
    #[test]
    fn test_sdk_config_validate_rejects_database_file_name_storage_path() {
        let config =
            SdkConfig::new("https://api.example.com").with_storage_path("./messaging_storage.db");
        let err = config
            .validate()
            .expect_err("db file name must be rejected");
        assert!(err.to_string().contains("storage_path must be a directory"));
    }
}
