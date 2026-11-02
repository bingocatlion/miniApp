/// Messaging client for the Owl SDK Flutter plugin
library mp_sdk_flutter.messaging_client;

import 'dart:async';
import 'dart:typed_data';
import 'package:mp_sdk/mp_sdk.dart' as dart_sdk;
import 'package:mp_sdk/src/messaging.dart' as dart_messaging;
import 'types.dart';
import 'auth_manager.dart';
import 'file_manager.dart';
import 'exceptions.dart';
import 'library_loader.dart';

/// Manages real-time messaging functionality
class MessagingClient {
  final String _apiEndpoint;
  final AuthManager _authManager;
  final int _appId;
  final StorageBackendType _preferredStorageBackend;
  final String? _storagePath;
  late final FileClient _fileClient;
  dart_messaging.MessagingClient? _nativeMessagingClient;
  dart_sdk.SdkClient? _nativeSdkClient;

  MessageListener? _messageListener;
  ConnectionStateListener? _connectionStateListener;
  SdkUpdateListener? _updateListener;
  bool _nativeUpdateListenerRegistered = false;
  ConnectionState _connectionState = ConnectionState.disconnected;
  final StreamController<SdkUpdateEvent> _updatesController =
      StreamController<SdkUpdateEvent>.broadcast();

  final List<Message> _messageHistory = [];
  Timer? _heartbeatTimer;
  Timer? _reconnectTimer;

  /// Create a new messaging client
  MessagingClient(
    this._apiEndpoint,
    this._authManager, {
    int appId = 0,
    StorageBackendType preferredStorageBackend =
        StorageBackendType.platformDefault,
    String? storagePath,
  })  : _appId = appId,
        _preferredStorageBackend = preferredStorageBackend,
        _storagePath = storagePath {
    _fileClient = FileClient(_apiEndpoint, _authManager);
  }

  /// Get the file client for file operations
  FileClient get fileClient => _fileClient;

  /// Get the current connection state
  ConnectionState get connectionState => _connectionState;

  dart_messaging.MessagingClient? get _nativeClientOrNull {
    if (!LibraryLoader.hasSdkSymbols) {
      return null;
    }
    final nativeAuth = _authManager.ensureNativeAuthManager();
    if (nativeAuth == null) {
      return null;
    }
    final client = _nativeMessagingClient ??= dart_messaging.MessagingClient(
        _apiEndpoint, nativeAuth,
        preferredStorageBackend: _preferredStorageBackend.toDart(),
        storagePath: _storagePath);
    _bindPendingUpdateListener(client);
    return client;
  }

  dart_messaging.MessagingClient get _nativeClient {
    final client = _nativeClientOrNull;
    if (client == null) {
      throw const AuthenticationException(
        'Native messaging is unavailable. Login with a loaded native SDK library before using protocol runtime APIs.',
      );
    }
    return client;
  }

  dart_sdk.SdkClient get _nativeSdk {
    if (!LibraryLoader.hasSdkSymbols) {
      throw const AuthenticationException(
        'Native SDK is unavailable. Load the native SDK library before using protocol runtime APIs.',
      );
    }
    final client = _nativeSdkClient ??= dart_sdk.SdkClient(
      dart_sdk.SdkConfig(
        apiEndpoint: _deriveSdkApiEndpoint(_apiEndpoint),
        appId: _appId,
        preferredStorageBackend: dart_sdk.StorageBackendType.memory,
      ),
    );
    return client;
  }

  Future<dart_sdk.SdkClient> _ensureNativeSdkInitialized() async {
    final client = _nativeSdk;
    if (!client.isReady) {
      await client.initialize();
    }
    return client;
  }

  String _deriveSdkApiEndpoint(String endpoint) {
    final uri = Uri.parse(endpoint);
    if (uri.scheme == 'ws' || uri.scheme == 'wss') {
      final scheme = uri.scheme == 'ws' ? 'http' : 'https';
      return Uri(
        scheme: scheme,
        userInfo: uri.userInfo,
        host: uri.host,
        port: uri.hasPort ? uri.port : null,
      ).toString();
    }
    return endpoint;
  }

  /// Set the message listener
  void setMessageListener(MessageListener? listener) {
    _messageListener = listener;
  }

  /// Set the connection state listener
  void setConnectionStateListener(ConnectionStateListener? listener) {
    _connectionStateListener = listener;
  }

  /// Stream of native SDK update events.
  Stream<SdkUpdateEvent> get updatesStream => _updatesController.stream;

  /// Register or clear the native SDK update listener.
  void setUpdateListener(SdkUpdateListener? listener) {
    _updateListener = listener;
    final nativeClient = _nativeClientOrNull;
    if (nativeClient == null) {
      return;
    }
    if (listener == null) {
      nativeClient.clearUpdateListener();
      _nativeUpdateListenerRegistered = false;
      return;
    }
    _bindPendingUpdateListener(nativeClient, force: true);
  }

  /// Clear the native SDK update listener.
  void clearUpdateListener() {
    setUpdateListener(null);
  }

  /// Send a message to a recipient
  ///
  /// Throws [AuthenticationException] if not authenticated
  /// Throws [NetworkException] if not connected
  /// Throws [InvalidInputException] if content or recipient is empty
  Future<void> sendMessage(String content, String recipient) async {
    if (!_authManager.isAuthenticated) {
      throw const AuthenticationException('Not authenticated. Login first.');
    }

    if (_connectionState != ConnectionState.connected) {
      throw const NetworkException('Not connected to messaging service');
    }

    if (content.isEmpty) {
      throw const InvalidInputException('Message content cannot be empty');
    }

    if (recipient.isEmpty) {
      throw const InvalidInputException('Recipient cannot be empty');
    }

    try {
      final nativeClient = _nativeClientOrNull;
      if (nativeClient != null) {
        try {
          await nativeClient.sendMessage(content, recipient);
          return;
        } catch (e) {
          if (!_isNativeLibraryUnavailable(e)) {
            rethrow;
          }
        }
      }
      await _mockSendMessage(content, recipient);
    } catch (e) {
      if (e is SdkException) {
        rethrow;
      }
      throw NetworkException('Failed to send message: $e', cause: e);
    }
  }

  /// Get message history with optional limit
  ///
  /// Throws [AuthenticationException] if not authenticated
  Future<List<Message>> getMessageHistory({int limit = 50}) async {
    if (!_authManager.isAuthenticated) {
      throw const AuthenticationException('Not authenticated. Login first.');
    }

    try {
      // Return the most recent messages up to the limit
      final messages = _messageHistory.reversed.take(limit).toList();
      return messages.reversed.toList(); // Restore chronological order
    } catch (e) {
      throw NetworkException('Failed to get message history: $e', cause: e);
    }
  }

  /// Get private user history through the same scoped API shape as the native
  /// Dart FFI facade.
  ///
  /// In native Dart, this scope enters the core hole-aware history path. This
  /// Flutter alpha wrapper keeps mock-first behavior but exposes the same
  /// app-facing contract so Flutter code can migrate without changing calls.
  Future<List<Message>> getUserMessageHistory({
    required String userId,
    int limit = 50,
  }) async {
    final normalizedUserId = userId.trim();
    if (normalizedUserId.isEmpty) {
      throw const InvalidInputException('userId cannot be empty');
    }
    final nativeClient = _nativeClientOrNull;
    if (nativeClient != null) {
      try {
        final history = await nativeClient.getUserMessageHistory(
          userId: normalizedUserId,
          limit: limit,
        );
        return history.map(Message.fromDart).toList(growable: false);
      } catch (e) {
        if (!_isNativeLibraryUnavailable(e)) {
          rethrow;
        }
      }
    }

    final history = await getMessageHistory(limit: limit);
    return history
        .where((message) =>
            message.sender == normalizedUserId ||
            message.recipient == normalizedUserId)
        .toList(growable: false);
  }

  /// Report channel spam and preserve explicit backend API failures.
  Future<void> reportChannelSpam({
    required int channelId,
    required int channelAccessHash,
    required int targetUserId,
    required List<int> messageIds,
  }) async {
    try {
      await _nativeClient.reportChannelSpam(
        channelId: channelId,
        channelAccessHash: channelAccessHash,
        targetUserId: targetUserId,
        messageIds: messageIds,
      );
    } on dart_sdk.ApiError catch (error) {
      throw ApiError(error.code, error.message, cause: error);
    }
  }

  /// Report a channel anti-spam false positive and preserve API failures.
  Future<void> reportChannelAntiSpamFalsePositive({
    required int channelId,
    required int channelAccessHash,
    required int messageId,
  }) async {
    try {
      await _nativeClient.reportChannelAntiSpamFalsePositive(
        channelId: channelId,
        channelAccessHash: channelAccessHash,
        messageId: messageId,
      );
    } on dart_sdk.ApiError catch (error) {
      throw ApiError(error.code, error.message, cause: error);
    }
  }

  /// Invoke `account.setAuthorizationTTL` with a protobuf request payload.
  Future<Uint8List> accountSetAuthorizationTtlRaw(Uint8List request) {
    return _nativeClient.accountSetAuthorizationTtlRaw(request);
  }

  /// Invoke `initConnection` with a protobuf request payload.
  Future<Uint8List> initConnectionRaw(Uint8List request) {
    return _nativeClient.initConnectionRaw(request);
  }

  /// Invoke `messages.getDhConfig` with a protobuf request payload.
  Future<Uint8List> messagesGetDhConfigRaw(Uint8List request) {
    return _nativeClient.messagesGetDhConfigRaw(request);
  }

  /// Get a page of local SDK dialog summaries.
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
    final nativeClient = _nativeClientOrNull;
    if (nativeClient != null) {
      try {
        return SdkDialogPage.fromDart(
          await nativeClient.getLocalDialogsPage(
            folderId: folderId,
            limit: limit,
            offset: offset,
          ),
        );
      } catch (e) {
        if (!_isNativeLibraryUnavailable(e)) {
          rethrow;
        }
      }
    }
    return SdkDialogPage(
      dialogs: const [],
      folderId: folderId,
      limit: limit,
      offset: offset,
      nextOffset: null,
    );
  }

  /// Get one local dialog by numeric peer coordinates.
  Future<SdkDialogSummary?> getLocalDialog({
    required int peerType,
    required int peerId,
  }) async {
    if (peerType <= 0) {
      throw const InvalidInputException('peerType must be positive');
    }
    if (peerId <= 0) {
      throw const InvalidInputException('peerId must be positive');
    }
    final nativeClient = _nativeClientOrNull;
    if (nativeClient == null) {
      return null;
    }
    final dialog = await nativeClient.getLocalDialog(
      peerType: peerType,
      peerId: peerId,
    );
    return dialog == null ? null : SdkDialogSummary.fromDart(dialog);
  }

  /// Get one local dialog by canonical dialog id.
  Future<SdkDialogSummary?> getLocalDialogById(SdkDialogId dialogId) async {
    if (dialogId.key.trim().isEmpty) {
      throw const InvalidInputException('dialogId key must not be empty');
    }
    final nativeClient = _nativeClientOrNull;
    if (nativeClient == null) {
      return null;
    }
    final dialog = await nativeClient.getLocalDialogById(dialogId.toDart());
    return dialog == null ? null : SdkDialogSummary.fromDart(dialog);
  }

  /// Mark a dialog as read through the native Dart SDK runtime.
  Future<void> markAsRead({
    required int peerType,
    required int peerId,
    required int maxMessageId,
  }) async {
    if (peerType <= 0) {
      throw const InvalidInputException('peerType must be positive');
    }
    if (peerId <= 0) {
      throw const InvalidInputException('peerId must be positive');
    }
    if (maxMessageId <= 0) {
      throw const InvalidInputException('maxMessageId must be positive');
    }
    final nativeClient = _nativeClientOrNull;
    if (nativeClient == null) {
      throw const NetworkException('Native messaging client is unavailable');
    }
    await nativeClient.markAsRead(
      peerType: peerType,
      peerId: peerId,
      maxMessageId: maxMessageId,
    );
  }

  /// Delete messages through the native Dart SDK runtime.
  Future<String> deleteMessages({
    required int peerType,
    required int peerId,
    required List<int> messageIds,
    bool revoke = false,
  }) async {
    if (peerType <= 0) {
      throw const InvalidInputException('peerType must be positive');
    }
    if (peerId <= 0) {
      throw const InvalidInputException('peerId must be positive');
    }
    if (messageIds.isEmpty || messageIds.any((id) => id <= 0)) {
      throw const InvalidInputException(
        'messageIds must be non-empty and positive',
      );
    }
    final nativeClient = _nativeClientOrNull;
    if (nativeClient == null) {
      throw const NetworkException('Native messaging client is unavailable');
    }
    return nativeClient.deleteMessages(
      peerType: peerType,
      peerId: peerId,
      messageIds: messageIds,
      revoke: revoke,
    );
  }

  /// Configure the native protocol runtime used by scoped history recovery.
  Future<void> configureProtocolRuntime({
    required String userId,
    required String accessToken,
    String? serverUrl,
    int? appId,
    StorageBackendType? preferredStorageBackend,
    String? storagePath,
  }) async {
    await _nativeClient.configureProtocolRuntimeWithStorage(
      userId: userId,
      accessToken: accessToken,
      serverUrl: serverUrl ?? _apiEndpoint,
      preferredStorageBackend:
          (preferredStorageBackend ?? _preferredStorageBackend).toDart(),
      storagePath: storagePath ?? _storagePath,
      appId: appId ?? _appId,
    );
    final sdkClient = await _ensureNativeSdkInitialized();
    sdkClient.configureProtocolRuntimeWithStorage(
      userId: userId,
      accessToken: accessToken,
      serverUrl: serverUrl ?? _apiEndpoint,
      preferredStorageBackend:
          (preferredStorageBackend ?? _preferredStorageBackend).toDart(),
      storagePath: storagePath ?? _storagePath,
      appId: appId ?? _appId,
    );
    _authManager.markProtocolRuntimeAuthenticated(accessToken);
    _setConnectionState(ConnectionState.connected);
  }

  /// Return the native updates storage backend name for diagnostics.
  String getUpdatesStorageBackendName() {
    final nativeClient = _nativeClientOrNull;
    if (nativeClient == null) {
      return 'mock';
    }
    return nativeClient.getUpdatesStorageBackendName();
  }

  /// Return the Flutter-side storage backend preference for diagnostics.
  StorageBackendType get preferredStorageBackend => _preferredStorageBackend;

  /// Return the Flutter-side protocol runtime app_id default.
  int get appId => _appId;

  /// Return the Flutter-side storage directory default.
  String? get storagePath => _storagePath;

  /// Return SDK hole-aware history metrics for Flutter diagnostics.
  ///
  /// When a native Dart FFI auth manager is available, this delegates to the
  /// production Dart SDK counters. Otherwise the alpha wrapper returns zero.
  HoleMetricsSnapshot getHoleMetricsSnapshot() {
    final nativeClient = _nativeClientOrNull;
    if (nativeClient != null) {
      try {
        return HoleMetricsSnapshot.fromDart(
          nativeClient.getHoleMetricsSnapshot(),
        );
      } catch (e) {
        if (!_isNativeLibraryUnavailable(e)) {
          rethrow;
        }
      }
    }
    return const HoleMetricsSnapshot.zero();
  }

  /// Return SDK E2EE/QTS sync metrics for Flutter diagnostics.
  ///
  /// When a native Dart FFI auth manager is available, this delegates to the
  /// production Dart SDK counters. Otherwise the alpha wrapper returns zero.
  E2eeMetricsSnapshot getE2eeMetricsSnapshot() {
    final nativeSdkClient = _nativeSdkClient;
    if (nativeSdkClient != null && nativeSdkClient.isReady) {
      return E2eeMetricsSnapshot.fromDart(
        nativeSdkClient.getE2eeMetricsSnapshot(),
      );
    }
    final nativeClient = _nativeClientOrNull;
    if (nativeClient != null) {
      try {
        return E2eeMetricsSnapshot.fromDart(
          nativeClient.getE2eeMetricsSnapshot(),
        );
      } catch (e) {
        if (!_isNativeLibraryUnavailable(e)) {
          rethrow;
        }
      }
    }
    return const E2eeMetricsSnapshot.zero();
  }

  /// Trigger one native `updates.getDifference` sync cycle.
  ///
  /// This diagnostic hook is used by reconnect/recovery tests and app-level
  /// recovery flows. It delegates to the production Dart FFI client when the
  /// native library is available.
  Future<void> triggerUpdatesSyncOnce() async {
    _nativeSdk.triggerUpdatesSyncOnce();
  }

  /// Initialize the native private E2EE runtime used by Updates decryption.
  ///
  /// The Flutter wrapper currently exposes the production smoke-test path with
  /// an in-memory private E2EE store. Persistent E2EE store selection remains on
  /// the lower-level Dart SDK surface.
  void e2eeInitPrivateRuntime({
    required int userId,
    required String deviceId,
  }) {
    _nativeSdk.e2eeInitPrivateRuntime(
      userId: userId,
      deviceId: deviceId,
    );
  }

  /// Attach the initialized private E2EE runtime to Updates decryption.
  void e2eeAttachPrivateRuntimeToUpdates() {
    _nativeSdk.e2eeAttachPrivateRuntimeToUpdates();
  }

  /// Set explicit chat-to-peer mapping for encrypted update decryption.
  void e2eeSetChatPeerMapping(int chatId, int peerUserId) {
    _nativeSdk.e2eeSetChatPeerMapping(chatId, peerUserId);
  }

  /// Connect to the messaging service
  ///
  /// Throws [AuthenticationException] if not authenticated
  Future<void> connect() async {
    if (!_authManager.isAuthenticated) {
      throw const AuthenticationException('Not authenticated. Login first.');
    }

    if (_connectionState == ConnectionState.connected) {
      return; // Already connected
    }

    try {
      _setConnectionState(ConnectionState.connecting);
      await _mockConnect();
      _setConnectionState(ConnectionState.connected);
      _startHeartbeat();
    } catch (e) {
      _setConnectionState(ConnectionState.disconnected);
      if (e is SdkException) {
        rethrow;
      }
      throw NetworkException('Failed to connect: $e', cause: e);
    }
  }

  /// Disconnect from the messaging service
  void disconnect() {
    if (_connectionState == ConnectionState.disconnected) {
      return; // Already disconnected
    }

    _stopHeartbeat();
    _stopReconnectTimer();
    clearUpdateListener();
    _nativeMessagingClient?.dispose();
    _nativeMessagingClient = null;
    _nativeSdkClient?.dispose();
    _nativeSdkClient = null;
    _setConnectionState(ConnectionState.disconnected);
  }

  /// Attempt to reconnect to the messaging service
  Future<void> reconnect() async {
    if (_connectionState == ConnectionState.connected) {
      return; // Already connected
    }

    try {
      _setConnectionState(ConnectionState.reconnecting);
      await _mockReconnect();
      _setConnectionState(ConnectionState.connected);
      _startHeartbeat();
    } catch (e) {
      _setConnectionState(ConnectionState.disconnected);
      _scheduleReconnect();
      if (e is SdkException) {
        rethrow;
      }
      throw NetworkException('Failed to reconnect: $e', cause: e);
    }
  }

  /// Set the connection state and notify listeners
  void _setConnectionState(ConnectionState state) {
    if (_connectionState != state) {
      _connectionState = state;
      _connectionStateListener?.call(state);
    }
  }

  /// Start heartbeat to maintain connection
  void _startHeartbeat() {
    _stopHeartbeat();
    _heartbeatTimer = Timer.periodic(const Duration(seconds: 30), (timer) {
      _sendHeartbeat();
    });
  }

  /// Stop heartbeat timer
  void _stopHeartbeat() {
    _heartbeatTimer?.cancel();
    _heartbeatTimer = null;
  }

  /// Send heartbeat to maintain connection
  void _sendHeartbeat() async {
    try {
      // Mock heartbeat - in real implementation this would ping the server
      await Future.delayed(const Duration(milliseconds: 100));
    } catch (e) {
      // Connection lost, attempt to reconnect
      _setConnectionState(ConnectionState.disconnected);
      _scheduleReconnect();
    }
  }

  /// Schedule automatic reconnection
  void _scheduleReconnect() {
    _stopReconnectTimer();
    _reconnectTimer = Timer(const Duration(seconds: 5), () {
      if (_connectionState == ConnectionState.disconnected) {
        reconnect().catchError((e) {
          // Reconnection failed, schedule another attempt
          _scheduleReconnect();
        });
      }
    });
  }

  /// Stop reconnect timer
  void _stopReconnectTimer() {
    _reconnectTimer?.cancel();
    _reconnectTimer = null;
  }

  // Mock implementations for the wrapper structure

  Future<void> _mockConnect() async {
    // Simulate connection delay
    await Future.delayed(const Duration(milliseconds: 500));

    // Simulate receiving some initial messages
    _simulateIncomingMessages();
  }

  Future<void> _mockReconnect() async {
    // Simulate reconnection delay
    await Future.delayed(const Duration(milliseconds: 800));
  }

  Future<void> _mockSendMessage(String content, String recipient) async {
    // Simulate sending delay
    await Future.delayed(const Duration(milliseconds: 200));

    // Create the sent message
    final message = Message(
      id: 'msg_${DateTime.now().millisecondsSinceEpoch}',
      content: content,
      sender: 'current_user', // In real implementation, get from auth manager
      recipient: recipient,
      timestamp: DateTime.now().millisecondsSinceEpoch,
    );

    // Add to history
    _messageHistory.add(message);

    // Simulate echo response after a delay
    Timer(const Duration(milliseconds: 500), () {
      final echoMessage = Message(
        id: 'echo_${DateTime.now().millisecondsSinceEpoch}',
        content: 'Echo: $content',
        sender: recipient,
        recipient: 'current_user',
        timestamp: DateTime.now().millisecondsSinceEpoch,
      );

      _messageHistory.add(echoMessage);
      _messageListener?.call(echoMessage);
    });
  }

  /// Simulate incoming messages for testing
  void _simulateIncomingMessages() {
    Timer.periodic(const Duration(seconds: 10), (timer) {
      if (_connectionState != ConnectionState.connected) {
        timer.cancel();
        return;
      }

      final message = Message(
        id: 'incoming_${DateTime.now().millisecondsSinceEpoch}',
        content: 'Hello from the server! Time: ${DateTime.now()}',
        sender: 'server',
        recipient: 'current_user',
        timestamp: DateTime.now().millisecondsSinceEpoch,
      );

      _messageHistory.add(message);
      _messageListener?.call(message);
    });
  }

  @override
  String toString() {
    return 'MessagingClient(apiEndpoint: $_apiEndpoint, connectionState: $_connectionState, messageCount: ${_messageHistory.length})';
  }

  bool _isNativeLibraryUnavailable(Object error) {
    final text = error.toString();
    return text.contains('Failed to load') ||
        text.contains('DynamicLibrary.open') ||
        text.contains('no such file') ||
        text.contains('Native library not loaded') ||
        text.contains('Native SDK library path is not configured');
  }

  void _bindPendingUpdateListener(
    dart_messaging.MessagingClient nativeClient, {
    bool force = false,
  }) {
    if (_updateListener == null) {
      return;
    }
    if (_nativeUpdateListenerRegistered && !force) {
      return;
    }
    nativeClient.setUpdateListener((event) {
      final flutterEvent = SdkUpdateEvent.fromDart(event);
      _updateListener?.call(flutterEvent);
      if (!_updatesController.isClosed) {
        _updatesController.add(flutterEvent);
      }
    });
    _nativeUpdateListenerRegistered = true;
  }
}
