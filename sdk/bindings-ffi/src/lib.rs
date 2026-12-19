//! Owl SDK FFI Layer
//!
//! This crate provides Foreign Function Interface (FFI) bindings for the Owl SDK
//! using Mozilla's UniFFI framework. It enables the core Rust SDK to be used from
//! multiple programming languages including Kotlin, Swift, Python, and more.

#![allow(unused_qualifications, clippy::new_without_default)]
#![allow(clippy::empty_line_after_doc_comments)]

// UniFFI's generated wrappers call `::uniffi::rust_future_new` by absolute path.
// Route that constructor through the ARM64 Android size optimization; keep the
// upstream definitions for the generated ABI and all other UniFFI operations.
#[cfg(any(test, all(target_os = "android", target_arch = "aarch64")))]
extern crate self as uniffi;
#[cfg(any(test, all(target_os = "android", target_arch = "aarch64")))]
extern crate uniffi as uniffi_runtime;
#[cfg(any(test, all(target_os = "android", target_arch = "aarch64")))]
pub(crate) use uniffi_future::rust_future_new;
#[cfg(any(test, all(target_os = "android", target_arch = "aarch64")))]
pub(crate) use uniffi_runtime::{deps, *};

#[cfg(feature = "animation")]
mod animation;
#[cfg(feature = "p2p")]
mod app_p2p;
mod auth;
#[cfg(feature = "im")]
#[allow(dead_code)]
mod callbacks;
#[cfg(feature = "legacy-client")]
mod dart_c_abi;
mod error;
mod file;
mod helpers;
#[cfg(feature = "host")]
mod host;
#[cfg(feature = "im")]
mod im_client;
#[cfg(feature = "im")]
mod messaging;
#[cfg(feature = "p2p")]
mod p2p;
#[cfg(feature = "p2p")]
mod p2p_discovery;
#[allow(dead_code)]
mod platform;
mod runtime;
/// UDL composition and feature filtering shared with build.rs.
#[allow(dead_code)]
mod udl_filter;
#[cfg(any(test, all(target_os = "android", target_arch = "aarch64")))]
mod uniffi_future;

// Property-based tests (only in test builds)
#[cfg(test)]
mod async_property_test;
#[cfg(test)]
mod auth_property_tests;
#[cfg(test)]
mod error_property_tests;
#[cfg(test)]
mod file_property_tests;
#[cfg(all(test, feature = "im"))]
mod messaging_property_tests;
#[cfg(all(test, feature = "p2p"))]
mod p2p_discovery_property_tests;
#[cfg(all(test, feature = "p2p"))]
mod p2p_property_tests;

// Re-export all the types that are used in the UDL
#[cfg(feature = "animation")]
pub use animation::AnimationManager;
#[cfg(feature = "p2p")]
pub use app_p2p::{
    P2pClient, P2pConnection, P2pDelivery, P2pMailboxAcknowledgement, P2pMailboxBatch,
    P2pMailboxItem, P2pPeer, P2pPeerEvent, P2pPeerId, P2pPeerState, P2pPeerSubscription,
    P2pReceivedMessage, P2pSendReceipt,
};
pub use auth::{AuthEventListener, AuthManager};
pub use error::{PlatformRequestFailure, SdkError};
pub use file::{
    FileClient, FileManager, FileOperationListener, PlatformMediaCompositionProcessor,
    PlatformMediaProcessor, ProgressListener,
};
#[cfg(feature = "p2p")]
pub use helpers::P2pMailboxSyncSummary;
pub use helpers::{
    AuthStatus, AuthToken, FileInfo, FileOperation, FileOperationStatus, FileSendRecord,
    FileTransferConnectionConfig, FileTransferKind, FileTransferStatus, FileTransferTask,
    FileTransportMode, LogLevel, MediaTask, MediaTaskStatus, NetworkStats, SessionInfo,
    StorageBackendType, StorageStats,
};
#[cfg(feature = "im")]
pub use helpers::{
    DialogId, DialogPeerType, E2eePrivateStoreBackendType, FileRuntimeDiagnostic, PeerId, PeerType,
    SdkUpdateEvent, SdkUpdateListener,
};
#[cfg(feature = "legacy-client")]
pub use helpers::{SdkClient, SdkConfig};
#[cfg(feature = "host")]
pub use host::{
    AppFileClient, AppSession, AppVideoTask, AuthClient, AuthPrompt, Authorization,
    AuthorizeResult, BindOptions, BridgeCallError, CompressImageOptions, CompressVideoOptions,
    CompressedImage, ConsentCallback, ConsentDecision, ConsentPrompt, ConsentScope, EventListener,
    HostTokenRefreshReason, LaunchCheckError, LaunchPlan, LaunchTrackEvent, LaunchTrackEventKind,
    LoggingConfig, MediaClient, MediaImageFormat, MpConfig, MpSdk, MpSdkBuilder,
    NativeAccountError, NativeLoginIdKind, NativeLoginProof, NativeOtpPurpose, OpenFileQueue,
    PlatformConsentUi, PlatformDeviceSigner, PlatformHostUserTokenProvider,
    PlatformSecureCredentialStore, ReadinessAccount, ReadinessConnection, ReadinessFoundation,
    ReadinessIm, ReadinessP2p, ReadinessStore, ReadinessVector, RequestClient, SdkLogSink,
    SdkModule, SecureStorage, StoreClient, Subscription, TrackClient, TrackFlushResult,
    TranscodeVideoOptions, TrustedRequestHeader, TrustedRequestMethod, TrustedRequestOptions,
    TrustedRequestResponse, UserInfo, VideoAudioCodec, VideoCodec, VideoContainer, VideoQuality,
    VirtualPathResolver,
};
#[cfg(all(feature = "host", feature = "im"))]
pub use host::{ImMessageEvent, ImMessageListener, MpWire2Config};
#[cfg(feature = "im")]
pub use im_client::{
    ImClient, ImEncryption, ImPushTokenProvider, ImSendState, ImSendStatus, PlatformImDeviceSigner,
    PlatformImOpenError,
};
#[cfg(all(feature = "host", feature = "im"))]
pub use im_client::{ImHistoryMessage, ImHistoryPage, ImHistoryQuery};
#[cfg(feature = "im")]
pub use messaging::{
    ConnectionState, ConnectionStateListener, E2eeMetricsSnapshot, HoleMetricsSnapshot, Message,
    MessageListener, MessagingClient, SdkDialogId, SdkDialogPage, SdkDialogSummary,
};
#[cfg(feature = "host")]
pub use mp_sdk_core::app_store::{KvEntry, KvPage, StoreInfo, SyncReport};
#[cfg(feature = "host")]
pub use mp_sdk_core::open_files::OpenFileMetadata;
#[cfg(feature = "p2p")]
pub use p2p::{P2pChatService, P2pDeliveryAck, P2pServerState, P2pTransportCapability};
#[cfg(feature = "p2p")]
pub use p2p_discovery::P2pDiscoveryService;

// Include the UniFFI-generated scaffolding code
uniffi::include_scaffolding!("api");

/// Initialize logging for the SDK
pub fn init_logging(level: LogLevel) {
    use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, Layer};

    let filter = match level {
        LogLevel::Trace => tracing::Level::TRACE,
        LogLevel::Debug => tracing::Level::DEBUG,
        LogLevel::Info => tracing::Level::INFO,
        LogLevel::Warn => tracing::Level::WARN,
        LogLevel::Error => tracing::Level::ERROR,
    };

    // Only initialize once
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer()
                    .with_target(false)
                    .with_level(true)
                    .with_filter(tracing_subscriber::filter::LevelFilter::from_level(filter)),
            )
            .init();
    });

    tracing::info!("Owl SDK FFI logging initialized at level: {:?}", level);
}

/// Get the SDK version
pub fn sdk_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Get the Git SHA of the build
pub fn sdk_git_sha() -> String {
    option_env!("VERGEN_GIT_SHA")
        .unwrap_or("unknown")
        .to_owned()
}

#[no_mangle]
pub extern "C" fn mp_sdk_ffi_version() -> *mut std::os::raw::c_char {
    std::ffi::CString::new(sdk_version())
        .expect("sdk version contains no interior nul")
        .into_raw()
}

#[no_mangle]
pub extern "C" fn mp_sdk_ffi_git_sha() -> *mut std::os::raw::c_char {
    std::ffi::CString::new(sdk_git_sha())
        .expect("git sha contains no interior nul")
        .into_raw()
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_free_string(ptr: *mut std::os::raw::c_char) {
    if !ptr.is_null() {
        let _ = std::ffi::CString::from_raw(ptr);
    }
}

/// Create a new SDK client with the given configuration
#[cfg(feature = "legacy-client")]
pub fn create_client(config: SdkConfig) -> std::sync::Arc<SdkClient> {
    std::sync::Arc::new(SdkClient::new(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loads the comprehensive interface for assertions covering legacy exported names.
    fn full_binding_definition() -> String {
        udl_filter::filter_api_udl(&udl_filter::FILTERED_FEATURES.into_iter().collect()).unwrap()
    }

    #[test]
    fn test_version_info() {
        let version = sdk_version();
        assert!(!version.is_empty());

        let git_sha = sdk_git_sha();
        assert!(!git_sha.is_empty());
    }

    #[test]
    fn test_logging_init() {
        init_logging(LogLevel::Info);
        // Should not panic on second call
        init_logging(LogLevel::Debug);
    }

    #[cfg(feature = "legacy-client")]
    #[tokio::test]
    async fn test_create_client() {
        let config = SdkConfig::default();

        let client = create_client(config);
        assert!(!client.is_ready().await);
    }

    #[test]
    #[cfg(feature = "p2p")]
    fn test_p2p_mailbox_sync_is_exposed_in_udl() {
        let udl = full_binding_definition();

        assert!(udl.contains("dictionary P2pMailboxSyncSummary"));
        assert!(udl.contains("P2pMailboxSyncSummary sync_p2p_mailbox_once"));
        assert!(udl.contains("void trigger_updates_sync_once()"));
        assert!(udl.contains("void configure_protocol_runtime_with_storage_and_app_id"));
    }

    #[test]
    fn test_local_dialog_summary_api_is_exposed_in_udl() {
        let udl = full_binding_definition();

        assert!(udl.contains("dictionary SdkDialogId"));
        assert!(udl.contains("dictionary SdkDialogSummary"));
        assert!(udl.contains("dictionary SdkDialogPage"));
        assert!(udl.contains("SdkDialogPage get_local_dialogs_page"));
        assert!(udl.contains("SdkDialogSummary? get_local_dialog("));
        assert!(udl.contains("SdkDialogSummary? get_local_dialog_by_id"));
    }

    #[test]
    fn test_checked_moderation_report_apis_are_exposed_in_udl() {
        let udl = full_binding_definition();

        assert!(udl.contains("void report_channel_spam("));
        assert!(udl.contains("void report_channel_antispam_false_positive("));
        assert!(udl.contains("[Error]\ninterface SdkError"));
        assert!(udl.contains("ApiError(PlatformRequestFailure failure);"));
    }

    #[test]
    fn test_authorization_ttl_raw_api_is_exposed_in_udl() {
        let udl = full_binding_definition();

        assert!(udl.contains("sequence<u8> account_set_authorization_ttl_raw("));
    }

    #[test]
    fn test_init_connection_raw_api_is_exposed_across_native_bindings() {
        let udl = full_binding_definition();
        let c_abi = include_str!("dart_c_abi.rs");
        let dart_header = include_str!("../../bindings-dart/lib/src/mp_sdk_ffi.h");
        let dart_bindings = include_str!("../../bindings-dart/lib/src/bindings.dart");
        let android_bindings =
            include_str!("../../platforms/android/src/main/kotlin/co/mp/sdk/mp_sdk_ffi.kt");
        let ios_bindings = include_str!("../../platforms/ios/Sources/MpSdk/MpSdk.swift");

        assert!(udl.contains("sequence<u8> init_connection_raw("));
        assert!(c_abi.contains("mp_sdk_ffi_messaging_client_init_connection_raw"));
        assert!(dart_header.contains("mp_sdk_ffi_messaging_client_init_connection_raw"));
        assert!(dart_bindings.contains("mp_sdk_ffi_messaging_client_init_connection_raw"));
        assert!(android_bindings.contains("messagingclient_init_connection_raw"));
        assert!(ios_bindings.contains("initConnectionRaw"));
    }

    #[test]
    fn test_messages_get_dh_config_raw_api_is_exposed_across_native_bindings() {
        let udl = full_binding_definition();
        let c_abi = include_str!("dart_c_abi.rs");
        let dart_header = include_str!("../../bindings-dart/lib/src/mp_sdk_ffi.h");
        let dart_bindings = include_str!("../../bindings-dart/lib/src/bindings.dart");
        let android_bindings =
            include_str!("../../platforms/android/src/main/kotlin/co/mp/sdk/mp_sdk_ffi.kt");
        let ios_bindings = include_str!("../../platforms/ios/Sources/MpSdk/MpSdk.swift");

        assert!(udl.contains("sequence<u8> messages_get_dh_config_raw("));
        assert!(c_abi.contains("mp_sdk_ffi_messaging_client_messages_get_dh_config_raw"));
        assert!(dart_header.contains("mp_sdk_ffi_messaging_client_messages_get_dh_config_raw"));
        assert!(dart_bindings.contains("mp_sdk_ffi_messaging_client_messages_get_dh_config_raw"));
        assert!(android_bindings.contains("messagingclient_messages_get_dh_config_raw"));
        assert!(ios_bindings.contains("messagesGetDhConfigRaw"));
    }

    #[test]
    fn test_dart_c_abi_exports_checked_moderation_report_calls() {
        let c_abi = include_str!("dart_c_abi.rs");

        assert!(c_abi.contains("mp_sdk_ffi_messaging_client_report_channel_spam"));
        assert!(
            c_abi.contains("mp_sdk_ffi_messaging_client_report_channel_antispam_false_positive")
        );
    }

    #[test]
    fn test_dart_c_abi_exports_authorization_ttl_raw_call() {
        let c_abi = include_str!("dart_c_abi.rs");
        let header = include_str!("../../bindings-dart/lib/src/mp_sdk_ffi.h");
        let dart_bindings = include_str!("../../bindings-dart/lib/src/bindings.dart");

        assert!(c_abi.contains("mp_sdk_ffi_messaging_client_account_set_authorization_ttl_raw"));
        assert!(header.contains("mp_sdk_ffi_messaging_client_account_set_authorization_ttl_raw"));
        assert!(
            dart_bindings.contains("mp_sdk_ffi_messaging_client_account_set_authorization_ttl_raw")
        );
    }

    #[test]
    #[cfg(all(feature = "p2p", feature = "legacy-client"))]
    fn test_p2p_call_media_recorder_json_records_platform_commands() {
        let input = r#"{
            "engine":"WebRtcRs",
            "signals":[
                {
                    "call_id":"call-ffi",
                    "sender_device":{"app_id":9,"account_id":100,"device_id":7},
                    "target_device":{"app_id":9,"account_id":200,"device_id":8},
                    "signal_type":"Offer",
                    "payload":{"kind":"Offer","body":"v=0\\r\\no=- 1","sdp_mid":null,"sdp_m_line_index":null},
                    "created_at":1710000000000
                },
                {
                    "call_id":"call-ffi",
                    "sender_device":{"app_id":9,"account_id":100,"device_id":7},
                    "target_device":{"app_id":9,"account_id":200,"device_id":8},
                    "signal_type":"Ice",
                    "payload":{"kind":"Ice","body":"candidate:1 1 udp 1 127.0.0.1 3478 typ host","sdp_mid":"0","sdp_m_line_index":0},
                    "created_at":1710000000001
                }
            ]
        }"#;

        let input = std::ffi::CString::new(input).unwrap();
        let mut output_ptr: *mut std::os::raw::c_char = std::ptr::null_mut();
        let result = unsafe {
            crate::dart_c_abi::mp_sdk_ffi_record_p2p_call_media_commands_json(
                input.as_ptr(),
                &mut output_ptr,
            )
        };

        assert_eq!(result, 0);
        assert!(!output_ptr.is_null());
        let output = unsafe {
            let value = std::ffi::CStr::from_ptr(output_ptr)
                .to_str()
                .unwrap()
                .to_owned();
            mp_sdk_ffi_free_string(output_ptr);
            value
        };
        let decoded: serde_json::Value = serde_json::from_str(&output).unwrap();

        assert_eq!(decoded["engine"], "WebRtcRs");
        assert_eq!(decoded["commands"][0]["type"], "set_remote_offer");
        assert_eq!(decoded["commands"][0]["call_id"], "call-ffi");
        assert_eq!(decoded["commands"][1]["type"], "add_remote_ice_candidate");
        assert_eq!(decoded["commands"][1]["sdp_mid"], "0");
    }

    #[test]
    #[cfg(all(feature = "p2p", feature = "legacy-client"))]
    fn test_p2p_call_media_recorder_json_rejects_livekit_protocol() {
        let input = r#"{
            "engine":"LiveKitRustSdk",
            "signals":[
                {
                    "call_id":"call-ffi",
                    "sender_device":{"app_id":9,"account_id":100,"device_id":7},
                    "target_device":{"app_id":9,"account_id":200,"device_id":8},
                    "signal_type":"Offer",
                    "payload":{"kind":"Offer","body":"v=0\\r\\no=- 1","sdp_mid":null,"sdp_m_line_index":null},
                    "created_at":1710000000000
                }
            ]
        }"#;

        let input = std::ffi::CString::new(input).unwrap();
        let mut output_ptr: *mut std::os::raw::c_char = std::ptr::null_mut();
        let result = unsafe {
            crate::dart_c_abi::mp_sdk_ffi_record_p2p_call_media_commands_json(
                input.as_ptr(),
                &mut output_ptr,
            )
        };

        assert_eq!(result, 4);
        assert!(output_ptr.is_null());
        let error = unsafe { crate::dart_c_abi::mp_sdk_ffi_last_error_message() };
        assert!(!error.is_null());
        let error = unsafe {
            let value = std::ffi::CStr::from_ptr(error).to_str().unwrap().to_owned();
            mp_sdk_ffi_free_string(error);
            value
        };
        assert!(error.contains("does not consume SDK P2P call signals"));
    }
}
