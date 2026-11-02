/// Compatibility export for the FFI-backed messaging client.
library mp_sdk.messaging_client;

export 'messaging.dart'
    show
        ConnectionStateListener,
        MessageListener,
        MessagingClient,
        HoleMetricsSnapshot,
        E2eeMetricsSnapshot,
        SdkDialogId,
        SdkDialogSummary,
        SdkDialogPage;
