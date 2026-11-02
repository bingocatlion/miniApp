/// File manager for the Owl SDK Flutter plugin.
library mp_sdk_flutter.file_manager;

import 'dart:convert';
import 'dart:typed_data';

import 'package:mp_sdk/src/file.dart' as dart_file;

import 'auth_manager.dart';
import 'config.dart';
import 'exceptions.dart';
import 'types.dart';

/// Direction of a queued file transfer.
enum FileTransferKind {
  upload,
  download;

  static FileTransferKind fromDart(dart_file.FileTransferKind kind) {
    switch (kind) {
      case dart_file.FileTransferKind.upload:
        return FileTransferKind.upload;
      case dart_file.FileTransferKind.download:
        return FileTransferKind.download;
    }
  }

  dart_file.FileTransferKind toDart() {
    switch (this) {
      case FileTransferKind.upload:
        return dart_file.FileTransferKind.upload;
      case FileTransferKind.download:
        return dart_file.FileTransferKind.download;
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

  static FileTransferStatus fromDart(dart_file.FileTransferStatus status) {
    switch (status) {
      case dart_file.FileTransferStatus.pending:
        return FileTransferStatus.pending;
      case dart_file.FileTransferStatus.running:
        return FileTransferStatus.running;
      case dart_file.FileTransferStatus.pausing:
        return FileTransferStatus.pausing;
      case dart_file.FileTransferStatus.paused:
        return FileTransferStatus.paused;
      case dart_file.FileTransferStatus.cancelling:
        return FileTransferStatus.cancelling;
      case dart_file.FileTransferStatus.cancelled:
        return FileTransferStatus.cancelled;
      case dart_file.FileTransferStatus.completed:
        return FileTransferStatus.completed;
      case dart_file.FileTransferStatus.failed:
        return FileTransferStatus.failed;
    }
  }

  dart_file.FileTransferStatus toDart() {
    switch (this) {
      case FileTransferStatus.pending:
        return dart_file.FileTransferStatus.pending;
      case FileTransferStatus.running:
        return dart_file.FileTransferStatus.running;
      case FileTransferStatus.pausing:
        return dart_file.FileTransferStatus.pausing;
      case FileTransferStatus.paused:
        return dart_file.FileTransferStatus.paused;
      case FileTransferStatus.cancelling:
        return dart_file.FileTransferStatus.cancelling;
      case FileTransferStatus.cancelled:
        return dart_file.FileTransferStatus.cancelled;
      case FileTransferStatus.completed:
        return dart_file.FileTransferStatus.completed;
      case FileTransferStatus.failed:
        return dart_file.FileTransferStatus.failed;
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

  factory FileTransferTask.fromDart(dart_file.FileTransferTask task) {
    return FileTransferTask(
      taskId: task.taskId,
      kind: FileTransferKind.fromDart(task.kind),
      status: FileTransferStatus.fromDart(task.status),
      fileId: task.fileId,
      filename: task.filename,
      localPath: task.localPath,
      bucket: task.bucket,
      totalBytes: task.totalBytes,
      transferredBytes: task.transferredBytes,
      errorMessage: task.errorMessage,
      failureCode: task.failureCode,
      dedupeKey: task.dedupeKey,
      createdAt: task.createdAt,
      updatedAt: task.updatedAt,
    );
  }
}

/// Observable status of a local media-processing task.
enum MediaTaskStatus {
  pending,
  running,
  cancelled,
  completed,
  failed;

  static MediaTaskStatus fromDart(dart_file.MediaTaskStatus status) {
    switch (status) {
      case dart_file.MediaTaskStatus.pending:
        return MediaTaskStatus.pending;
      case dart_file.MediaTaskStatus.running:
        return MediaTaskStatus.running;
      case dart_file.MediaTaskStatus.cancelled:
        return MediaTaskStatus.cancelled;
      case dart_file.MediaTaskStatus.completed:
        return MediaTaskStatus.completed;
      case dart_file.MediaTaskStatus.failed:
        return MediaTaskStatus.failed;
    }
  }

  dart_file.MediaTaskStatus toDart() {
    switch (this) {
      case MediaTaskStatus.pending:
        return dart_file.MediaTaskStatus.pending;
      case MediaTaskStatus.running:
        return dart_file.MediaTaskStatus.running;
      case MediaTaskStatus.cancelled:
        return dart_file.MediaTaskStatus.cancelled;
      case MediaTaskStatus.completed:
        return dart_file.MediaTaskStatus.completed;
      case MediaTaskStatus.failed:
        return dart_file.MediaTaskStatus.failed;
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

  factory MediaTask.fromDart(dart_file.MediaTask task) {
    return MediaTask(
      taskId: task.taskId,
      op: task.op,
      status: MediaTaskStatus.fromDart(task.status),
      progress: task.progress,
      inputFileId: task.inputFileId,
      outputFileId: task.outputFileId,
      outputLocalPath: task.outputLocalPath,
      resultJson: task.resultJson,
      error: task.error,
      createdAtMs: task.createdAtMs,
      updatedAtMs: task.updatedAtMs,
    );
  }
}

/// Cached or usable local file resource returned by the unified file APIs.
class FileResourceHandle {
  const FileResourceHandle({
    required this.fileId,
    required this.localPath,
    required this.cacheState,
    this.handleId,
    this.sourceFileId,
    this.variantKey,
    this.mimeType,
    this.size,
    this.isTemporary = false,
    this.expiresAt,
  });

  final String fileId;
  final String? handleId;
  final String? sourceFileId;
  final String? variantKey;
  final String localPath;
  final String? mimeType;
  final int? size;
  final String cacheState;
  final bool isTemporary;
  final int? expiresAt;

  factory FileResourceHandle.fromJson(String value) {
    final json = jsonDecode(value) as Map<String, dynamic>;
    return FileResourceHandle.fromMap(json);
  }

  factory FileResourceHandle.fromMap(Map<String, dynamic> json) {
    return FileResourceHandle(
      fileId: json['file_id'] as String,
      handleId: json['handle_id'] as String?,
      sourceFileId: json['source_file_id'] as String?,
      variantKey: json['variant_key'] as String?,
      localPath: json['local_path'] as String,
      mimeType: json['mime_type'] as String?,
      size: json['size'] as int?,
      cacheState: json['cache_state'] as String,
      isTemporary: json['is_temporary'] as bool? ?? false,
      expiresAt: json['expires_at'] as int?,
    );
  }
}

/// Upload result returned after SDK cache-first file upload.
class FileUploadResult {
  const FileUploadResult({
    required this.localFileId,
    required this.serverFileId,
    required this.cachedHandle,
    required this.cacheState,
    this.uploadTaskId,
    this.encryptionInfo,
    this.md5,
    this.size,
  });

  final String localFileId;
  final String serverFileId;
  final FileResourceHandle cachedHandle;
  final String? uploadTaskId;
  final Map<String, dynamic>? encryptionInfo;
  final String? md5;
  final int? size;
  final String cacheState;

  factory FileUploadResult.fromJson(String value) {
    final json = jsonDecode(value) as Map<String, dynamic>;
    return FileUploadResult.fromMap(json);
  }

  factory FileUploadResult.fromMap(Map<String, dynamic> json) {
    return FileUploadResult(
      localFileId: json['local_file_id'] as String,
      serverFileId: json['server_file_id'] as String,
      cachedHandle: FileResourceHandle.fromMap(
        json['cached_handle'] as Map<String, dynamic>,
      ),
      uploadTaskId: json['upload_task_id'] as String?,
      encryptionInfo: json['encryption_info'] as Map<String, dynamic>?,
      md5: json['md5'] as String?,
      size: json['size'] as int?,
      cacheState: json['cache_state'] as String,
    );
  }
}

/// Video or media resource returned by file_id based lookup.
class MediaResource {
  const MediaResource({
    required this.primaryFileId,
    this.primary,
    this.cover,
    this.coverFileId,
    this.mediaMetadataJson,
    this.mediaRelationJson,
  });

  final FileResourceHandle? primary;
  final FileResourceHandle? cover;
  final String primaryFileId;
  final String? coverFileId;
  final String? mediaMetadataJson;
  final String? mediaRelationJson;

  factory MediaResource.fromJson(String value) {
    final json = jsonDecode(value) as Map<String, dynamic>;
    return MediaResource(
      primary: json['primary'] == null
          ? null
          : FileResourceHandle.fromMap(
              json['primary'] as Map<String, dynamic>,
            ),
      cover: json['cover'] == null
          ? null
          : FileResourceHandle.fromMap(
              json['cover'] as Map<String, dynamic>,
            ),
      primaryFileId: json['primary_file_id'] as String,
      coverFileId: json['cover_file_id'] as String?,
      mediaMetadataJson: json['media_metadata_json'] as String?,
      mediaRelationJson: json['media_relation_json'] as String?,
    );
  }
}

/// Video upload result returned by the ordered cover-then-video workflow.
class VideoUploadResult {
  const VideoUploadResult({
    required this.video,
    required this.cover,
    required this.coverParamsJson,
    required this.variantParamHash,
    required this.sourceUuid,
    required this.progress,
    this.transcode,
  });

  final FileUploadResult video;
  final FileUploadResult cover;
  final String coverParamsJson;
  final int variantParamHash;
  final String sourceUuid;
  final Map<String, dynamic>? transcode;
  final List<Map<String, dynamic>> progress;

  factory VideoUploadResult.fromJson(String value) {
    final json = jsonDecode(value) as Map<String, dynamic>;
    return VideoUploadResult(
      video: FileUploadResult.fromMap(json['video'] as Map<String, dynamic>),
      cover: FileUploadResult.fromMap(json['cover'] as Map<String, dynamic>),
      coverParamsJson: json['cover_params_json'] as String,
      variantParamHash: json['variant_param_hash'] as int,
      sourceUuid: json['source_uuid'] as String,
      transcode: json['transcode'] as Map<String, dynamic>?,
      progress: (json['progress'] as List<dynamic>? ?? const [])
          .cast<Map<String, dynamic>>(),
    );
  }
}

/// Manages file operations including upload, download, queues, and caching.
class FileManager {
  FileManager(this._fileClient);

  final FileClient _fileClient;
  final Map<String, Uint8List> _cache = {};
  int _cacheSize = 0;
  static const int _maxCacheSize = 100 * 1024 * 1024;
  dart_file.FileManager? _nativeManager;

  dart_file.FileManager get _manager =>
      _nativeManager ??= dart_file.FileManager(_fileClient.nativeClient);

  /// Drain diagnostic events emitted by the native file-transfer runtime.
  List<FileRuntimeDiagnostic> drainFileRuntimeDiagnostics() {
    try {
      final dynamic nativeManager = _manager;
      return (nativeManager.drainFileRuntimeDiagnostics() as Iterable)
          .map((diagnostic) => FileRuntimeDiagnostic(
                connectionId: diagnostic.connectionId as String,
                reason: diagnostic.reason as String,
              ))
          .toList(growable: false);
    } catch (e) {
      if (e is SdkException) rethrow;
      throw FileOperationException(
        'Drain file runtime diagnostics failed: $e',
        cause: e,
      );
    }
  }

  Future<String> uploadFile(
    Uint8List fileData,
    String filename, {
    ProgressCallback? onProgress,
  }) async {
    _validateUpload(fileData, filename);
    try {
      return await _fileClient.uploadWithProgress(
        fileData,
        filename,
        onProgress,
      );
    } catch (e) {
      if (e is SdkException) rethrow;
      throw FileOperationException('Upload failed: $e', cause: e);
    }
  }

  Future<String> uploadLargeFile(
    Uint8List fileData,
    String filename, {
    ProgressCallback? onProgress,
  }) async {
    _validateUpload(fileData, filename);
    try {
      return await _manager.uploadLargeFile(
        fileData,
        filename,
        progressCallback: onProgress,
      );
    } catch (e) {
      if (e is SdkException) rethrow;
      throw FileOperationException('Large file upload failed: $e', cause: e);
    }
  }

  Future<FileResourceHandle> prepareLocalFile(
    Uint8List fileData,
    String filename, {
    String? mimeType,
  }) async {
    _validateUpload(fileData, filename);
    final json = await _manager.prepareLocalFileFromBytesJson(
      fileData,
      filename,
      mimeType: mimeType,
    );
    return FileResourceHandle.fromJson(json);
  }

  Future<FileUploadResult> prepareAndUploadFile(
    Uint8List fileData,
    String filename, {
    String? mimeType,
    String? uploadOptionsJson,
    ProgressCallback? onProgress,
  }) async {
    _validateUpload(fileData, filename);
    final json = await _manager.prepareAndUploadFileFromBytesJson(
      fileData,
      filename,
      mimeType: mimeType,
      uploadOptionsJson: uploadOptionsJson,
      progressCallback: onProgress,
    );
    return FileUploadResult.fromJson(json);
  }

  Future<VideoUploadResult> prepareAndUploadVideoWithCover(
    Uint8List videoData,
    String videoFilename,
    Uint8List coverData,
    String coverFilename, {
    String videoMimeType = 'video/mp4',
    String coverMimeType = 'image/jpeg',
    String? optionsJson,
    ProgressCallback? onProgress,
  }) async {
    _validateUpload(videoData, videoFilename);
    _validateUpload(coverData, coverFilename);
    final cover = await prepareLocalFile(
      coverData,
      coverFilename,
      mimeType: coverMimeType,
    );
    final video = await prepareLocalFile(
      videoData,
      videoFilename,
      mimeType: videoMimeType,
    );
    final json = await _manager.prepareAndUploadVideoWithCoverJson(
      video.fileId,
      cover.fileId,
      optionsJson: optionsJson,
      progressCallback: onProgress,
    );
    return VideoUploadResult.fromJson(json);
  }

  Future<VideoUploadResult> prepareAndUploadVideoExtractingCover(
    Uint8List videoData,
    String videoFilename, {
    String videoMimeType = 'video/mp4',
    String? optionsJson,
    ProgressCallback? onProgress,
  }) async {
    _validateUpload(videoData, videoFilename);
    final video = await prepareLocalFile(
      videoData,
      videoFilename,
      mimeType: videoMimeType,
    );
    final json = await _manager.prepareAndUploadVideoExtractingCoverJson(
      video.fileId,
      optionsJson: optionsJson,
      progressCallback: onProgress,
    );
    return VideoUploadResult.fromJson(json);
  }

  Future<FileResourceHandle> getOrPrepareFile(
    String fileId, {
    String? optionsJson,
    ProgressCallback? onProgress,
  }) async {
    _validateFileId(fileId);
    final json = await _manager.getOrPrepareFileJson(
      fileId,
      optionsJson: optionsJson,
      progressCallback: onProgress,
    );
    return FileResourceHandle.fromJson(json);
  }

  Future<MediaResource> getOrPrepareMedia(
    String fileId, {
    String? optionsJson,
    ProgressCallback? onProgress,
  }) async {
    _validateFileId(fileId);
    final json = await _manager.getOrPrepareMediaJson(
      fileId,
      optionsJson: optionsJson,
      progressCallback: onProgress,
    );
    return MediaResource.fromJson(json);
  }

  Future<void> releaseUsableFile(String handleId) async {
    if (handleId.isEmpty) {
      throw const InvalidInputException('Handle ID cannot be empty');
    }
    await _manager.releaseUsableFile(handleId);
  }

  Future<Uint8List> downloadFile(
    String fileId, {
    ProgressCallback? onProgress,
  }) async {
    _validateFileId(fileId);
    final cachedData = _cache[fileId];
    if (cachedData != null) {
      onProgress?.call(cachedData.length, cachedData.length);
      return cachedData;
    }

    try {
      final fileData = await _manager.downloadFile(
        fileId,
        progressCallback: onProgress,
      );
      _cacheFileData(fileId, fileData);
      return fileData;
    } catch (e) {
      if (e is SdkException) rethrow;
      throw FileOperationException('Download failed: $e', cause: e);
    }
  }

  Future<FileTransferTask> enqueueUploadFile(
    Uint8List fileData,
    String filename,
  ) async {
    _validateUpload(fileData, filename);
    try {
      return FileTransferTask.fromDart(
        await _manager.enqueueUploadFile(fileData, filename),
      );
    } catch (e) {
      if (e is SdkException) rethrow;
      throw FileOperationException('Enqueue upload failed: $e', cause: e);
    }
  }

  Future<FileTransferTask> enqueueDownloadFile(String fileId) async {
    _validateFileId(fileId);
    try {
      return FileTransferTask.fromDart(
        await _manager.enqueueDownloadFile(fileId),
      );
    } catch (e) {
      if (e is SdkException) rethrow;
      throw FileOperationException('Enqueue download failed: $e', cause: e);
    }
  }

  Future<void> pauseTransfer(String taskId) => _taskCommand(
        taskId,
        _manager.pauseTransfer,
        'Pause transfer failed',
      );

  Future<void> resumeTransfer(String taskId) => _taskCommand(
        taskId,
        _manager.resumeTransfer,
        'Resume transfer failed',
      );

  Future<void> cancelTransfer(String taskId) => _taskCommand(
        taskId,
        _manager.cancelTransfer,
        'Cancel transfer failed',
      );

  Future<void> retryTransfer(String taskId) => _taskCommand(
        taskId,
        _manager.retryTransfer,
        'Retry transfer failed',
      );

  Future<void> pauseAllUploads() => _manager.pauseAllUploads();

  Future<void> resumeAllUploads() => _manager.resumeAllUploads();

  Future<void> pauseAllDownloads() => _manager.pauseAllDownloads();

  Future<void> resumeAllDownloads() => _manager.resumeAllDownloads();

  Future<FileTransferTask> getTransferTask(String taskId) async {
    _validateTaskId(taskId);
    return FileTransferTask.fromDart(await _manager.getTransferTask(taskId));
  }

  Future<List<FileTransferTask>> listTransferTasks({
    FileTransferKind? kind,
    FileTransferStatus? status,
  }) async {
    final tasks = await _manager.listTransferTasks(
      kind: kind?.toDart(),
      status: status?.toDart(),
    );
    return tasks.map(FileTransferTask.fromDart).toList();
  }

  Future<void> setUploadConcurrency(int limit) async {
    if (limit <= 0) {
      throw const InvalidInputException('Upload concurrency must be positive');
    }
    await _manager.setUploadConcurrency(limit);
  }

  Future<void> setDownloadConcurrency(int limit) async {
    if (limit <= 0) {
      throw const InvalidInputException(
          'Download concurrency must be positive');
    }
    await _manager.setDownloadConcurrency(limit);
  }

  Future<Map<String, dynamic>> ffmpegProbe() => _manager.ffmpegProbe();

  Future<String> probeCachedMediaJson(String fileId) {
    _validateFileId(fileId);
    return _manager.probeCachedMediaJson(fileId);
  }

  Future<String> decodeCachedWebmFirstFramePng(String fileId) {
    _validateFileId(fileId);
    return _manager.decodeCachedWebmFirstFramePng(fileId);
  }

  Future<String> decodeCachedWebmFrameSequenceJson(
    String fileId, {
    int maxFrames = 120,
    int fallbackFrameIntervalMs = 33,
  }) {
    _validateFileId(fileId);
    return _manager.decodeCachedWebmFrameSequenceJson(
      fileId,
      maxFrames: maxFrames,
      fallbackFrameIntervalMs: fallbackFrameIntervalMs,
    );
  }

  Future<MediaTask> enqueueMediaTaskJson(String requestJson) async {
    if (requestJson.isEmpty) {
      throw const InvalidInputException(
          'Media task request JSON cannot be empty');
    }
    return MediaTask.fromDart(await _manager.enqueueMediaTaskJson(requestJson));
  }

  Future<MediaTask> getMediaTask(String taskId) async {
    _validateTaskId(taskId);
    return MediaTask.fromDart(await _manager.getMediaTask(taskId));
  }

  Future<List<MediaTask>> listMediaTasks({MediaTaskStatus? status}) async {
    final tasks = await _manager.listMediaTasks(status: status?.toDart());
    return tasks.map(MediaTask.fromDart).toList();
  }

  Future<void> cancelMediaTask(String taskId) => _taskCommand(
        taskId,
        _manager.cancelMediaTask,
        'Cancel media task failed',
      );

  Future<void> resumeUpload(
    String uploadId, {
    ProgressCallback? onProgress,
  }) async {
    await resumeTransfer(uploadId);
  }

  Future<void> cancelOperation(String operationId) async {
    await cancelTransfer(operationId);
  }

  void clearCache() {
    _cache.clear();
    _cacheSize = 0;
    _nativeManager?.clearCache();
  }

  int getCacheSize() {
    return _cacheSize;
  }

  Map<String, dynamic> getCacheStats() {
    return {
      'size': _cacheSize,
      'maxSize': _maxCacheSize,
      'fileCount': _cache.length,
      'utilizationPercent':
          (_cacheSize / _maxCacheSize * 100).toStringAsFixed(1),
    };
  }

  Future<void> _taskCommand(
    String taskId,
    Future<void> Function(String taskId) command,
    String failurePrefix,
  ) async {
    _validateTaskId(taskId);
    try {
      await command(taskId);
    } catch (e) {
      if (e is SdkException) rethrow;
      throw FileOperationException('$failurePrefix: $e', cause: e);
    }
  }

  void _validateUpload(Uint8List fileData, String filename) {
    if (fileData.isEmpty) {
      throw const InvalidInputException('File data cannot be empty');
    }
    if (filename.isEmpty) {
      throw const InvalidInputException('Filename cannot be empty');
    }
  }

  void _validateFileId(String fileId) {
    if (fileId.isEmpty) {
      throw const InvalidInputException('File ID cannot be empty');
    }
  }

  void _validateTaskId(String taskId) {
    if (taskId.isEmpty) {
      throw const InvalidInputException('Transfer task ID cannot be empty');
    }
  }

  void _cacheFileData(String fileId, Uint8List data) {
    final dataSize = data.length;
    if (dataSize > _maxCacheSize * 0.1 ||
        _cacheSize + dataSize > _maxCacheSize) {
      return;
    }

    while (_cacheSize + dataSize > _maxCacheSize && _cache.isNotEmpty) {
      final oldestKey = _cache.keys.first;
      final oldData = _cache.remove(oldestKey)!;
      _cacheSize -= oldData.length;
    }

    _cache[fileId] = data;
    _cacheSize += dataSize;
  }
}

/// File client for direct file operations.
class FileClient {
  FileClient(this._apiEndpoint, this._authManager);

  final String _apiEndpoint;
  final AuthManager _authManager;
  dart_file.FileClient? _nativeClient;

  dart_file.FileClient get nativeClient {
    if (!_authManager.isAuthenticated) {
      throw const AuthenticationException('Not authenticated. Login first.');
    }
    final dartAuth = _authManager.nativeAuthManager;
    if (dartAuth == null) {
      throw const AuthenticationException(
        'Native authentication is unavailable. Initialize with a loaded native SDK library before using file transfers.',
      );
    }
    _nativeClient ??= dart_file.FileClient(_apiEndpoint, dartAuth);
    return _nativeClient!;
  }

  /// Drain diagnostic events emitted by the native file-transfer runtime.
  List<FileRuntimeDiagnostic> drainFileRuntimeDiagnostics() {
    try {
      final dynamic client = nativeClient;
      return (client.drainFileRuntimeDiagnostics() as Iterable)
          .map((diagnostic) => FileRuntimeDiagnostic(
                connectionId: diagnostic.connectionId as String,
                reason: diagnostic.reason as String,
              ))
          .toList(growable: false);
    } catch (e) {
      if (e is SdkException) rethrow;
      throw FileOperationException(
        'Drain file runtime diagnostics failed: $e',
        cause: e,
      );
    }
  }

  Future<String> uploadWithProgress(
    Uint8List fileData,
    String filename,
    ProgressCallback? onProgress,
  ) async {
    if (!_authManager.isAuthenticated) {
      throw const AuthenticationException('Not authenticated. Login first.');
    }
    try {
      return await nativeClient.uploadWithProgress(
        fileData,
        filename,
        progressCallback: onProgress,
      );
    } catch (e) {
      if (e is SdkException) rethrow;
      throw FileOperationException('Upload failed: $e', cause: e);
    }
  }

  Future<Uint8List> downloadWithProgress(
    String fileId,
    ProgressCallback? onProgress,
  ) async {
    if (!_authManager.isAuthenticated) {
      throw const AuthenticationException('Not authenticated. Login first.');
    }
    try {
      return await nativeClient.downloadWithProgress(
        fileId,
        progressCallback: onProgress,
      );
    } catch (e) {
      if (e is SdkException) rethrow;
      throw FileOperationException('Download failed: $e', cause: e);
    }
  }

  Future<void> cancelOperation(String operationId) async {
    await nativeClient.cancelOperation(operationId);
  }

  @override
  String toString() {
    return 'FileClient(apiEndpoint: $_apiEndpoint, authenticated: ${_authManager.isAuthenticated})';
  }
}
