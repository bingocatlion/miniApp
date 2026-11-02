/// Configuration classes for the Owl SDK Flutter plugin
library mp_sdk_flutter.config;

import 'types.dart';

/// File-transfer-only connection pool configuration.
class FileTransferConnectionConfig {
  /// Max dedicated file-transfer connections for one device.
  final int maxConnectionsPerDevice;

  /// Idle timeout for dedicated file-transfer connections in milliseconds.
  final int idleTimeoutMs;

  /// Per-request timeout for file-transfer RPC in milliseconds.
  final int requestTimeoutMs;

  const FileTransferConnectionConfig({
    this.maxConnectionsPerDevice = 4,
    this.idleTimeoutMs = 30000,
    this.requestTimeoutMs = 300000,
  });

  FileTransferConnectionConfig copyWith({
    int? maxConnectionsPerDevice,
    int? idleTimeoutMs,
    int? requestTimeoutMs,
  }) {
    return FileTransferConnectionConfig(
      maxConnectionsPerDevice:
          maxConnectionsPerDevice ?? this.maxConnectionsPerDevice,
      idleTimeoutMs: idleTimeoutMs ?? this.idleTimeoutMs,
      requestTimeoutMs: requestTimeoutMs ?? this.requestTimeoutMs,
    );
  }

  Map<String, Object?> toMap() {
    return <String, Object?>{
      'maxConnectionsPerDevice': maxConnectionsPerDevice,
      'idleTimeoutMs': idleTimeoutMs,
      'requestTimeoutMs': requestTimeoutMs,
    };
  }

  @override
  String toString() {
    return 'FileTransferConnectionConfig('
        'maxConnectionsPerDevice: $maxConnectionsPerDevice, '
        'idleTimeoutMs: $idleTimeoutMs, '
        'requestTimeoutMs: $requestTimeoutMs'
        ')';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    return other is FileTransferConnectionConfig &&
        other.maxConnectionsPerDevice == maxConnectionsPerDevice &&
        other.idleTimeoutMs == idleTimeoutMs &&
        other.requestTimeoutMs == requestTimeoutMs;
  }

  @override
  int get hashCode =>
      Object.hash(maxConnectionsPerDevice, idleTimeoutMs, requestTimeoutMs);
}

/// Diagnostic emitted by a file-transfer-only runtime.
class FileRuntimeDiagnostic {
  final String connectionId;
  final String reason;

  const FileRuntimeDiagnostic({
    required this.connectionId,
    required this.reason,
  });

  factory FileRuntimeDiagnostic.fromMap(Map<String, dynamic> map) {
    return FileRuntimeDiagnostic(
      connectionId: map['connectionId'] as String,
      reason: map['reason'] as String,
    );
  }

  Map<String, Object?> toMap() {
    return <String, Object?>{
      'connectionId': connectionId,
      'reason': reason,
    };
  }
}

/// Configuration for the Owl SDK
class SdkConfig {
  /// Tenant app_id scope for protocol runtime and updates storage isolation.
  final int appId;

  /// The API endpoint URL
  final String apiEndpoint;

  /// Optional storage DIRECTORY (not a database file). The SDK creates it if
  /// missing and keeps `messaging_storage.db`, `updates_storage.db` and
  /// `file_cache/` inside it. A `.db`/`.sqlite` file path fails initialization
  /// with a configuration error ("storage_path must be a directory").
  /// `null` keeps the CWD-relative defaults.
  final String? storagePath;

  /// Preferred updates/message sync storage backend for native history recovery.
  final StorageBackendType preferredStorageBackend;

  /// Maximum cache size in bytes (default: 100MB)
  final int cacheSizeLimit;

  /// Chunk size for file operations in bytes (default: 1MB)
  final int chunkSize;

  /// Enable automatic retry for failed operations
  final bool enableAutoRetry;

  /// Dedicated file-transfer connection pool settings.
  final FileTransferConnectionConfig fileTransferConnections;

  /// Human-readable device name reported to the protocol control plane.
  final String? deviceName;

  /// Operating system version reported to the protocol control plane.
  final String? systemVersion;

  /// Application version reported to the protocol control plane.
  final String? appVersion;

  const SdkConfig({
    this.appId = 0,
    required this.apiEndpoint,
    this.storagePath,
    this.preferredStorageBackend = StorageBackendType.platformDefault,
    this.cacheSizeLimit = 100 * 1024 * 1024, // 100MB
    this.chunkSize = 1024 * 1024, // 1MB
    this.enableAutoRetry = true,
    this.fileTransferConnections = const FileTransferConnectionConfig(),
    this.deviceName,
    this.systemVersion,
    this.appVersion,
  });

  /// Create a copy of this config with updated values
  SdkConfig copyWith({
    int? appId,
    String? apiEndpoint,
    String? storagePath,
    StorageBackendType? preferredStorageBackend,
    int? cacheSizeLimit,
    int? chunkSize,
    bool? enableAutoRetry,
    FileTransferConnectionConfig? fileTransferConnections,
    String? deviceName,
    String? systemVersion,
    String? appVersion,
  }) {
    return SdkConfig(
      appId: appId ?? this.appId,
      apiEndpoint: apiEndpoint ?? this.apiEndpoint,
      storagePath: storagePath ?? this.storagePath,
      preferredStorageBackend:
          preferredStorageBackend ?? this.preferredStorageBackend,
      cacheSizeLimit: cacheSizeLimit ?? this.cacheSizeLimit,
      chunkSize: chunkSize ?? this.chunkSize,
      enableAutoRetry: enableAutoRetry ?? this.enableAutoRetry,
      fileTransferConnections:
          fileTransferConnections ?? this.fileTransferConnections,
      deviceName: deviceName ?? this.deviceName,
      systemVersion: systemVersion ?? this.systemVersion,
      appVersion: appVersion ?? this.appVersion,
    );
  }

  @override
  String toString() {
    return 'SdkConfig('
        'appId: $appId, '
        'apiEndpoint: $apiEndpoint, '
        'storagePath: $storagePath, '
        'preferredStorageBackend: $preferredStorageBackend, '
        'cacheSizeLimit: $cacheSizeLimit, '
        'chunkSize: $chunkSize, '
        'enableAutoRetry: $enableAutoRetry, '
        'fileTransferConnections: $fileTransferConnections, '
        'deviceName: $deviceName, '
        'systemVersion: $systemVersion, '
        'appVersion: $appVersion'
        ')';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    return other is SdkConfig &&
        other.appId == appId &&
        other.apiEndpoint == apiEndpoint &&
        other.storagePath == storagePath &&
        other.preferredStorageBackend == preferredStorageBackend &&
        other.cacheSizeLimit == cacheSizeLimit &&
        other.chunkSize == chunkSize &&
        other.enableAutoRetry == enableAutoRetry &&
        other.fileTransferConnections == fileTransferConnections &&
        other.deviceName == deviceName &&
        other.systemVersion == systemVersion &&
        other.appVersion == appVersion;
  }

  @override
  int get hashCode {
    return Object.hash(
      appId,
      apiEndpoint,
      storagePath,
      preferredStorageBackend,
      cacheSizeLimit,
      chunkSize,
      enableAutoRetry,
      fileTransferConnections,
      deviceName,
      systemVersion,
      appVersion,
    );
  }
}
