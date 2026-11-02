/// Compatibility export for the FFI-backed file transfer system.
library mp_sdk.file_manager;

export 'file.dart'
    show
        FileClient,
        FileManager,
        FileSendRecord,
        FileTransferKind,
        FileTransferStatus,
        FileTransferTask,
        ProgressCallback;
