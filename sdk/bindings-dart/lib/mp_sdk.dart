/// Owl SDK for Dart and Flutter
///
/// This library provides access to Owl SDK functionality including
/// authentication, file management, and messaging capabilities.
library mp_sdk;

export 'src/sdk_client.dart';
export 'src/auth.dart' show AuthManager;
export 'src/error.dart';
export 'src/im_client.dart'
    show ImClient, ImEncryption, ImPushTokenProvider, ImSendState, ImSendStatus;
export 'src/platform_host.dart';
export 'src/file.dart'
    show
        CachedFileHandle,
        FileCacheLookupOptions,
        FileCacheReconcileReport,
        FileClient,
        FileManager,
        FileSendRecord,
        MediaTask,
        MediaTaskStatus,
        FileTransferKind,
        FileTransferStatus,
        FileTransferTask,
        FileVariantKind,
        FileVariantSpec;
export 'src/messaging.dart'
    show
        MessagingClient,
        MessageListener,
        ConnectionStateListener,
        HoleMetricsSnapshot,
        E2eeMetricsSnapshot,
        SdkDialogId,
        SdkDialogSummary,
        SdkDialogPage;
export 'src/product_facade.dart'
    show
        ProductCapability,
        ProductCapabilityGap,
        ProductCapabilitySummary,
        ProductCapabilityStatus,
        ProductFacadeCapabilities,
        ProductChannelMessagesFacade,
        ProductFeedMediaFacade,
        ProductGroupMessagesFacade,
        ProductPrivateMessagesFacade,
        ProductSdkFacade;
export 'src/types.dart';
export 'src/exceptions.dart';
export 'src/library_loader.dart' show LibraryLoader;
export 'src/flutter_plugin.dart' show MpSdkPlugin;
