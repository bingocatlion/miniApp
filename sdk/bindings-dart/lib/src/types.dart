/// Common types and data structures for Owl SDK
library mp_sdk.types;

/// SDK storage backend preference.
enum StorageBackendType {
  /// Let native SDK choose its platform default.
  platformDefault(-1),

  /// In-memory storage. State is lost when the process or page ends.
  memory(0),

  /// Native rusqlite or WASM sqlite-wasm, depending on platform.
  sqlite(1),

  /// WASM IndexedDB. Native builds treat this as unsupported.
  indexedDb(2);

  const StorageBackendType(this.ffiValue);

  final int ffiValue;
}

/// File-transfer-only connection pool settings.
class FileTransferConnectionConfig {
  final int maxConnectionsPerDevice;
  final int idleTimeoutMs;
  final int requestTimeoutMs;

  const FileTransferConnectionConfig({
    this.maxConnectionsPerDevice = 4,
    this.idleTimeoutMs = 30000,
    this.requestTimeoutMs = 300000,
  });

  factory FileTransferConnectionConfig.fromMap(Map<String, dynamic> map) {
    return FileTransferConnectionConfig(
      maxConnectionsPerDevice: _readInt(
        map,
        'maxConnectionsPerDevice',
        'max_connections_per_device',
        4,
      ),
      idleTimeoutMs: _readInt(map, 'idleTimeoutMs', 'idle_timeout_ms', 30000),
      requestTimeoutMs:
          _readInt(map, 'requestTimeoutMs', 'request_timeout_ms', 300000),
    );
  }

  Map<String, dynamic> toMap() => {
        'maxConnectionsPerDevice': maxConnectionsPerDevice,
        'idleTimeoutMs': idleTimeoutMs,
        'requestTimeoutMs': requestTimeoutMs,
      };

  static int _readInt(
    Map<String, dynamic> map,
    String camelKey,
    String snakeKey,
    int fallback,
  ) {
    final value = map[camelKey] ?? map[snakeKey];
    if (value is int) {
      return value;
    }
    if (value is num && value.isFinite) {
      return value.toInt();
    }
    if (value is String) {
      return int.tryParse(value) ?? fallback;
    }
    return fallback;
  }

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is FileTransferConnectionConfig &&
          other.maxConnectionsPerDevice == maxConnectionsPerDevice &&
          other.idleTimeoutMs == idleTimeoutMs &&
          other.requestTimeoutMs == requestTimeoutMs;

  @override
  int get hashCode => Object.hash(
        maxConnectionsPerDevice,
        idleTimeoutMs,
        requestTimeoutMs,
      );

  @override
  String toString() {
    return 'FileTransferConnectionConfig('
        'maxConnectionsPerDevice: $maxConnectionsPerDevice, '
        'idleTimeoutMs: $idleTimeoutMs, '
        'requestTimeoutMs: $requestTimeoutMs)';
  }
}

/// Diagnostic event emitted by a file-transfer-only runtime.
class FileRuntimeDiagnostic {
  final String connectionId;
  final String reason;

  const FileRuntimeDiagnostic({
    required this.connectionId,
    required this.reason,
  });

  factory FileRuntimeDiagnostic.fromMap(Map<String, dynamic> map) {
    return FileRuntimeDiagnostic(
      connectionId: map['connectionId'] as String? ??
          map['connection_id'] as String? ??
          '',
      reason: map['reason'] as String? ?? '',
    );
  }

  Map<String, dynamic> toMap() => {
        'connectionId': connectionId,
        'reason': reason,
      };

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is FileRuntimeDiagnostic &&
          other.connectionId == connectionId &&
          other.reason == reason;

  @override
  int get hashCode => Object.hash(connectionId, reason);
}

/// SDK configuration
class SdkConfig {
  final int appId;
  final String apiEndpoint;
  final String? storagePath;
  final StorageBackendType preferredStorageBackend;
  final int cacheSizeLimit;
  final int chunkSize;
  final bool enableAutoRetry;
  final FileTransferConnectionConfig fileTransferConnections;
  
  const SdkConfig({
    this.appId = 0,
    required this.apiEndpoint,
    this.storagePath,
    this.preferredStorageBackend = StorageBackendType.platformDefault,
    this.cacheSizeLimit = 100 * 1024 * 1024, // 100MB
    this.chunkSize = 1024 * 1024, // 1MB
    this.enableAutoRetry = true,
    this.fileTransferConnections = const FileTransferConnectionConfig(),
  });

  factory SdkConfig.fromMap(Map<String, dynamic> map) {
    return SdkConfig(
      appId: map['appId'] as int? ?? map['app_id'] as int? ?? 0,
      apiEndpoint: map['apiEndpoint'] as String? ??
          map['api_endpoint'] as String? ??
          '',
      storagePath: map['storagePath'] as String? ?? map['storage_path'] as String?,
      preferredStorageBackend: _storageBackendFromMap(map),
      cacheSizeLimit:
          map['cacheSizeLimit'] as int? ?? map['cache_size_limit'] as int? ?? 100 * 1024 * 1024,
      chunkSize: map['chunkSize'] as int? ?? map['chunk_size'] as int? ?? 1024 * 1024,
      enableAutoRetry:
          map['enableAutoRetry'] as bool? ?? map['enable_auto_retry'] as bool? ?? true,
      fileTransferConnections: _fileTransferConnectionsFromMap(map),
    );
  }

  Map<String, dynamic> toMap() => {
        'appId': appId,
        'apiEndpoint': apiEndpoint,
        'storagePath': storagePath,
        'preferredStorageBackend': preferredStorageBackend.name,
        'cacheSizeLimit': cacheSizeLimit,
        'chunkSize': chunkSize,
        'enableAutoRetry': enableAutoRetry,
        'fileTransferConnections': fileTransferConnections.toMap(),
      };

  static FileTransferConnectionConfig _fileTransferConnectionsFromMap(
    Map<String, dynamic> map,
  ) {
    final value =
        map['fileTransferConnections'] ?? map['file_transfer_connections'];
    if (value is FileTransferConnectionConfig) {
      return value;
    }
    if (value is Map<String, dynamic>) {
      return FileTransferConnectionConfig.fromMap(value);
    }
    if (value is Map) {
      return FileTransferConnectionConfig.fromMap(
        value.map((key, entry) => MapEntry(key.toString(), entry)),
      );
    }
    return const FileTransferConnectionConfig();
  }

  static StorageBackendType _storageBackendFromMap(Map<String, dynamic> map) {
    final value = map['preferredStorageBackend'] ?? map['preferred_storage_backend'];
    if (value is StorageBackendType) {
      return value;
    }
    if (value is int) {
      return StorageBackendType.values.firstWhere(
        (backend) => backend.ffiValue == value,
        orElse: () => StorageBackendType.platformDefault,
      );
    }
    if (value is String) {
      return StorageBackendType.values.firstWhere(
        (backend) => backend.name == value,
        orElse: () => StorageBackendType.platformDefault,
      );
    }
    return StorageBackendType.platformDefault;
  }

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is SdkConfig &&
          other.appId == appId &&
          other.apiEndpoint == apiEndpoint &&
          other.storagePath == storagePath &&
          other.preferredStorageBackend == preferredStorageBackend &&
          other.cacheSizeLimit == cacheSizeLimit &&
          other.chunkSize == chunkSize &&
          other.enableAutoRetry == enableAutoRetry &&
          other.fileTransferConnections == fileTransferConnections;

  @override
  int get hashCode => Object.hash(
        appId,
        apiEndpoint,
        storagePath,
        preferredStorageBackend,
        cacheSizeLimit,
        chunkSize,
        enableAutoRetry,
        fileTransferConnections,
      );

  @override
  String toString() {
    return 'SdkConfig(appId: $appId, apiEndpoint: $apiEndpoint, '
        'storagePath: $storagePath, '
        'preferredStorageBackend: $preferredStorageBackend, '
        'cacheSizeLimit: $cacheSizeLimit, chunkSize: $chunkSize, '
        'enableAutoRetry: $enableAutoRetry, '
        'fileTransferConnections: $fileTransferConnections)';
  }
}

/// Message data structure
class Message {
  final String id;
  final String content;
  final String sender;
  final String recipient;
  final DateTime timestamp;
  
  const Message({
    required this.id,
    required this.content,
    required this.sender,
    required this.recipient,
    required this.timestamp,
  });

  factory Message.withDateTime({
    required String id,
    required String content,
    required String sender,
    required String recipient,
    required DateTime timestamp,
  }) {
    return Message(
      id: id,
      content: content,
      sender: sender,
      recipient: recipient,
      timestamp: timestamp,
    );
  }
  
  factory Message.fromMap(Map<String, dynamic> map) {
    final timestampValue = map['timestamp'];
    return Message(
      id: map['id'] as String,
      content: map['content'] as String,
      sender: map['sender'] as String,
      recipient: map['recipient'] as String,
      timestamp: timestampValue is DateTime
          ? timestampValue
          : DateTime.fromMillisecondsSinceEpoch(timestampValue as int),
    );
  }

  factory Message.fromJson(Map<String, dynamic> json) {
    return Message(
      id: json['id'] as String? ?? '',
      content: json['content'] as String? ?? '',
      sender: json['sender'] as String? ?? '',
      recipient: json['recipient'] as String? ?? '',
      timestamp: DateTime.fromMillisecondsSinceEpoch(
        (json['timestamp'] as num?)?.toInt() ?? 0,
      ),
    );
  }

  Map<String, dynamic> toMap() => {
        'id': id,
        'content': content,
        'sender': sender,
        'recipient': recipient,
        'timestamp': timestamp.millisecondsSinceEpoch,
      };

  DateTime get timestampAsDateTime => timestamp;

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is Message &&
          other.id == id &&
          other.content == content &&
          other.sender == sender &&
          other.recipient == recipient &&
          other.timestamp == timestamp;

  @override
  int get hashCode => Object.hash(id, content, sender, recipient, timestamp);

  @override
  String toString() {
    return 'Message(id: $id, content: $content, sender: $sender, '
        'recipient: $recipient, timestamp: $timestamp)';
  }
}

/// Connection state enumeration
enum ConnectionState {
  connected,
  disconnected,
  connecting,
  reconnecting;

  static ConnectionState fromNative(int value) {
    switch (value) {
      case 0:
        return ConnectionState.connected;
      case 1:
        return ConnectionState.disconnected;
      case 2:
        return ConnectionState.connecting;
      case 3:
        return ConnectionState.reconnecting;
      default:
        return ConnectionState.disconnected;
    }
  }

  int toNative() {
    switch (this) {
      case ConnectionState.connected:
        return 0;
      case ConnectionState.disconnected:
        return 1;
      case ConnectionState.connecting:
        return 2;
      case ConnectionState.reconnecting:
        return 3;
    }
  }
}

extension ConnectionStateInfo on ConnectionState {
  String get description {
    switch (this) {
      case ConnectionState.connected:
        return 'Connected';
      case ConnectionState.disconnected:
        return 'Disconnected';
      case ConnectionState.connecting:
        return 'Connecting';
      case ConnectionState.reconnecting:
        return 'Reconnecting';
    }
  }

  bool get isActive => this == ConnectionState.connected;

  bool get isConnecting =>
      this == ConnectionState.connecting || this == ConnectionState.reconnecting;
}

class ProgressInfo {
  final int current;
  final int total;

  const ProgressInfo({
    required this.current,
    required this.total,
  });

  double get progress => total <= 0 ? 0.0 : current / total;

  int get progressPercent => (progress * 100).round();

  bool get isComplete => total > 0 && current >= total;
}

class FileInfo {
  final String id;
  final String filename;
  final int size;
  final String? mimeType;
  final DateTime? uploadedAt;

  const FileInfo({
    required this.id,
    required this.filename,
    required this.size,
    this.mimeType,
    this.uploadedAt,
  });

  factory FileInfo.fromMap(Map<String, dynamic> map) {
    final uploadedAtValue = map['uploadedAt'] ?? map['uploaded_at'];
    return FileInfo(
      id: map['id'] as String,
      filename: map['filename'] as String,
      size: map['size'] as int,
      mimeType: map['mimeType'] as String? ?? map['mime_type'] as String?,
      uploadedAt: uploadedAtValue is int
          ? DateTime.fromMillisecondsSinceEpoch(uploadedAtValue)
          : null,
    );
  }

  Map<String, dynamic> toMap() => {
        'id': id,
        'filename': filename,
        'size': size,
        'mimeType': mimeType,
        'uploadedAt': uploadedAt?.millisecondsSinceEpoch,
      };

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is FileInfo &&
          other.id == id &&
          other.filename == filename &&
          other.size == size &&
          other.mimeType == mimeType &&
          other.uploadedAt == uploadedAt;

  @override
  int get hashCode => Object.hash(id, filename, size, mimeType, uploadedAt);
}

class TokenInfo {
  final String accessToken;
  final String? refreshToken;
  final DateTime? expiresAt;
  final String tokenType;

  const TokenInfo({
    required this.accessToken,
    this.refreshToken,
    this.expiresAt,
    this.tokenType = 'Bearer',
  });

  factory TokenInfo.fromMap(Map<String, dynamic> map) {
    final expiresAtValue = map['expiresAt'] ?? map['expires_at'];
    return TokenInfo(
      accessToken: map['accessToken'] as String? ??
          map['access_token'] as String? ??
          '',
      refreshToken:
          map['refreshToken'] as String? ?? map['refresh_token'] as String?,
      expiresAt: expiresAtValue is int
          ? DateTime.fromMillisecondsSinceEpoch(expiresAtValue)
          : null,
      tokenType:
          map['tokenType'] as String? ?? map['token_type'] as String? ?? 'Bearer',
    );
  }

  Map<String, dynamic> toMap() => {
        'accessToken': accessToken,
        'refreshToken': refreshToken,
        'expiresAt': expiresAt?.millisecondsSinceEpoch,
        'tokenType': tokenType,
      };

  bool get isExpired =>
      expiresAt != null && !DateTime.now().isBefore(expiresAt!);

  bool get willExpireSoon =>
      expiresAt != null &&
      expiresAt!.difference(DateTime.now()) <= const Duration(minutes: 5);

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is TokenInfo &&
          other.accessToken == accessToken &&
          other.refreshToken == refreshToken &&
          other.expiresAt == expiresAt &&
          other.tokenType == tokenType;

  @override
  int get hashCode => Object.hash(accessToken, refreshToken, expiresAt, tokenType);
}

/// Progress callback function type
typedef ProgressCallback = void Function(int current, int total);

/// Message callback function type
typedef MessageCallback = void Function(Message message);

/// Connection state callback function type
typedef ConnectionStateCallback = void Function(ConnectionState state);
