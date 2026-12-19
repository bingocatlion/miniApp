//! Owl SDK Core
//!
//! This crate provides the core functionality for the Owl SDK, including
//! authentication, file management, and messaging capabilities.
//!
//! # Features
//!
//! - **Authentication**: Secure user authentication and token management
//! - **File Operations**: Upload, download, and manage files with progress tracking
//! - **Messaging** (feature `im`): Real-time messaging with WebSocket connectivity
//! - **Cross-platform**: Designed to work across multiple platforms via FFI bindings
//! - **Logging**: Comprehensive logging and tracing infrastructure
//! - **Storage**: Pluggable storage backends (SQLite, IndexedDB, Memory)
//!
//! # Cargo features (f6 design D4)
//!
//! The default build (`file`, `media`, `store`, `updates`, `request`, `native-tls`) does not
//! link `mp-im-protocol`. `im` (+ `im-group`, `p2p`) adds the IM client, `animation` the
//! animation player, and `management-{dev,tenant,ops}` the wasm32-only console surfaces.
//! `e2ee` is reserved and fails to compile.
//!
//! # Example (feature `im`)
//!
//! ```rust,no_run
//! # #[cfg(feature = "im")]
//! # mod im_demo {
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
//! # }
//! ```

// Reserved feature: E2EE was removed upstream; P7 brings it back or rewrites it with MLS.
#[cfg(feature = "e2ee")]
compile_error!(
    "feature `e2ee` is reserved until MVP5 (D15): upstream removed E2EE and P7 brings it back \
     or rewrites it with MLS; build without `e2ee`"
);

#[cfg(feature = "animation")]
pub mod animation;
pub mod api_client;
pub mod app_kv;
pub mod app_namespace;
#[cfg(feature = "updates")]
pub mod app_session;
#[cfg(all(feature = "store", feature = "updates"))]
pub mod app_store;
#[cfg(feature = "updates")]
pub mod app_token;
pub mod auth;
#[cfg(feature = "updates")]
pub mod bridge;
pub mod cache;
pub mod callbacks;
mod codes;
pub mod config;
#[cfg(feature = "updates")]
pub mod credential_store;
pub mod crypto;
pub mod data_models;
#[cfg(feature = "updates")]
pub mod developer_auth;
pub mod device_session;
pub mod error;
mod error_record;
pub mod errors;
pub mod facade;
pub mod file;
pub mod file_client;
pub mod file_client_enhanced;
pub mod file_manager;
pub mod file_models;
#[cfg(feature = "im")]
pub mod file_protocol_client;
pub mod file_resource_task;
pub mod file_transfer;
mod foundation_modules;
/// IM client, application sessions, Wire2 transport and incremental synchronization.
#[cfg(feature = "im")]
pub mod im;
#[cfg(feature = "im")]
pub mod integrated_sdk;
mod local_error;
mod local_error_codes;
pub mod lock;
/// Console management surfaces (wasm32 only; one `management-*` feature per artifact).
#[cfg(any(
    feature = "management-dev",
    feature = "management-tenant",
    feature = "management-ops"
))]
pub mod management;
pub mod media;
/// Mini-program distribution updates (events, manifest, launch); not the IM update stream.
#[cfg(feature = "updates")]
pub mod mini_updates;
#[cfg(feature = "updates")]
pub mod native_account;
#[cfg(feature = "file")]
pub mod open_files;
/// SDK peer-to-peer messaging (kept, disabled by default). Enable with the `p2p` cargo feature;
/// with it off nothing P2P is compiled or exported (user decision 2026-10-27).
#[cfg(feature = "p2p")]
pub mod p2p;
pub mod platform_adapter;
mod platform_error;
mod platform_http;
pub mod readiness;
#[cfg(not(target_arch = "wasm32"))]
pub mod runtime;
#[cfg(feature = "im")]
pub mod sdk_api;
#[cfg(feature = "im")]
pub mod secure_connection;
pub mod storage;
pub mod storage_layout;
#[cfg(feature = "im")]
pub mod storage_legacy;
pub mod storage_manager;
pub mod time;
pub mod traits;
#[cfg(all(feature = "request", feature = "updates"))]
pub mod trusted_request;
pub mod utils;
// Keep existing SDK module imports usable by native and Web hosts.
#[cfg(feature = "p2p")]
pub use im::dialog::conversations;
#[cfg(feature = "im")]
pub use im::sync::{sync_manager, update_state, updates};
#[cfg(feature = "im")]
pub use im::transport::{manager as transport_manager, wire2 as wire2_config};
#[cfg(feature = "im")]
pub use im::{
    adapter as im_protocol_adapter, client as messaging_client, dialog as dialog_id,
    group as group_channel_session, transport,
};

#[cfg(all(test, feature = "im-group"))]
mod group_channel_session_tests;

#[cfg(feature = "im")]
pub use im_protocol::protocol::FeedContentKindValue;

// Re-export logging initialization
pub use tracing;
pub use tracing_subscriber;

#[cfg(not(target_arch = "wasm32"))]
pub mod logging;

// Re-export main types for convenience
#[cfg(feature = "animation")]
pub use animation::{
    AnimationAssetId, AnimationCacheStats, AnimationFormat, AnimationManager,
    AnimationManagerConfig, AnimationMetadata, AnimationPixelFormat, AnimationPlaybackState,
    AnimationPlayerId, AnimationPlayerOptions, AnimationPlayerSnapshot, AnimationRenderFrame,
    AnimationRendererBackend, AnimationSource, MockAnimationRendererBackend,
    WebAnimationRendererBackend,
};
pub use app_namespace::AppNamespace;
pub use auth::{AuthManager, AuthToken, Credentials, SessionInfo};
#[cfg(feature = "im")]
pub use callbacks::ConnectionStateCallback;
#[cfg(feature = "im")]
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
#[cfg(feature = "im")]
pub use dialog_id::{DialogId, PeerType as DialogPeerType};
pub use error::{SdkError, SdkErrorKind, SdkResult};
pub use error_record::SdkErrorRecord;
#[cfg(feature = "updates")]
pub use facade::HostIdentity;
pub use facade::{MpConfig, MpSdk, MpSdkBuilder};
pub use file::{FileClient, FileManager, FileSendRecord, ProgressCallback, ProgressHandler};
#[cfg(not(target_arch = "wasm32"))]
pub use file_client_enhanced::{CancellationToken, EnhancedFileClient};
#[cfg(feature = "im")]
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
pub use foundation_modules::{ModuleSet, SdkModule};
#[cfg(feature = "im")]
pub use group_channel_session::{
    AccountSession, AllStickerSummary, ArchivedStickerSummary, AssistantCommandOptions,
    AssistantCommandResponse, AttachedStickerSetSummary, BotCommandInfo,
    ChannelForwardMessagesOptions, ChannelParticipantSummary, ChannelParticipantsSummary,
    ChatAdminRights, ChatListSummary, CustomEmojiDocumentSummary, DialogFilterSummary,
    DialogUnreadMarkSummary, DiscussionSummary, EmojiGroupSummary, EmojiListDocumentSummary,
    FavedStickerSummary, FeaturedStickerSummary, FeedMediaPublishOptions,
    MatchmakingActionResponse, MatchmakingCardOptions, MatchmakingCreateOptions,
    MatchmakingCreateResponse, MatchmakingGetResponse, MatchmakingSearchOptions,
    MatchmakingSearchResponse, MatchmakingSortOption, MatchmakingStatusFilter, MessageViewSummary,
    PeerDialogSummary, PeerId, PeerSettingsSummary, PeerType, ReactionSummary,
    RecentLocationSummary, RecentStickerSummary, ReplySummary, SavedDialogSummary, SavedGifSummary,
    SlowMode, StickerSetDocumentSummary, StickerSetSearchSummary, SuggestedDialogFilterSummary,
    TmpPasswordToken, UnreadMentionSummary,
};
#[cfg(feature = "im-group")]
pub use group_channel_session::{ChannelSession, GroupSession, PeerSession};
#[cfg(feature = "im")]
pub use im_protocol_adapter::{
    FileProtocolRpcTransport, FileProtocolRuntime, FileRuntimeDiagnostic,
};
pub use local_error::LocalErrorInfo;
pub use media::{MediaTask, MediaTaskInput, MediaTaskRequest, MediaTaskStatus};
#[cfg(feature = "im")]
pub use messaging_client::{ClientDeviceInfo, Message as MessagingMessage};
#[cfg(feature = "p2p")]
pub use p2p::{P2pConfig, P2pServerState, P2pService};
pub use platform_adapter::{get_current_platform, PlatformType, TransportType};
pub use platform_error::{PlatformError, RetryClass};
#[cfg(feature = "im")]
pub use sdk_api::{PushTokenProvider, SdkApi, SdkDialogPage, SdkDialogSummary};
pub use storage::{
    MemorySdkStorage, SdkStorage, SdkStorageConfig, SdkStorageStats, StorageBackend,
    StorageFactory, UnifiedStorageManager,
};
pub use storage_manager::create_storage_manager;
#[cfg(all(feature = "im", not(target_arch = "wasm32")))]
pub use storage_manager::RusqliteStorageManager;
#[cfg(not(feature = "im"))]
pub use storage_manager::SdkStorageManager;
#[cfg(feature = "im")]
pub use storage_manager::{DeviceRecord, ImProtocolClientStorage, SessionKey};
pub use storage_manager::{InMemoryStorageManager, StorageConfig, StorageManager, StorageStats};
#[cfg(feature = "im")]
pub use transport_manager::{TransportConfig, TransportManager, TransportState};
#[cfg(feature = "im")]
pub use update_state::{
    StateSyncHandler, UpdateApplyOutcome, UpdateStateMachine, UpdatesStateSnapshot,
};

#[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
pub use storage_manager::NativeStorageManager;

#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
pub use storage_manager::WasmStorageManager;

#[cfg(all(target_arch = "wasm32", feature = "sqlite", feature = "im"))]
pub use storage_manager::WasmSqliteStorageManager;
pub use traits::*;
pub type Result<T> = SdkResult<T>;

#[cfg(feature = "im")]
mod sdk_client;
#[cfg(feature = "im")]
pub use sdk_client::*;

static INIT: std::sync::Once = std::sync::Once::new();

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
