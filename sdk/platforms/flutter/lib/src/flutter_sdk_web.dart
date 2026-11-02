import 'dart:async';
import 'dart:typed_data';

export 'config.dart';
export 'exceptions.dart';
export 'types.dart';

import 'config.dart';
import 'exceptions.dart';
import 'types.dart';

class SdkClient {
  SdkClient(this.config)
      : authManager = AuthManager(config.apiEndpoint),
        messagingClient = MessagingClient(
          config.apiEndpoint,
          appId: config.appId,
          preferredStorageBackend: config.preferredStorageBackend,
          storagePath: config.storagePath,
        ),
        fileManager = FileManager(config.apiEndpoint);

  final SdkConfig config;
  final AuthManager authManager;
  final FileManager fileManager;
  final MessagingClient messagingClient;

  List<FileRuntimeDiagnostic> drainFileRuntimeDiagnostics() {
    return fileManager.drainFileRuntimeDiagnostics();
  }

  bool _initialized = false;
  bool _shutdown = false;

  bool get isReady => _initialized && !_shutdown;

  Future<void> initialize() async {
    if (_shutdown) {
      throw const InitializationException(
          'Cannot initialize SDK after shutdown');
    }
    _initialized = true;
  }

  Future<void> shutdown() async {
    messagingClient.disconnect();
    _shutdown = true;
    _initialized = false;
  }

  static String getVersion() => '0.1.0';

  static Future<Map<String, dynamic>> getPlatformInfo() async {
    return {
      'sdkVersion': getVersion(),
      'platform': 'web',
      'platformVersion': 'browser',
      'isNativeLibraryLoaded': false,
      'capabilities': {
        'fileOperations': false,
        'messaging': false,
        'authentication': false,
        'backgroundProcessing': false,
        'notifications': false,
        'biometricAuth': false,
      },
      'libraryInfo': {
        'platform': 'web',
        'architecture': 'wasm/js',
        'isLoaded': 'false',
        'libraryPath': 'not-applicable',
      },
    };
  }

  Future<void> e2eeSetChatPeerMapping({
    required int chatId,
    required int peerUserId,
  }) async {
    if (chatId <= 0 || peerUserId <= 0) {
      throw const InvalidInputException(
          'chatId and peerUserId must be positive');
    }
  }

  Future<void> e2eeSetChatPeerCandidates({
    required int chatId,
    required List<int> peerUserIds,
  }) async {
    if (chatId <= 0 ||
        peerUserIds.isEmpty ||
        peerUserIds.any((id) => id <= 0)) {
      throw const InvalidInputException(
          'chatId and peerUserIds must be positive');
    }
  }

  Future<Map<String, String>> e2eeRuntimeCapabilities() async {
    return {
      'platform': 'web',
      'nativeLibraryLoaded': 'false',
      'e2eePeerMapping': 'stub',
    };
  }
}

class SdkClientFactory {
  static SdkClient create(SdkConfig config) => SdkClient(config);

  static SdkClient createDefault(String apiEndpoint) =>
      SdkClient(SdkConfig(apiEndpoint: apiEndpoint));

  static Future<SdkClient> createAndInitialize(SdkConfig config) async {
    final client = SdkClient(config);
    await client.initialize();
    return client;
  }
}

class AuthManager {
  AuthManager(this.apiEndpoint);

  final String apiEndpoint;
  String? _token;
  bool _authenticated = false;

  String? get token => _token;
  bool get isAuthenticated => _authenticated && _token != null;

  Future<void> login(String username, String password) async {
    if (username.isEmpty || password.isEmpty) {
      throw const InvalidInputException(
          'Username and password cannot be empty');
    }
    if (username != 'test' || password != 'password') {
      throw const AuthenticationException('Invalid username or password');
    }
    _token = 'web_mock_token_${DateTime.now().millisecondsSinceEpoch}';
    _authenticated = true;
  }

  Future<void> logout() async {
    _token = null;
    _authenticated = false;
  }

  Future<void> refreshToken() async {
    if (!isAuthenticated) {
      throw const AuthenticationException('Not authenticated. Login first.');
    }
    _token = 'web_refreshed_token_${DateTime.now().millisecondsSinceEpoch}';
  }

  Future<bool> isTokenValid() async => isAuthenticated;

  Future<Map<String, dynamic>?> getUserInfo() async {
    if (!isAuthenticated) {
      throw const AuthenticationException('Not authenticated. Login first.');
    }
    return {
      'id': 'web_user_123',
      'username': 'test',
      'displayName': 'Web Test User',
    };
  }
}

enum FileTransferKind { upload, download }

enum FileTransferStatus {
  pending,
  running,
  pausing,
  paused,
  cancelling,
  cancelled,
  completed,
  failed
}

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
}

enum MediaTaskStatus { pending, running, cancelled, completed, failed }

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
}

class FileClient {
  FileClient(this.apiEndpoint);

  final String apiEndpoint;
}

class FileManager {
  FileManager(this.apiEndpoint);

  final String apiEndpoint;
  final Map<String, FileTransferTask> _tasks = {};

  List<FileRuntimeDiagnostic> drainFileRuntimeDiagnostics() {
    return const <FileRuntimeDiagnostic>[];
  }

  Future<String> uploadFile(
    Uint8List fileData,
    String filename, {
    ProgressCallback? onProgress,
  }) async {
    if (filename.isEmpty || fileData.isEmpty) {
      throw const InvalidInputException('filename and fileData are required');
    }
    onProgress?.call(fileData.length, fileData.length);
    return 'web_file_${DateTime.now().millisecondsSinceEpoch}';
  }

  Future<Uint8List> downloadFile(
    String fileId, {
    ProgressCallback? onProgress,
  }) async {
    if (fileId.isEmpty) {
      throw const InvalidInputException('fileId is required');
    }
    final data = Uint8List(0);
    onProgress?.call(0, 0);
    return data;
  }

  Future<String> queueUpload(
    Uint8List fileData,
    String filename, {
    String bucket = 'default',
    String? dedupeKey,
  }) async {
    final id = 'web_upload_${DateTime.now().microsecondsSinceEpoch}';
    final now = DateTime.now().millisecondsSinceEpoch;
    _tasks[id] = FileTransferTask(
      taskId: id,
      kind: FileTransferKind.upload,
      status: FileTransferStatus.pending,
      bucket: bucket,
      totalBytes: fileData.length,
      transferredBytes: 0,
      createdAt: now,
      updatedAt: now,
      filename: filename,
      dedupeKey: dedupeKey,
    );
    return id;
  }

  Future<String> queueDownload(
    String fileId, {
    String bucket = 'default',
    String? localPath,
    String? dedupeKey,
  }) async {
    final id = 'web_download_${DateTime.now().microsecondsSinceEpoch}';
    final now = DateTime.now().millisecondsSinceEpoch;
    _tasks[id] = FileTransferTask(
      taskId: id,
      kind: FileTransferKind.download,
      status: FileTransferStatus.pending,
      bucket: bucket,
      totalBytes: 0,
      transferredBytes: 0,
      createdAt: now,
      updatedAt: now,
      fileId: fileId,
      localPath: localPath,
      dedupeKey: dedupeKey,
    );
    return id;
  }

  Future<List<FileTransferTask>> listTransferTasks() async =>
      List<FileTransferTask>.unmodifiable(_tasks.values);

  Future<void> pauseTransfer(String taskId) async {}
  Future<void> resumeTransfer(String taskId) async {}
  Future<void> cancelTransfer(String taskId) async {
    _tasks.remove(taskId);
  }

  Future<void> pauseAllTransfers() async {}
  Future<void> resumeAllTransfers() async {}
  Future<void> clearCompletedTransfers() async {}
  void clearCache() {}
}

class MessagingClient {
  MessagingClient(
    this.apiEndpoint, {
    this.appId = 0,
    this.preferredStorageBackend = StorageBackendType.platformDefault,
    this.storagePath,
  });

  final String apiEndpoint;
  final int appId;
  final StorageBackendType preferredStorageBackend;
  final String? storagePath;
  MessageListener? _messageListener;
  ConnectionStateListener? _connectionStateListener;
  ConnectionState _connectionState = ConnectionState.disconnected;
  late final FileClient fileClient = FileClient(apiEndpoint);

  ConnectionState get connectionState => _connectionState;

  void setMessageListener(MessageListener? listener) {
    _messageListener = listener;
  }

  void setConnectionStateListener(ConnectionStateListener? listener) {
    _connectionStateListener = listener;
  }

  Future<void> connect() async {
    _setConnectionState(ConnectionState.connected);
  }

  void disconnect() {
    _setConnectionState(ConnectionState.disconnected);
  }

  Future<void> reconnect() async {
    _setConnectionState(ConnectionState.connected);
  }

  Future<void> sendMessage(String content, String recipient) async {
    if (content.isEmpty || recipient.isEmpty) {
      throw const InvalidInputException('content and recipient are required');
    }
    _messageListener?.call(Message(
      id: 'web_msg_${DateTime.now().microsecondsSinceEpoch}',
      content: content,
      sender: 'you',
      recipient: recipient,
      timestamp: DateTime.now().millisecondsSinceEpoch,
    ));
  }

  Future<List<Message>> getMessageHistory({int limit = 50}) async => [];

  Future<List<Message>> getUserMessageHistory({
    required String userId,
    int limit = 50,
  }) async {
    if (userId.trim().isEmpty) {
      throw const InvalidInputException('userId cannot be empty');
    }
    return [];
  }

  Future<SdkDialogPage> getLocalDialogsPage({
    int folderId = 0,
    int limit = 50,
    int offset = 0,
  }) async {
    if (folderId < 0) {
      throw const InvalidInputException('folderId must be non-negative');
    }
    if (limit <= 0) {
      throw const InvalidInputException('limit must be greater than zero');
    }
    if (offset < 0) {
      throw const InvalidInputException('offset must be non-negative');
    }
    return SdkDialogPage(
      dialogs: const [],
      folderId: folderId,
      limit: limit,
      offset: offset,
      nextOffset: null,
    );
  }

  Future<SdkDialogSummary?> getLocalDialog({
    required int peerType,
    required int peerId,
  }) async {
    if (peerType <= 0 || peerId <= 0) {
      throw const InvalidInputException('peerType and peerId must be positive');
    }
    return null;
  }

  Future<SdkDialogSummary?> getLocalDialogById(SdkDialogId dialogId) async {
    if (dialogId.key.trim().isEmpty) {
      throw const InvalidInputException('dialogId key must not be empty');
    }
    return null;
  }

  Future<void> configureProtocolRuntime({
    required String userId,
    required String accessToken,
    String? serverUrl,
    int? appId,
    StorageBackendType? preferredStorageBackend,
    String? storagePath,
  }) async {
    if (userId.trim().isEmpty || accessToken.trim().isEmpty) {
      throw const InvalidInputException(
          'userId and accessToken cannot be empty');
    }
  }

  Future<Uint8List> accountSetAuthorizationTtlRaw(Uint8List request) async {
    throw const NetworkException(
      'WASM messaging runtime is unavailable through the Flutter web wrapper',
    );
  }

  Future<Uint8List> messagesGetDhConfigRaw(Uint8List request) async {
    throw const NetworkException(
      'WASM messaging runtime is unavailable through the Flutter web wrapper',
    );
  }

  String getUpdatesStorageBackendName() => 'web-mock';

  HoleMetricsSnapshot getHoleMetricsSnapshot() {
    return const HoleMetricsSnapshot.zero();
  }

  E2eeMetricsSnapshot getE2eeMetricsSnapshot() {
    return const E2eeMetricsSnapshot.zero();
  }

  void _setConnectionState(ConnectionState state) {
    _connectionState = state;
    _connectionStateListener?.call(state);
  }
}

class PlatformIntegration {
  static Future<PlatformInfo> getPlatformInfo() async => const PlatformInfo(
        platform: 'web',
        sdkVersion: '0.1.0',
        platformVersion: 'browser',
        isNativeLibraryLoaded: false,
      );

  static Future<String> getPlatformVersion() async => 'browser';
  static Future<bool> isNativeLibraryLoaded() async => false;
  static Future<void> initializePlatform(
      {Map<String, Object?>? configuration}) async {}
  static Future<void> cleanupPlatform() async {}
  static Future<String> getDefaultStoragePath() async =>
      'indexeddb://mp_sdk';
  static Future<void> configurePlatformOptimizations() async {}
  static Future<Map<String, bool>> getPlatformCapabilities() async => {
        'fileOperations': false,
        'messaging': false,
        'authentication': false,
        'backgroundProcessing': false,
        'notifications': false,
        'biometricAuth': false,
      };
  static Future<void> e2eeSetChatPeerMapping(
      int chatId, int peerUserId) async {}
  static Future<void> e2eeSetChatPeerCandidates(
      int chatId, List<int> peerUserIds) async {}
  static Future<Map<String, String>> e2eeRuntimeCapabilities() async =>
      {'platform': 'web', 'nativeLibraryLoaded': 'false'};
}

class LibraryLoader {
  static bool get isLoaded => false;
  static bool get hasSdkSymbols => false;
  static bool isNativeLibraryAvailable() => false;
  static Future<void> loadLibrary() async {}
  static Map<String, String> getPlatformInfo() => {
        'platform': 'web',
        'architecture': 'wasm/js',
        'isLoaded': 'false',
        'libraryPath': 'not-applicable',
      };
  static String? getSdkVersion() => '0.1.0';
}

class MpSdkFlutter {
  static const String version = '0.1.0';

  static Future<void> initialize() async {}
  static Future<String> getPlatformVersion() async => 'browser';
  static Future<bool> isNativeLibraryLoaded() async => false;
  static Future<PlatformInfo> getPlatformInfo() =>
      PlatformIntegration.getPlatformInfo();
  static Future<Map<String, bool>> getPlatformCapabilities() =>
      PlatformIntegration.getPlatformCapabilities();
  static Future<void> cleanup() async {}
  static Future<String> getDefaultStoragePath() =>
      PlatformIntegration.getDefaultStoragePath();
}
