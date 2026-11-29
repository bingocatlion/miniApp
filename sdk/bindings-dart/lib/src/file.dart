import 'dart:async';
import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

import 'auth.dart';
import 'bindings.dart' as ffi_bindings;
import 'error.dart';
import 'library_loader.dart';
import 'native_async.dart';
import 'types.dart' show FileInfo, FileRuntimeDiagnostic, ProgressInfo;

/// Progress callback for file operations.
typedef ProgressCallback = void Function(int current, int total);

/// Legacy progress callback used by early examples.
typedef ProgressInfoCallback = void Function(ProgressInfo progress);

/// Local cache variant kind used by cache-first file access.
enum FileVariantKind {
  original,
  centerCrop,
  compress,
  webmFirstFramePng,
  webmFrameSequence,
  custom;

  String toWire({String? customKind}) {
    switch (this) {
      case FileVariantKind.original:
        return 'original';
      case FileVariantKind.centerCrop:
        return 'center_crop';
      case FileVariantKind.compress:
        return 'compress';
      case FileVariantKind.webmFirstFramePng:
        return 'webm_first_frame_png';
      case FileVariantKind.webmFrameSequence:
        return 'webm_frame_sequence';
      case FileVariantKind.custom:
        final value = customKind?.trim();
        if (value == null || value.isEmpty) {
          throw InvalidInputError('Custom variant kind cannot be empty');
        }
        return value;
    }
  }
}

/// Variant descriptor for cache-first original and derived file access.
class FileVariantSpec {
  const FileVariantSpec({
    this.kind = FileVariantKind.original,
    this.width,
    this.height,
    this.format,
    this.quality,
    this.customKind,
  });

  const FileVariantSpec.original() : this();

  const FileVariantSpec.centerCrop(
    int width,
    int height, {
    String? format,
    int? quality,
  }) : this(
          kind: FileVariantKind.centerCrop,
          width: width,
          height: height,
          format: format,
          quality: quality,
        );

  final FileVariantKind kind;
  final int? width;
  final int? height;
  final String? format;
  final int? quality;
  final String? customKind;

  Map<String, dynamic> toJson() {
    final payload = <String, dynamic>{
      'kind': kind.toWire(customKind: customKind),
    };
    if (width != null) {
      payload['width'] = width;
    }
    if (height != null) {
      payload['height'] = height;
    }
    if (format != null && format!.trim().isNotEmpty) {
      payload['format'] = format;
    }
    if (quality != null) {
      payload['quality'] = quality;
    }
    return payload;
  }

  String toJsonString() => jsonEncode(toJson());
}

/// Options for cache-first file lookup and download.
class FileCacheLookupOptions {
  const FileCacheLookupOptions({
    this.bucket,
    this.forceRefresh = false,
    this.negativeCacheTtlSecs = 86400,
    this.chunkSize,
  });

  final String? bucket;
  final bool forceRefresh;
  final int negativeCacheTtlSecs;
  final int? chunkSize;

  Map<String, dynamic> toJson() {
    final payload = <String, dynamic>{
      'force_refresh': forceRefresh,
      'negative_cache_ttl_secs': negativeCacheTtlSecs,
    };
    if (bucket != null && bucket!.trim().isNotEmpty) {
      payload['bucket'] = bucket;
    }
    if (chunkSize != null) {
      payload['chunk_size'] = chunkSize;
    }
    return payload;
  }

  String toJsonString() => jsonEncode(toJson());
}

/// Cache-first local file handle returned by native SDK file cache APIs.
class CachedFileHandle {
  const CachedFileHandle({
    required this.fileId,
    required this.sourceFileId,
    required this.variantKey,
    required this.localPath,
    required this.size,
    required this.cacheHit,
    required this.cacheState,
    required this.fromNegativeCache,
    this.mimeType,
  });

  final String fileId;
  final String sourceFileId;
  final String variantKey;
  final String localPath;
  final String? mimeType;
  final int size;
  final bool cacheHit;
  final String cacheState;
  final bool fromNegativeCache;

  factory CachedFileHandle.fromJson(Map<String, dynamic> json) {
    return CachedFileHandle(
      fileId: json['file_id'] as String? ?? '',
      sourceFileId: json['source_file_id'] as String? ?? '',
      variantKey: json['variant_key'] as String? ?? 'original',
      localPath: json['local_path'] as String? ?? '',
      mimeType: json['mime_type'] as String?,
      size: (json['size'] as num?)?.toInt() ?? 0,
      cacheHit: json['cache_hit'] as bool? ?? false,
      cacheState: json['cache_state'] as String? ?? 'completed',
      fromNegativeCache: json['from_negative_cache'] as bool? ?? false,
    );
  }
}

/// Report returned after reconciling cache metadata and local files.
class FileCacheReconcileReport {
  const FileCacheReconcileReport({
    required this.removedMissingIndexEntries,
    required this.removedOrphanFiles,
    required this.removedOrphanBytes,
  });

  final int removedMissingIndexEntries;
  final int removedOrphanFiles;
  final int removedOrphanBytes;

  factory FileCacheReconcileReport.fromJson(Map<String, dynamic> json) {
    return FileCacheReconcileReport(
      removedMissingIndexEntries:
          (json['removed_missing_index_entries'] as num?)?.toInt() ?? 0,
      removedOrphanFiles: (json['removed_orphan_files'] as num?)?.toInt() ?? 0,
      removedOrphanBytes: (json['removed_orphan_bytes'] as num?)?.toInt() ?? 0,
    );
  }
}

/// Direction of a queued file transfer.
enum FileTransferKind {
  upload,
  download;

  int get ffiValue {
    switch (this) {
      case FileTransferKind.upload:
        return 0;
      case FileTransferKind.download:
        return 1;
    }
  }

  static FileTransferKind fromWire(String value) {
    switch (value) {
      case 'upload':
        return FileTransferKind.upload;
      case 'download':
        return FileTransferKind.download;
      default:
        throw InvalidInputError('Unknown transfer kind: $value');
    }
  }
}

/// Observable status of a queued file transfer.
enum FileTransferStatus {
  pending,
  running,
  pausing,
  paused,
  cancelling,
  cancelled,
  completed,
  failed;

  int get ffiValue {
    switch (this) {
      case FileTransferStatus.pending:
        return 0;
      case FileTransferStatus.running:
        return 1;
      case FileTransferStatus.pausing:
        return 2;
      case FileTransferStatus.paused:
        return 3;
      case FileTransferStatus.cancelling:
        return 4;
      case FileTransferStatus.cancelled:
        return 5;
      case FileTransferStatus.completed:
        return 6;
      case FileTransferStatus.failed:
        return 7;
    }
  }

  static FileTransferStatus fromWire(String value) {
    switch (value) {
      case 'pending':
        return FileTransferStatus.pending;
      case 'running':
        return FileTransferStatus.running;
      case 'pausing':
        return FileTransferStatus.pausing;
      case 'paused':
        return FileTransferStatus.paused;
      case 'cancelling':
        return FileTransferStatus.cancelling;
      case 'cancelled':
        return FileTransferStatus.cancelled;
      case 'completed':
        return FileTransferStatus.completed;
      case 'failed':
        return FileTransferStatus.failed;
      default:
        throw InvalidInputError('Unknown transfer status: $value');
    }
  }
}

/// Snapshot of a queued upload or download task.
class FileTransferTask {
  const FileTransferTask({
    required this.taskId,
    required this.kind,
    required this.status,
    required this.bucket,
    required this.totalBytes,
    required this.transferredBytes,
    required this.createdAt,
    required this.updatedAt,
    this.fileId,
    this.filename,
    this.localPath,
    this.errorMessage,
    this.failureCode,
    this.dedupeKey,
  });

  final String taskId;
  final FileTransferKind kind;
  final FileTransferStatus status;
  final String? fileId;
  final String? filename;
  final String? localPath;
  final String bucket;
  final int totalBytes;
  final int transferredBytes;
  final String? errorMessage;
  final String? failureCode;
  final String? dedupeKey;
  final int createdAt;
  final int updatedAt;

  factory FileTransferTask.fromJson(Map<String, dynamic> json) {
    return FileTransferTask(
      taskId: json['task_id'] as String,
      kind: FileTransferKind.fromWire(json['kind'] as String),
      status: FileTransferStatus.fromWire(json['status'] as String),
      fileId: json['file_id'] as String?,
      filename: json['filename'] as String?,
      localPath: json['local_path'] as String?,
      bucket: json['bucket'] as String,
      totalBytes: _readJsonInt(json, 'total_bytes'),
      transferredBytes: _readJsonInt(json, 'transferred_bytes'),
      errorMessage: json['error_message'] as String?,
      failureCode: json['failure_code'] as String?,
      dedupeKey: json['dedupe_key'] as String?,
      createdAt: _readJsonInt(json, 'created_at'),
      updatedAt: _readJsonInt(json, 'updated_at'),
    );
  }

  bool get isTerminal =>
      status == FileTransferStatus.completed ||
      status == FileTransferStatus.cancelled ||
      status == FileTransferStatus.failed;

  static int _readJsonInt(Map<String, dynamic> json, String field) {
    final value = json[field];
    if (value is int) {
      return value;
    }
    if (value is num && value.isFinite) {
      return value.toInt();
    }
    if (value is String) {
      final parsed = int.tryParse(value);
      if (parsed != null) {
        return parsed;
      }
    }
    throw InvalidInputError('Invalid transfer task integer field: $field');
  }
}

/// App-queryable record linking a file to an app-level sent message.
class FileSendRecord {
  const FileSendRecord({
    required this.recordId,
    required this.fileId,
    required this.recipient,
    required this.status,
    required this.createdAt,
    required this.updatedAt,
    this.caption,
    this.messageId,
    this.transferTaskId,
    this.errorMessage,
  });

  final String recordId;
  final String fileId;
  final String recipient;
  final String? caption;
  final String? messageId;
  final String? transferTaskId;
  final String status;
  final String? errorMessage;
  final int createdAt;
  final int updatedAt;

  factory FileSendRecord.fromJson(Map<String, dynamic> json) {
    return FileSendRecord(
      recordId: json['record_id'] as String,
      fileId: json['file_id'] as String,
      recipient: json['recipient'] as String,
      caption: json['caption'] as String?,
      messageId: json['message_id'] as String?,
      transferTaskId: json['transfer_task_id'] as String?,
      status: json['status'] as String,
      errorMessage: json['error_message'] as String?,
      createdAt: FileTransferTask._readJsonInt(json, 'created_at'),
      updatedAt: FileTransferTask._readJsonInt(json, 'updated_at'),
    );
  }
}

/// Observable status of a queued local media-processing task.
enum MediaTaskStatus {
  pending,
  running,
  cancelled,
  completed,
  failed;

  static MediaTaskStatus fromWire(String value) {
    switch (value) {
      case 'pending':
        return MediaTaskStatus.pending;
      case 'running':
        return MediaTaskStatus.running;
      case 'cancelled':
        return MediaTaskStatus.cancelled;
      case 'completed':
        return MediaTaskStatus.completed;
      case 'failed':
        return MediaTaskStatus.failed;
      default:
        throw InvalidInputError('Unknown media task status: $value');
    }
  }
}

/// Snapshot of a local media-processing task.
class MediaTask {
  const MediaTask({
    required this.taskId,
    required this.op,
    required this.status,
    required this.progress,
    required this.createdAtMs,
    required this.updatedAtMs,
    this.inputFileId,
    this.outputFileId,
    this.outputLocalPath,
    this.resultJson,
    this.error,
  });

  final String taskId;
  final String op;
  final MediaTaskStatus status;
  final double progress;
  final String? inputFileId;
  final String? outputFileId;
  final String? outputLocalPath;
  final String? resultJson;
  final String? error;
  final int createdAtMs;
  final int updatedAtMs;

  factory MediaTask.fromJson(Map<String, dynamic> json) {
    return MediaTask(
      taskId: json['task_id'] as String,
      op: json['op'] as String,
      status: MediaTaskStatus.fromWire(json['status'] as String),
      progress: (json['progress'] as num).toDouble(),
      inputFileId: json['input_file_id'] as String?,
      outputFileId: json['output_file_id'] as String?,
      outputLocalPath: json['output_local_path'] as String?,
      resultJson: json['result_json'] as String?,
      error: json['error'] as String?,
      createdAtMs: FileTransferTask._readJsonInt(json, 'created_at_ms'),
      updatedAtMs: FileTransferTask._readJsonInt(json, 'updated_at_ms'),
    );
  }
}

/// File client for direct upload/download operations.
class FileClient {
  FileClient(this.apiEndpoint, this.authManager, {int? appId}) {
    _bindings = ffi_bindings.MpSdkBindings(LibraryLoader.library);
    _initializeNative();
    if (appId != null) {
      _setAppId(appId);
    }
  }

  final String apiEndpoint;
  final AuthManager authManager;
  ffi.Pointer<ffi_bindings.FileClient>? _nativePtr;
  late final ffi_bindings.MpSdkBindings _bindings;
  bool _disposed = false;

  ffi.Pointer<ffi_bindings.FileClient> get nativePtr {
    _checkDisposed();
    final ptr = _nativePtr;
    if (ptr == null || ptr == ffi.nullptr) {
      throw InternalError('FileClient native pointer is not initialized');
    }
    return ptr;
  }

  void _initializeNative() {
    final apiEndpointPtr = apiEndpoint.toNativeUtf8();
    try {
      _nativePtr = _bindings.mp_sdk_ffi_file_client_new(
        apiEndpointPtr.cast(),
        authManager.nativePtr,
      );
      if (_nativePtr == ffi.nullptr) {
        throw InternalError('Failed to create native FileClient');
      }
    } finally {
      malloc.free(apiEndpointPtr);
    }
  }

  void _checkDisposed() {
    if (_disposed) {
      throw InternalError('FileClient has been disposed');
    }
  }

  /// Maps callback and synchronous errors to the file client's typed errors.
  void _checkError(int errorCode, [String? detail]) {
    _checkFileError(errorCode, 'file operation', detail);
  }

  void _setAppId(int appId) {
    _checkDisposed();
    final result = _bindings.mp_sdk_ffi_file_client_set_app_id(
      nativePtr,
      appId,
    );
    _checkError(result);
  }

  Future<void> setAppId(int appId) async {
    _setAppId(appId);
  }

  Future<int> appId() async {
    _checkDisposed();
    return _bindings.mp_sdk_ffi_file_client_get_app_id(nativePtr);
  }

  /// Starts a direct file upload and resolves with its native file ID.
  Future<String> uploadWithProgress(
    Uint8List fileData,
    String filename, {
    ProgressCallback? progressCallback,
  }) async {
    final client = nativePtr;
    final fileId = await awaitNativeString(_bindings, (callback) {
      return _submitFileBuffer(fileData, filename, (data, length, filenamePtr) {
        return _bindings.mp_sdk_ffi_file_client_upload_with_progress_async(
          client, data, length, filenamePtr, callback,
        );
      });
    }, _checkError);
    if (fileId == null) {
      throw FileOperationError('Upload failed - no file ID returned');
    }
    return fileId;
  }

  /// Starts a direct download and copies the returned bytes to Dart memory.
  Future<Uint8List> downloadWithProgress(
    String fileId, {
    ProgressCallback? progressCallback,
  }) async {
    final client = nativePtr;
    final bytes = await awaitNativeBytes(
      _bindings,
      (callback) => _submitFileString(
        fileId,
        (fileIdPtr) =>
            _bindings.mp_sdk_ffi_file_client_download_with_progress_async(
          client,
          fileIdPtr,
          callback,
        ),
      ),
      _checkError,
    );
    if (bytes == null) {
      throw FileOperationError('Download failed - no data returned');
    }
    return bytes;
  }

  /// Requests cancellation of the supplied native operation ID.
  Future<void> cancelOperation(String operationId) async {
    final client = nativePtr;
    await awaitNativeString(
      _bindings,
      (callback) => _submitFileString(
        operationId,
        (operationIdPtr) =>
            _bindings.mp_sdk_ffi_file_client_cancel_operation_async(
          client,
          operationIdPtr,
          callback,
        ),
      ),
      _checkError,
    );
  }

  List<FileRuntimeDiagnostic> drainFileRuntimeDiagnostics() {
    _checkDisposed();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      final result = _bindings
          .mp_sdk_ffi_file_client_drain_file_runtime_diagnostics_json(
        nativePtr,
        resultPtr,
      );
      _checkError(result);
      return _readDiagnostics(
        resultPtr.value,
        _bindings.mp_sdk_ffi_free_string,
      );
    } finally {
      malloc.free(resultPtr);
    }
  }

  void dispose() {
    if (_disposed) {
      return;
    }
    if (_nativePtr != null && _nativePtr != ffi.nullptr) {
      _bindings.mp_sdk_ffi_file_client_free(_nativePtr!);
    }
    _nativePtr = null;
    _disposed = true;
  }
}

/// High-level file manager with transfer queues and cache helpers.
class FileManager {
  /// Starts opening the native file cache.
  FileManager(this.fileClient) {
    _bindings = ffi_bindings.MpSdkBindings(LibraryLoader.library);
    _initialization = _initializeNative();
    // Each file operation observes the initialization result when it needs it.
    unawaited(_initialization.then<void>(
      (_) {},
      onError: (Object _, StackTrace __) {},
    ));
  }

  final FileClient fileClient;
  ffi.Pointer<ffi_bindings.FileManager>? _nativePtr;
  late final ffi_bindings.MpSdkBindings _bindings;
  late final Future<void> _initialization;
  bool _disposed = false;

  /// Waits for the cache and transfer manager to open on the native executor.
  Future<void> get ready async {
    _checkDisposed();
    await _initialization;
  }

  /// Installs or releases the handle returned by asynchronous initialization.
  Future<void> _initializeNative() async {
    final fileClientPtr = fileClient.nativePtr;
    final handle = await awaitNativeHandle(
      _bindings,
      (callback) =>
          _bindings.mp_sdk_ffi_file_manager_new_async(fileClientPtr, callback),
      _checkError,
    );
    if (handle == ffi.nullptr) {
      throw InternalError('Failed to create native FileManager');
    }
    final manager = handle.cast<ffi_bindings.FileManager>();
    if (_disposed) {
      _bindings.mp_sdk_ffi_file_manager_free(manager);
    } else {
      _nativePtr = manager;
    }
  }

  ffi.Pointer<ffi_bindings.FileManager> get nativePtr {
    _checkDisposed();
    final ptr = _nativePtr;
    if (ptr == null || ptr == ffi.nullptr) {
      throw InternalError('FileManager native pointer is not initialized');
    }
    return ptr;
  }

  void _checkDisposed() {
    if (_disposed) {
      throw InternalError('FileManager has been disposed');
    }
  }

  void _checkError(int errorCode, [String? detail]) {
    _checkFileError(errorCode, 'file management', detail);
  }

  /// Starts a managed upload and waits for its file ID.
  Future<String> uploadLargeFile(
    Uint8List fileData,
    String filename, {
    ProgressCallback? progressCallback,
  }) async {
    final data = _snapshotForInitialization(fileData);
    final fileId = await _nativeStringRequest(
      (manager, callback) => _submitFileBuffer(data, filename,
          (dataPtr, length, filenamePtr) {
        return _bindings.mp_sdk_ffi_file_manager_upload_large_file_async(
          manager, dataPtr, length, filenamePtr, callback,
        );
      }),
    );
    if (fileId == null) {
      throw FileOperationError('Large file upload failed - no file ID returned');
    }
    return fileId;
  }

  Future<String> uploadFile(
    Uint8List fileData,
    String filename, {
    ProgressInfoCallback? onProgress,
  }) {
    return uploadLargeFile(
      fileData,
      filename,
      progressCallback: onProgress == null
          ? null
          : (current, total) => onProgress(
                ProgressInfo(current: current, total: total),
              ),
    );
  }

  Future<FileInfo> getFileInfo(String fileId) async {
    return FileInfo(
      id: fileId,
      filename: fileId,
      size: 0,
    );
  }

  Future<List<FileRuntimeDiagnostic>> drainFileRuntimeDiagnostics() async {
    _checkDisposed();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result = _bindings
          .mp_sdk_ffi_file_manager_drain_file_runtime_diagnostics_json(
        nativePtr,
        resultPtr,
      );
      _checkError(result);
      return _readDiagnostics(
        resultPtr.value,
        _bindings.mp_sdk_ffi_free_string,
      );
    } finally {
      malloc.free(resultPtr);
    }
  }

  /// Downloads into Dart-owned memory and reports final transfer progress.
  Future<Uint8List> downloadFile(
    String fileId, {
    ProgressCallback? progressCallback,
    ProgressInfoCallback? onProgress,
  }) async {
    if (_nativePtr == null) await ready;
    final manager = nativePtr;
    final bytes = await awaitNativeBytes(
      _bindings,
      (callback) => _submitFileString(
        fileId,
        (fileIdPtr) => _bindings.mp_sdk_ffi_file_manager_download_file_async(
          manager, fileIdPtr, callback,
        ),
      ),
      _checkError,
    );
    if (bytes == null) {
      throw FileOperationError('File download failed - no data returned');
    }
    progressCallback?.call(bytes.length, bytes.length);
    onProgress?.call(ProgressInfo(current: bytes.length, total: bytes.length));
    return bytes;
  }

  /// Persists an upload and returns the native task snapshot.
  Future<FileTransferTask> enqueueUploadFile(
    Uint8List fileData,
    String filename,
  ) async {
    final data = _snapshotForInitialization(fileData);
    final task = await _nativeStringRequest(
      (manager, callback) => _submitFileBuffer(data, filename,
          (dataPtr, length, filenamePtr) {
        return _bindings.mp_sdk_ffi_file_manager_enqueue_upload_file_json_async(
          manager, dataPtr, length, filenamePtr, callback,
        );
      }),
    );
    return _decodeTransferTask(task);
  }

  Future<String> prepareLocalFileFromBytesJson(
    Uint8List fileData,
    String filename, {
    String? mimeType,
  }) async {
    _checkDisposed();
    final filenamePtr = filename.toNativeUtf8();
    final mimeTypePtr = _nullableStringToNative(mimeType);
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    final dataPtr = malloc<ffi.Uint8>(fileData.length);
    dataPtr.asTypedList(fileData.length).setAll(0, fileData);

    try {
      if (_nativePtr == null) await ready;
      final result = _bindings
          .mp_sdk_ffi_file_manager_prepare_local_file_from_bytes_json(
        nativePtr,
        dataPtr,
        fileData.length,
        filenamePtr.cast(),
        mimeTypePtr,
        resultPtr,
      );
      _checkError(result);
      return _readCString(resultPtr.value);
    } finally {
      malloc.free(filenamePtr);
      if (mimeTypePtr != ffi.nullptr) {
        malloc.free(mimeTypePtr);
      }
      malloc.free(dataPtr);
      malloc.free(resultPtr);
    }
  }

  Future<String> uploadCachedFileJson(
    String localFileId, {
    String? optionsJson,
  }) {
    return _cacheStringCommand(
      localFileId,
      optionsJson,
      _bindings.mp_sdk_ffi_file_manager_upload_cached_file_json,
    );
  }

  Future<String> prepareAndUploadFileFromBytesJson(
    Uint8List fileData,
    String filename, {
    String? mimeType,
    String? uploadOptionsJson,
    ProgressCallback? progressCallback,
  }) async {
    _checkDisposed();
    final filenamePtr = filename.toNativeUtf8();
    final mimeTypePtr = _nullableStringToNative(mimeType);
    final uploadOptionsPtr = _nullableStringToNative(uploadOptionsJson);
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    final dataPtr = malloc<ffi.Uint8>(fileData.length);
    dataPtr.asTypedList(fileData.length).setAll(0, fileData);

    try {
      if (_nativePtr == null) await ready;
      final result = _bindings
          .mp_sdk_ffi_file_manager_prepare_and_upload_file_from_bytes_json(
        nativePtr,
        dataPtr,
        fileData.length,
        filenamePtr.cast(),
        mimeTypePtr,
        uploadOptionsPtr,
        resultPtr,
      );
      _checkError(result);
      return _readCString(resultPtr.value);
    } finally {
      malloc.free(filenamePtr);
      if (mimeTypePtr != ffi.nullptr) {
        malloc.free(mimeTypePtr);
      }
      if (uploadOptionsPtr != ffi.nullptr) {
        malloc.free(uploadOptionsPtr);
      }
      malloc.free(dataPtr);
      malloc.free(resultPtr);
    }
  }

  /// Persists a cache download and returns its task snapshot.
  Future<FileTransferTask> enqueueDownloadFile(String fileId) async {
    final task = await _nativeStringRequest(
      (manager, callback) => _submitFileString(
        fileId,
        (fileIdPtr) =>
            _bindings.mp_sdk_ffi_file_manager_enqueue_download_file_json_async(
          manager, fileIdPtr, callback,
        ),
      ),
    );
    return _decodeTransferTask(task);
  }

  /// Persists a download with a local file destination.
  Future<FileTransferTask> enqueueDownloadFileToPath(
    String fileId,
    String localPath,
  ) async {
    final task = await _nativeStringRequest(
      (manager, callback) => _submitFileString(
        fileId,
        (fileIdPtr) => _submitFileString(
          localPath,
          (localPathPtr) => _bindings
              .mp_sdk_ffi_file_manager_enqueue_download_file_to_path_json_async(
            manager, fileIdPtr, localPathPtr, callback,
          ),
        ),
      ),
    );
    return _decodeTransferTask(task);
  }

  /// Requests pause for a single transfer and waits for its state update.
  Future<void> pauseTransfer(String taskId) async {
    await _nativeIdRequest(
      taskId, _bindings.mp_sdk_ffi_file_manager_pause_transfer_async,
    );
  }

  /// Requests resume for a single transfer and waits for its state update.
  Future<void> resumeTransfer(String taskId) async {
    await _nativeIdRequest(
      taskId, _bindings.mp_sdk_ffi_file_manager_resume_transfer_async,
    );
  }

  /// Requests cancel for a single transfer and waits for its state update.
  Future<void> cancelTransfer(String taskId) async {
    await _nativeIdRequest(
      taskId, _bindings.mp_sdk_ffi_file_manager_cancel_transfer_async,
    );
  }

  /// Requests retry for a single transfer and waits for its state update.
  Future<void> retryTransfer(String taskId) async {
    await _nativeIdRequest(
      taskId, _bindings.mp_sdk_ffi_file_manager_retry_transfer_async,
    );
  }

  /// Requests remove for a single transfer and waits for its state update.
  Future<void> removeTransfer(String taskId) async {
    await _nativeIdRequest(
      taskId, _bindings.mp_sdk_ffi_file_manager_remove_transfer_async,
    );
  }

  /// Updates the scheduler to pause all uploads.
  Future<void> pauseAllUploads() async {
    await _nativeStringRequest(
        _bindings.mp_sdk_ffi_file_manager_pause_all_uploads_async);
  }

  /// Updates the scheduler to pause all downloads.
  Future<void> pauseAllDownloads() async {
    await _nativeStringRequest(
        _bindings.mp_sdk_ffi_file_manager_pause_all_downloads_async);
  }

  /// Updates the scheduler to resume all uploads.
  Future<void> resumeAllUploads() async {
    await _nativeStringRequest(
        _bindings.mp_sdk_ffi_file_manager_resume_all_uploads_async);
  }

  /// Updates the scheduler to resume all downloads.
  Future<void> resumeAllDownloads() async {
    await _nativeStringRequest(
        _bindings.mp_sdk_ffi_file_manager_resume_all_downloads_async);
  }

  /// Reads the persisted state of one transfer.
  Future<FileTransferTask> getTransferTask(String taskId) async {
    final snapshot = await _nativeIdRequest(
      taskId, _bindings.mp_sdk_ffi_file_manager_get_transfer_task_json_async,
    );
    return _decodeTransferTask(snapshot);
  }

  /// Reads the current tasks matching the optional kind and status filters.
  Future<List<FileTransferTask>> listTransferTasks({
    FileTransferKind? kind,
    FileTransferStatus? status,
  }) async {
    final snapshot = await _nativeStringRequest(
      (manager, callback) =>
          _bindings.mp_sdk_ffi_file_manager_list_transfer_tasks_json_async(
        manager, kind?.ffiValue ?? -1, status?.ffiValue ?? -1, callback,
      ),
    );
    final decoded = jsonDecode(snapshot ?? '[]') as List<dynamic>;
    return decoded.cast<Map<String, dynamic>>().map(FileTransferTask.fromJson)
        .toList();
  }

  Future<FileSendRecord> recordFileSend({
    required String fileId,
    required String recipient,
    String? caption,
    String? messageId,
    String? transferTaskId,
  }) async {
    _checkDisposed();
    final fileIdPtr = fileId.toNativeUtf8();
    final recipientPtr = recipient.toNativeUtf8();
    final captionPtr =
        caption == null ? ffi.nullptr : caption.toNativeUtf8().cast<ffi.Char>();
    final messageIdPtr = messageId == null
        ? ffi.nullptr
        : messageId.toNativeUtf8().cast<ffi.Char>();
    final transferTaskIdPtr = transferTaskId == null
        ? ffi.nullptr
        : transferTaskId.toNativeUtf8().cast<ffi.Char>();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result =
          _bindings.mp_sdk_ffi_file_manager_record_file_send_json(
        nativePtr,
        fileIdPtr.cast(),
        recipientPtr.cast(),
        captionPtr,
        messageIdPtr,
        transferTaskIdPtr,
        resultPtr,
      );
      _checkError(result);
      return FileSendRecord.fromJson(
        jsonDecode(_readCString(resultPtr.value)) as Map<String, dynamic>,
      );
    } finally {
      malloc.free(fileIdPtr);
      malloc.free(recipientPtr);
      if (captionPtr != ffi.nullptr) {
        malloc.free(captionPtr);
      }
      if (messageIdPtr != ffi.nullptr) {
        malloc.free(messageIdPtr);
      }
      if (transferTaskIdPtr != ffi.nullptr) {
        malloc.free(transferTaskIdPtr);
      }
      malloc.free(resultPtr);
    }
  }

  Future<List<FileSendRecord>> listFileSendRecords({
    String? fileId,
    String? status,
  }) async {
    _checkDisposed();
    final fileIdPtr =
        fileId == null ? ffi.nullptr : fileId.toNativeUtf8().cast<ffi.Char>();
    final statusPtr =
        status == null ? ffi.nullptr : status.toNativeUtf8().cast<ffi.Char>();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result =
          _bindings.mp_sdk_ffi_file_manager_list_file_send_records_json(
        nativePtr,
        fileIdPtr,
        statusPtr,
        resultPtr,
      );
      _checkError(result);
      final decoded =
          jsonDecode(_readCString(resultPtr.value)) as List<dynamic>;
      return decoded
          .cast<Map<String, dynamic>>()
          .map(FileSendRecord.fromJson)
          .toList();
    } finally {
      if (fileIdPtr != ffi.nullptr) {
        malloc.free(fileIdPtr);
      }
      if (statusPtr != ffi.nullptr) {
        malloc.free(statusPtr);
      }
      malloc.free(resultPtr);
    }
  }

  Future<void> removeFileSendRecord(String recordId) => _taskCommand(
        recordId,
        _bindings.mp_sdk_ffi_file_manager_remove_file_send_record,
      );

  Future<int> removeFileSendRecordsForFile(String fileId) async {
    _checkDisposed();
    final fileIdPtr = fileId.toNativeUtf8();
    final countPtr = malloc<ffi.Uint64>();
    try {
      if (_nativePtr == null) await ready;
      final result = _bindings
          .mp_sdk_ffi_file_manager_remove_file_send_records_for_file(
        nativePtr,
        fileIdPtr.cast(),
        countPtr,
      );
      _checkError(result);
      return countPtr.value;
    } finally {
      malloc.free(fileIdPtr);
      malloc.free(countPtr);
    }
  }

  /// Applies a new limit for simultaneous uploads.
  Future<void> setUploadConcurrency(int limit) async {
    if (limit <= 0 || limit > 0xffffffff) {
      throw InvalidInputError('Upload concurrency must be a positive 32-bit value');
    }
    await _nativeStringRequest(
      (manager, callback) =>
          _bindings.mp_sdk_ffi_file_manager_set_upload_concurrency_async(
        manager, limit, callback,
      ),
    );
  }

  /// Applies a new limit for simultaneous downloads.
  Future<void> setDownloadConcurrency(int limit) async {
    if (limit <= 0 || limit > 0xffffffff) {
      throw InvalidInputError('Download concurrency must be a positive 32-bit value');
    }
    await _nativeStringRequest(
      (manager, callback) =>
          _bindings.mp_sdk_ffi_file_manager_set_download_concurrency_async(
        manager, limit, callback,
      ),
    );
  }

  /// Clears the cache and completes after its entries have been removed.
  Future<void> clearCache() async {
    await _nativeStringRequest(_bindings.mp_sdk_ffi_file_manager_clear_cache_async);
  }

  /// Reads the current size of the cache in bytes.
  Future<int> getCacheSize() async {
    final size = await _nativeStringRequest(
        _bindings.mp_sdk_ffi_file_manager_get_cache_size_async);
    return int.parse(size ?? '0');
  }

  Future<Map<String, dynamic>> ffmpegProbe() async {
    _checkDisposed();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result = _bindings.mp_sdk_ffi_file_manager_ffmpeg_probe_json(
        nativePtr,
        resultPtr,
      );
      _checkError(result);
      return jsonDecode(_readCString(resultPtr.value)) as Map<String, dynamic>;
    } finally {
      malloc.free(resultPtr);
    }
  }

  Future<Map<String, dynamic>> mediaCompositionCapabilities() async {
    _checkDisposed();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result = _bindings
          .mp_sdk_ffi_file_manager_media_composition_capabilities_json(
        nativePtr,
        resultPtr,
      );
      _checkError(result);
      return jsonDecode(_readCString(resultPtr.value)) as Map<String, dynamic>;
    } finally {
      malloc.free(resultPtr);
    }
  }

  Future<String> probeCachedMediaJson(String fileId) => _stringCommand(
      fileId, _bindings.mp_sdk_ffi_file_manager_probe_cached_media_json);

  Future<CachedFileHandle?> probeCachedFile(
    String fileId, {
    FileVariantSpec? variant,
  }) async {
    final jsonText = await _cacheStringCommand(
      fileId,
      variant?.toJsonString(),
      _bindings.mp_sdk_ffi_file_manager_probe_cached_file_json,
    );
    if (jsonText.trim() == 'null') {
      return null;
    }
    return CachedFileHandle.fromJson(
      jsonDecode(jsonText) as Map<String, dynamic>,
    );
  }

  Future<CachedFileHandle> getOrDownloadCachedFile(
    String fileId, {
    FileCacheLookupOptions options = const FileCacheLookupOptions(),
  }) async {
    final jsonText = await _cacheStringCommand(
      fileId,
      options.toJsonString(),
      _bindings.mp_sdk_ffi_file_manager_get_or_download_cached_file_json,
    );
    return CachedFileHandle.fromJson(
      jsonDecode(jsonText) as Map<String, dynamic>,
    );
  }

  Future<CachedFileHandle> getOrDownloadCachedVariant(
    String fileId,
    FileVariantSpec variant, {
    FileCacheLookupOptions options = const FileCacheLookupOptions(),
  }) async {
    _checkDisposed();
    final fileIdPtr = fileId.toNativeUtf8();
    final variantPtr = variant.toJsonString().toNativeUtf8();
    final optionsPtr = options.toJsonString().toNativeUtf8();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result = _bindings
          .mp_sdk_ffi_file_manager_get_or_download_cached_variant_json(
        nativePtr,
        fileIdPtr.cast(),
        variantPtr.cast(),
        optionsPtr.cast(),
        resultPtr,
      );
      _checkError(result);
      return CachedFileHandle.fromJson(
        jsonDecode(_readCString(resultPtr.value)) as Map<String, dynamic>,
      );
    } finally {
      malloc.free(fileIdPtr);
      malloc.free(variantPtr);
      malloc.free(optionsPtr);
      malloc.free(resultPtr);
    }
  }

  Future<String> getOrPrepareFileJson(
    String fileId, {
    String? optionsJson,
    ProgressCallback? progressCallback,
  }) {
    return _cacheStringCommand(
      fileId,
      optionsJson,
      _bindings.mp_sdk_ffi_file_manager_get_or_prepare_file_json,
    );
  }

  Future<String> getOrPrepareMediaJson(
    String fileId, {
    String? optionsJson,
    ProgressCallback? progressCallback,
  }) {
    return _cacheStringCommand(
      fileId,
      optionsJson,
      _bindings.mp_sdk_ffi_file_manager_get_or_prepare_media_json,
    );
  }

  Future<void> releaseUsableFile(String handleId) => _taskCommand(
        handleId,
        _bindings.mp_sdk_ffi_file_manager_release_usable_file,
      );

  Future<String> prepareAndUploadVideoWithCoverJson(
    String videoLocalFileId,
    String coverLocalFileId, {
    String? optionsJson,
    ProgressCallback? progressCallback,
  }) async {
    _checkDisposed();
    final videoLocalFileIdPtr = videoLocalFileId.toNativeUtf8();
    final coverLocalFileIdPtr = coverLocalFileId.toNativeUtf8();
    final optionsPtr = _nullableStringToNative(optionsJson);
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result = _bindings
          .mp_sdk_ffi_file_manager_prepare_and_upload_video_with_cover_json(
        nativePtr,
        videoLocalFileIdPtr.cast(),
        coverLocalFileIdPtr.cast(),
        optionsPtr,
        resultPtr,
      );
      _checkError(result);
      return _readCString(resultPtr.value);
    } finally {
      malloc.free(videoLocalFileIdPtr);
      malloc.free(coverLocalFileIdPtr);
      if (optionsPtr != ffi.nullptr) {
        malloc.free(optionsPtr);
      }
      malloc.free(resultPtr);
    }
  }

  Future<String> prepareAndUploadVideoExtractingCoverJson(
    String videoLocalFileId, {
    String? optionsJson,
    ProgressCallback? progressCallback,
  }) async {
    _checkDisposed();
    final videoLocalFileIdPtr = videoLocalFileId.toNativeUtf8();
    final optionsPtr = _nullableStringToNative(optionsJson);
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result = _bindings
          .mp_sdk_ffi_file_manager_prepare_and_upload_video_extracting_cover_json(
        nativePtr,
        videoLocalFileIdPtr.cast(),
        optionsPtr,
        resultPtr,
      );
      _checkError(result);
      return _readCString(resultPtr.value);
    } finally {
      malloc.free(videoLocalFileIdPtr);
      if (optionsPtr != ffi.nullptr) {
        malloc.free(optionsPtr);
      }
      malloc.free(resultPtr);
    }
  }

  Future<void> removeCachedVariant(
    String fileId,
    FileVariantSpec variant,
  ) async {
    _checkDisposed();
    final fileIdPtr = fileId.toNativeUtf8();
    final variantPtr = variant.toJsonString().toNativeUtf8();
    try {
      if (_nativePtr == null) await ready;
      _checkError(
        _bindings.mp_sdk_ffi_file_manager_remove_cached_variant_json(
          nativePtr,
          fileIdPtr.cast(),
          variantPtr.cast(),
        ),
      );
    } finally {
      malloc.free(fileIdPtr);
      malloc.free(variantPtr);
    }
  }

  Future<void> removeCachedFileFamily(String fileId) => _taskCommand(
        fileId,
        _bindings.mp_sdk_ffi_file_manager_remove_cached_file_family,
      );

  Future<FileCacheReconcileReport> reconcileCacheIndex() async {
    _checkDisposed();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result =
          _bindings.mp_sdk_ffi_file_manager_reconcile_cache_index_json(
        nativePtr,
        resultPtr,
      );
      _checkError(result);
      return FileCacheReconcileReport.fromJson(
        jsonDecode(_readCString(resultPtr.value)) as Map<String, dynamic>,
      );
    } finally {
      malloc.free(resultPtr);
    }
  }

  Future<String> decodeCachedWebmFirstFramePng(String fileId) => _stringCommand(
        fileId,
        _bindings
            .mp_sdk_ffi_file_manager_decode_cached_webm_first_frame_png,
      );

  Future<String> decodeCachedWebmFrameSequenceJson(
    String fileId, {
    int maxFrames = 120,
    int fallbackFrameIntervalMs = 33,
  }) async {
    _checkDisposed();
    final fileIdPtr = fileId.toNativeUtf8();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result = _bindings
          .mp_sdk_ffi_file_manager_decode_cached_webm_frame_sequence_json(
        nativePtr,
        fileIdPtr.cast(),
        maxFrames,
        fallbackFrameIntervalMs,
        resultPtr,
      );
      _checkError(result);
      return _readCString(resultPtr.value);
    } finally {
      malloc.free(fileIdPtr);
      malloc.free(resultPtr);
    }
  }

  Future<MediaTask> enqueueMediaTaskJson(String requestJson) async {
    final jsonText = await _stringCommand(
      requestJson,
      _bindings.mp_sdk_ffi_file_manager_enqueue_media_task_json,
    );
    return MediaTask.fromJson(jsonDecode(jsonText) as Map<String, dynamic>);
  }

  Future<MediaTask> enqueueMediaCompositionJson(String requestJson) async {
    final jsonText = await _stringCommand(
      requestJson,
      _bindings.mp_sdk_ffi_file_manager_enqueue_media_composition_json,
    );
    return MediaTask.fromJson(jsonDecode(jsonText) as Map<String, dynamic>);
  }

  Future<MediaTask> getMediaTask(String taskId) async {
    final jsonText = await _stringCommand(
      taskId,
      _bindings.mp_sdk_ffi_file_manager_get_media_task_json,
    );
    return MediaTask.fromJson(jsonDecode(jsonText) as Map<String, dynamic>);
  }

  Future<List<MediaTask>> listMediaTasks({MediaTaskStatus? status}) async {
    _checkDisposed();
    final statusPtr = status == null
        ? ffi.nullptr
        : status.name.toNativeUtf8().cast<ffi.Char>();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      final result =
          _bindings.mp_sdk_ffi_file_manager_list_media_tasks_json(
        nativePtr,
        statusPtr,
        resultPtr,
      );
      _checkError(result);
      final decoded =
          jsonDecode(_readCString(resultPtr.value)) as List<dynamic>;
      return decoded
          .cast<Map<String, dynamic>>()
          .map(MediaTask.fromJson)
          .toList();
    } finally {
      if (statusPtr != ffi.nullptr) {
        malloc.free(statusPtr);
      }
      malloc.free(resultPtr);
    }
  }

  Future<void> cancelMediaTask(String taskId) => _taskCommand(
        taskId,
        _bindings.mp_sdk_ffi_file_manager_cancel_media_task,
      );

  Future<void> _taskCommand(
    String taskId,
    int Function(
      ffi.Pointer<ffi_bindings.FileManager>,
      ffi.Pointer<ffi.Char>,
    )
        command,
  ) async {
    _checkDisposed();
    final taskIdPtr = taskId.toNativeUtf8();
    try {
      if (_nativePtr == null) await ready;
      _checkError(command(nativePtr, taskIdPtr.cast()));
    } finally {
      malloc.free(taskIdPtr);
    }
  }

  /// Keeps mutable input stable when the native handle is still opening.
  Uint8List _snapshotForInitialization(Uint8List data) =>
      _nativePtr == null ? Uint8List.fromList(data) : data;

  /// Submits a native completion after ensuring the manager is open.
  Future<String?> _nativeStringRequest(
    int Function(ffi.Pointer<ffi_bindings.FileManager>,
            ffi_bindings.StringResultCallbackPointer)
        submit,
  ) async {
    if (_nativePtr == null) await ready;
    final manager = nativePtr;
    return awaitNativeString(
      _bindings, (callback) => submit(manager, callback), _checkError,
    );
  }

  /// Submits a native operation with an owned copy of the identifier.
  Future<String?> _nativeIdRequest(
    String id,
    int Function(ffi.Pointer<ffi_bindings.FileManager>, ffi.Pointer<ffi.Char>,
            ffi_bindings.StringResultCallbackPointer)
        submit,
  ) =>
      _nativeStringRequest(
        (manager, callback) => _submitFileString(
          id, (ptr) => submit(manager, ptr, callback),
        ),
      );

  /// Decodes the task snapshot returned from native code.
  static FileTransferTask _decodeTransferTask(String? task) {
    if (task == null) {
      throw FileOperationError('File transfer task was not returned');
    }
    return FileTransferTask.fromJson(
      jsonDecode(task) as Map<String, dynamic>,
    );
  }

  Future<String> _stringCommand(
    String input,
    int Function(
      ffi.Pointer<ffi_bindings.FileManager>,
      ffi.Pointer<ffi.Char>,
      ffi.Pointer<ffi.Pointer<ffi.Char>>,
    )
        command,
  ) async {
    _checkDisposed();
    final inputPtr = input.toNativeUtf8();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      _checkError(command(nativePtr, inputPtr.cast(), resultPtr));
      return _readCString(resultPtr.value);
    } finally {
      malloc.free(inputPtr);
      malloc.free(resultPtr);
    }
  }

  Future<String> _cacheStringCommand(
    String fileId,
    String? payloadJson,
    int Function(
      ffi.Pointer<ffi_bindings.FileManager>,
      ffi.Pointer<ffi.Char>,
      ffi.Pointer<ffi.Char>,
      ffi.Pointer<ffi.Pointer<ffi.Char>>,
    )
        command,
  ) async {
    _checkDisposed();
    final fileIdPtr = fileId.toNativeUtf8();
    final payloadPtr = payloadJson == null
        ? ffi.nullptr
        : payloadJson.toNativeUtf8().cast<ffi.Char>();
    final resultPtr = malloc<ffi.Pointer<ffi.Char>>();
    try {
      if (_nativePtr == null) await ready;
      _checkError(command(nativePtr, fileIdPtr.cast(), payloadPtr, resultPtr));
      return _readCString(resultPtr.value);
    } finally {
      malloc.free(fileIdPtr);
      if (payloadPtr != ffi.nullptr) {
        malloc.free(payloadPtr);
      }
      malloc.free(resultPtr);
    }
  }

  ffi.Pointer<ffi.Char> _nullableStringToNative(String? value) {
    final trimmed = value?.trim();
    if (trimmed == null || trimmed.isEmpty) {
      return ffi.nullptr;
    }
    return trimmed.toNativeUtf8().cast<ffi.Char>();
  }

  String _readCString(ffi.Pointer<ffi.Char> ptr) {
    if (ptr == ffi.nullptr) {
      throw FileOperationError('Native string result was not returned');
    }
    try {
      return ptr.cast<Utf8>().toDartString();
    } finally {
      _bindings.mp_sdk_ffi_free_string(ptr);
    }
  }

  /// Releases the manager even if native initialization is still in progress.
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    final ptr = _nativePtr;
    if (ptr != null) {
      _bindings.mp_sdk_ffi_file_manager_free(ptr);
      _nativePtr = null;
    }
  }
}

List<FileRuntimeDiagnostic> _readDiagnostics(
  ffi.Pointer<ffi.Char> ptr,
  void Function(ffi.Pointer<ffi.Char>) freeString,
) {
  if (ptr == ffi.nullptr) {
    return const <FileRuntimeDiagnostic>[];
  }
  try {
    final decoded = jsonDecode(ptr.cast<Utf8>().toDartString());
    if (decoded is List<dynamic>) {
      return decoded
          .whereType<Map<String, dynamic>>()
          .map(FileRuntimeDiagnostic.fromMap)
          .toList(growable: false);
    }
    throw FileOperationError(
        'Native file diagnostics payload is not a JSON array');
  } finally {
    freeString(ptr);
  }
}

/// Holds a UTF-8 input only for the native submission that copies it.
int _submitFileString(String value, int Function(ffi.Pointer<ffi.Char>) submit) {
  if (value.contains('\u0000')) {
    throw InvalidInputError('File parameters cannot contain a NUL character');
  }
  final ptr = value.toNativeUtf8();
  try {
    return submit(ptr.cast());
  } finally {
    malloc.free(ptr);
  }
}

/// Holds an upload buffer only while the native bridge is copying it.
int _submitFileBuffer(
  Uint8List bytes,
  String filename,
  int Function(ffi.Pointer<ffi.Uint8>, int, ffi.Pointer<ffi.Char>) submit,
) {
  return _submitFileString(filename, (filenamePtr) {
    final data = bytes.isEmpty ? ffi.nullptr : malloc<ffi.Uint8>(bytes.length);
    try {
      if (data != ffi.nullptr) {
        data.asTypedList(bytes.length).setAll(0, bytes);
      }
      return submit(data, bytes.length, filenamePtr);
    } finally {
      if (data != ffi.nullptr) malloc.free(data);
    }
  });
}

/// Maps native file status and optional callback diagnostics to Dart errors.
void _checkFileError(int errorCode, String operation, [String? detail]) {
  String message(String fallback) =>
      detail == null || detail.isEmpty ? fallback : '$fallback: $detail';

  switch (errorCode) {
    case 0:
      return;
    case 1:
      throw NetworkError(message('Network error during $operation'));
    case 2:
      throw AuthenticationError(message('Authentication required for $operation'));
    case 3:
      throw FileOperationError(message('File operation failed during $operation'));
    case 4:
      throw InvalidInputError(message('Invalid file operation parameters'));
    case 5:
      throw OperationCancelledError();
    case 6:
      throw StorageError(message('Storage error during $operation'));
    default:
      throw UnknownError(message('Unknown file operation error: $errorCode'));
  }
}
