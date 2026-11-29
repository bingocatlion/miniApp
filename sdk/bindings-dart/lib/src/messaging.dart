import 'dart:ffi' as ffi;
import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';
import 'package:ffi/ffi.dart';

import 'auth.dart';
import 'bindings.dart' as bindings;
import 'error.dart';
import 'library_loader.dart';
import 'native_async.dart';
import 'types.dart' show ConnectionState, Message, StorageBackendType;
import 'updates.dart';

export 'types.dart' show ConnectionState, Message;
export 'updates.dart';

/// Message listener callback
typedef MessageListener = void Function(Message message);

/// Connection state listener callback
typedef ConnectionStateListener = void Function(ConnectionState state);

/// SDK hole-aware message history metrics.
class HoleMetricsSnapshot {
  final int holeOpenTotal;
  final int holeHitTotal;
  final int holeCloseTotal;
  final int historyFetchTotal;

  const HoleMetricsSnapshot({
    required this.holeOpenTotal,
    required this.holeHitTotal,
    required this.holeCloseTotal,
    required this.historyFetchTotal,
  });

  const HoleMetricsSnapshot.zero()
      : holeOpenTotal = 0,
        holeHitTotal = 0,
        holeCloseTotal = 0,
        historyFetchTotal = 0;

  factory HoleMetricsSnapshot.fromJson(Map<String, dynamic> json) {
    int readCounter(String snakeName, String camelName) {
      final value = json[snakeName] ?? json[camelName];
      if (value is num) {
        return value.toInt();
      }
      return 0;
    }

    return HoleMetricsSnapshot(
      holeOpenTotal: readCounter('hole_open_total', 'holeOpenTotal'),
      holeHitTotal: readCounter('hole_hit_total', 'holeHitTotal'),
      holeCloseTotal: readCounter('hole_close_total', 'holeCloseTotal'),
      historyFetchTotal:
          readCounter('history_fetch_total', 'historyFetchTotal'),
    );
  }

  Map<String, dynamic> toJson() => {
        'hole_open_total': holeOpenTotal,
        'hole_hit_total': holeHitTotal,
        'hole_close_total': holeCloseTotal,
        'history_fetch_total': historyFetchTotal,
      };

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is HoleMetricsSnapshot &&
          other.holeOpenTotal == holeOpenTotal &&
          other.holeHitTotal == holeHitTotal &&
          other.holeCloseTotal == holeCloseTotal &&
          other.historyFetchTotal == historyFetchTotal;

  @override
  int get hashCode => Object.hash(
        holeOpenTotal,
        holeHitTotal,
        holeCloseTotal,
        historyFetchTotal,
      );
}

/// SDK E2EE/QTS sync metrics.
class E2eeMetricsSnapshot {
  final int e2eeSyncBatchTotal;
  final int e2eeSyncRollbackTotal;
  final int decryptFailureTotal;

  const E2eeMetricsSnapshot({
    required this.e2eeSyncBatchTotal,
    required this.e2eeSyncRollbackTotal,
    required this.decryptFailureTotal,
  });

  const E2eeMetricsSnapshot.zero()
      : e2eeSyncBatchTotal = 0,
        e2eeSyncRollbackTotal = 0,
        decryptFailureTotal = 0;

  factory E2eeMetricsSnapshot.fromJson(Map<String, dynamic> json) {
    int readCounter(String snakeName, String camelName) {
      final value = json[snakeName] ?? json[camelName];
      if (value is num) {
        return value.toInt();
      }
      return 0;
    }

    return E2eeMetricsSnapshot(
      e2eeSyncBatchTotal:
          readCounter('e2ee_sync_batch_total', 'e2eeSyncBatchTotal'),
      e2eeSyncRollbackTotal:
          readCounter('e2ee_sync_rollback_total', 'e2eeSyncRollbackTotal'),
      decryptFailureTotal:
          readCounter('decrypt_failure_total', 'decryptFailureTotal'),
    );
  }

  Map<String, dynamic> toJson() => {
        'e2ee_sync_batch_total': e2eeSyncBatchTotal,
        'e2ee_sync_rollback_total': e2eeSyncRollbackTotal,
        'decrypt_failure_total': decryptFailureTotal,
      };

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is E2eeMetricsSnapshot &&
          other.e2eeSyncBatchTotal == e2eeSyncBatchTotal &&
          other.e2eeSyncRollbackTotal == e2eeSyncRollbackTotal &&
          other.decryptFailureTotal == decryptFailureTotal;

  @override
  int get hashCode => Object.hash(
        e2eeSyncBatchTotal,
        e2eeSyncRollbackTotal,
        decryptFailureTotal,
      );
}

/// Stable identifier for a local SDK dialog.
class SdkDialogId {
  final int appId;
  final String peerType;
  final int peerId;
  final String key;

  const SdkDialogId({
    required this.appId,
    required this.peerType,
    required this.peerId,
    required this.key,
  });

  factory SdkDialogId.fromJson(Map<String, dynamic> json) {
    final appId = _readInt(json, 'app_id');
    final peerType = _readString(json, 'peer_type');
    final peerId = _readInt(json, 'peer_id');
    final key = _readString(json, 'key');
    return SdkDialogId(
      appId: appId,
      peerType: peerType,
      peerId: peerId,
      key: key.isEmpty ? '$appId:$peerType:$peerId' : key,
    );
  }

  Map<String, dynamic> toJson() => {
        'app_id': appId,
        'peer_type': peerType,
        'peer_id': peerId,
        'key': key,
      };

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is SdkDialogId &&
          other.appId == appId &&
          other.peerType == peerType &&
          other.peerId == peerId &&
          other.key == key;

  @override
  int get hashCode => Object.hash(appId, peerType, peerId, key);
}

/// Local SDK dialog summary used by app-level conversation lists.
class SdkDialogSummary {
  final SdkDialogId dialogId;
  final int appId;
  final int peerType;
  final String peerTypeName;
  final int peerId;
  final int topMessage;
  final int readInboxMax;
  final int readOutboxMax;
  final int unreadCount;
  final int unreadMentions;
  final int unreadReactions;
  final int pts;
  final int folderId;
  final int? ttlPeriod;
  final bool hasDraft;
  final int pinnedOrder;
  final bool isPinned;
  final bool isUnreadMark;
  final int? notifyMuteUntil;
  final int updatedAt;

  const SdkDialogSummary({
    required this.dialogId,
    required this.appId,
    required this.peerType,
    required this.peerTypeName,
    required this.peerId,
    required this.topMessage,
    required this.readInboxMax,
    required this.readOutboxMax,
    required this.unreadCount,
    required this.unreadMentions,
    required this.unreadReactions,
    required this.pts,
    required this.folderId,
    required this.ttlPeriod,
    required this.hasDraft,
    required this.pinnedOrder,
    required this.isPinned,
    required this.isUnreadMark,
    required this.notifyMuteUntil,
    required this.updatedAt,
  });

  factory SdkDialogSummary.fromJson(Map<String, dynamic> json) {
    final dialogIdJson = json['dialog_id'];
    final dialogId = dialogIdJson is Map
        ? SdkDialogId.fromJson(Map<String, dynamic>.from(dialogIdJson))
        : SdkDialogId(
            appId: _readInt(json, 'app_id'),
            peerType: _readString(json, 'peer_type_name'),
            peerId: _readInt(json, 'peer_id'),
            key:
                '${_readInt(json, 'app_id')}:${_readString(json, 'peer_type_name')}:${_readInt(json, 'peer_id')}',
          );
    return SdkDialogSummary(
      dialogId: dialogId,
      appId: _readInt(json, 'app_id'),
      peerType: _readInt(json, 'peer_type'),
      peerTypeName: _readString(json, 'peer_type_name'),
      peerId: _readInt(json, 'peer_id'),
      topMessage: _readInt(json, 'top_message'),
      readInboxMax: _readInt(json, 'read_inbox_max'),
      readOutboxMax: _readInt(json, 'read_outbox_max'),
      unreadCount: _readInt(json, 'unread_count'),
      unreadMentions: _readInt(json, 'unread_mentions'),
      unreadReactions: _readInt(json, 'unread_reactions'),
      pts: _readInt(json, 'pts'),
      folderId: _readInt(json, 'folder_id'),
      ttlPeriod: _readOptionalInt(json, 'ttl_period'),
      hasDraft: _readBool(json, 'has_draft'),
      pinnedOrder: _readInt(json, 'pinned_order'),
      isPinned: _readBool(json, 'is_pinned'),
      isUnreadMark: _readBool(json, 'is_unread_mark'),
      notifyMuteUntil: _readOptionalInt(json, 'notify_mute_until'),
      updatedAt: _readInt(json, 'updated_at'),
    );
  }

  Map<String, dynamic> toJson() => {
        'dialog_id': dialogId.toJson(),
        'app_id': appId,
        'peer_type': peerType,
        'peer_type_name': peerTypeName,
        'peer_id': peerId,
        'top_message': topMessage,
        'read_inbox_max': readInboxMax,
        'read_outbox_max': readOutboxMax,
        'unread_count': unreadCount,
        'unread_mentions': unreadMentions,
        'unread_reactions': unreadReactions,
        'pts': pts,
        'folder_id': folderId,
        'ttl_period': ttlPeriod,
        'has_draft': hasDraft,
        'pinned_order': pinnedOrder,
        'is_pinned': isPinned,
        'is_unread_mark': isUnreadMark,
        'notify_mute_until': notifyMuteUntil,
        'updated_at': updatedAt,
      };
}

/// Page of local SDK dialog summaries sorted by the Core SDK storage layer.
class SdkDialogPage {
  final List<SdkDialogSummary> dialogs;
  final int folderId;
  final int limit;
  final int offset;
  final int? nextOffset;

  const SdkDialogPage({
    required this.dialogs,
    required this.folderId,
    required this.limit,
    required this.offset,
    required this.nextOffset,
  });

  factory SdkDialogPage.fromJson(Map<String, dynamic> json) {
    final dialogs = (json['dialogs'] as List? ?? const [])
        .whereType<Map>()
        .map((entry) => SdkDialogSummary.fromJson(
              Map<String, dynamic>.from(entry),
            ))
        .toList(growable: false);
    return SdkDialogPage(
      dialogs: dialogs,
      folderId: _readInt(json, 'folder_id'),
      limit: _readInt(json, 'limit'),
      offset: _readInt(json, 'offset'),
      nextOffset: _readOptionalInt(json, 'next_offset'),
    );
  }

  Map<String, dynamic> toJson() => {
        'dialogs': dialogs.map((dialog) => dialog.toJson()).toList(),
        'folder_id': folderId,
        'limit': limit,
        'offset': offset,
        'next_offset': nextOffset,
      };
}

int _readInt(Map<String, dynamic> json, String key) {
  final value = json[key];
  if (value is num) {
    return value.toInt();
  }
  return 0;
}

int? _readOptionalInt(Map<String, dynamic> json, String key) {
  final value = json[key];
  if (value is num) {
    return value.toInt();
  }
  return null;
}

bool _readBool(Map<String, dynamic> json, String key) {
  final value = json[key];
  return value is bool ? value : false;
}

String _readString(Map<String, dynamic> json, String key) {
  final value = json[key];
  return value is String ? value : '';
}

/// Messaging client for real-time communication
///
/// Provides type-safe Dart API for messaging operations with proper
/// memory management, async operation support, and Stream-based events.
class MessagingClient {
  /// API endpoint
  final String apiEndpoint;

  /// Authentication manager
  final AuthManager authManager;

  /// Updates/message sync storage backend used by native history recovery.
  final StorageBackendType preferredStorageBackend;

  /// Optional storage directory for native history recovery (updates live in
  /// `<storagePath>/updates_storage.db`); a database name prefix on web.
  final String? storagePath;

  /// Native FFI pointer to the MessagingClient
  ffi.Pointer<bindings.MessagingClient>? _nativePtr;

  /// FFI bindings instance
  bindings.MpSdkBindings? _bindings;

  /// Whether this instance has been disposed
  bool _disposed = false;

  /// Current message listener
  MessageListener? _messageListener;

  /// Current connection state listener
  ConnectionStateListener? _connectionStateListener;

  /// Current SDK update listener.
  Future<void>? _initialization;
  Future<void> _listenerTail = Future<void>.value();
  Future<void>? _disposal;

  /// Native callback for SDK update events.
  ffi.NativeCallable<bindings.DartUpdateCallbackNative>? _updateCallback;

  /// Message stream controller
  final StreamController<Message> _messageStreamController =
      StreamController<Message>.broadcast();

  /// Connection state stream controller
  final StreamController<ConnectionState> _connectionStateStreamController =
      StreamController<ConnectionState>.broadcast();

  /// SDK update stream controller.
  final StreamController<SdkUpdateEvent> _updatesController =
      StreamController<SdkUpdateEvent>.broadcast();

  /// Message history cache
  final List<Message> _messageHistory = [];

  /// Current connection state
  ConnectionState _connectionState = ConnectionState.disconnected;

  /// Create a new messaging client
  MessagingClient(
    this.apiEndpoint,
    this.authManager, {
    this.preferredStorageBackend = StorageBackendType.platformDefault,
    this.storagePath,
  }) {
    if (!LibraryLoader.hasExplicitLibraryPath) {
      return;
    }
    _bindings = bindings.MpSdkBindings(LibraryLoader.library);
    final initialization = _initializeNative();
    _initialization = initialization;
    unawaited(initialization.then<void>(
      (_) {},
      onError: (Object _, StackTrace __) {},
    ));
  }

  /// Waits for native storage initialization when the SDK library is loaded.
  Future<void> get ready async {
    _checkDisposed();
    await _initialization;
  }

  /// Installs or releases the handle returned by asynchronous initialization.
  Future<void> _initializeNative() async {
    final auth = authManager.nativePtr;
    final handle = await awaitNativeHandle(_bindingsInstance, (callback) {
      final apiEndpointPtr = apiEndpoint.toNativeUtf8();
      final storagePathPtr = storagePath?.toNativeUtf8();
      try {
        return _bindingsInstance
            .mp_sdk_ffi_messaging_client_new_with_storage_config_async(
          apiEndpointPtr.cast(),
          auth,
          preferredStorageBackend.ffiValue,
          storagePathPtr?.cast() ?? ffi.nullptr,
          callback,
        );
      } finally {
        malloc.free(apiEndpointPtr);
        if (storagePathPtr != null) malloc.free(storagePathPtr);
      }
    }, _checkError);
    if (handle == ffi.nullptr) {
      throw InternalError('Failed to create native MessagingClient');
    }
    final client = handle.cast<bindings.MessagingClient>();
    if (_disposed) {
      _bindingsInstance.mp_sdk_ffi_messaging_client_free(client);
    } else {
      _nativePtr = client;
    }
  }

  /// Ensure the client is not disposed
  void _checkDisposed() {
    if (_disposed) {
      throw InternalError('MessagingClient has been disposed');
    }
  }

  bindings.MpSdkBindings get _bindingsInstance {
    final bindings = _bindings;
    if (bindings == null) {
      throw ConfigurationError(
        'Native SDK library path is not configured. Set '
        'MP_SDK_FFI_LIB_PATH before using MessagingClient native APIs.',
      );
    }
    return bindings;
  }

  bool get _hasNativeClient =>
      _nativePtr != null && _nativePtr != ffi.nullptr && _bindings != null;

  void _requireNativeClient(String operation) {
    if (_bindings == null) {
      throw ConfigurationError(
        '$operation requires a loaded native SDK library. Set '
        'MP_SDK_FFI_LIB_PATH before using protocol runtime APIs.',
      );
    }
  }

  /// Convert FFI error code to Dart exception
  void _checkError(int errorCode, [String? completedDetail]) {
    String withNativeDetail(String fallback) {
      final detail = completedDetail ?? _takeNativeLastError();
      if (detail == null || detail.trim().isEmpty) {
        return fallback;
      }
      return '$fallback: $detail';
    }

    switch (errorCode) {
      case 0: // SDK_ERROR_NONE
        return;
      case 1: // SDK_ERROR_NETWORK
        throw NetworkError(
          withNativeDetail('Network error during messaging operation'),
        );
      case 2: // SDK_ERROR_AUTHENTICATION
        throw AuthenticationError(
          withNativeDetail('Authentication required for messaging'),
        );
      case 4: // SDK_ERROR_INVALID_INPUT
        throw InvalidInputError(
          withNativeDetail('Invalid messaging parameters'),
        );
      case 5: // SDK_ERROR_OPERATION_CANCELLED
        throw OperationCancelledError(completedDetail ?? _takeNativeLastError());
      case 6: // SDK_ERROR_STORAGE
        throw StorageError(
          withNativeDetail('Storage error during messaging operation'),
        );
      case 8: // SDK_ERROR_FEATURE_NOT_SUPPORTED
        throw ConfigurationError(
          withNativeDetail('Messaging feature is not supported'),
        );
      case 9: // SDK_ERROR_API
        final detail = withNativeDetail('Backend API error');
        throw ApiError(parseBackendApiErrorCode(detail), detail);
      default:
        throw UnknownError(
          withNativeDetail('Unknown messaging error: $errorCode'),
        );
    }
  }

  String? _takeNativeLastError() {
    try {
      final ptr = _bindingsInstance.mp_sdk_ffi_last_error_message();
      if (ptr == ffi.nullptr) {
        return null;
      }
      try {
        return ptr.cast<Utf8>().toDartString();
      } finally {
        _bindingsInstance.mp_sdk_ffi_free_string(ptr);
      }
    } catch (_) {
      return null;
    }
  }

  /// Set message listener (deprecated - use messageStream instead)
  @Deprecated('Use messageStream instead for better async support')
  void setMessageListener(MessageListener? listener) {
    _messageListener = listener;
  }

  /// Set connection state listener (deprecated - use connectionStateStream instead)
  @Deprecated('Use connectionStateStream instead for better async support')
  void setConnectionStateListener(ConnectionStateListener? listener) {
    _connectionStateListener = listener;
  }

  /// Stream of incoming messages
  ///
  /// Provides a Stream-based API for receiving messages with proper
  /// async/await support and automatic resource management.
  Stream<Message> get messageStream => _messageStreamController.stream;

  /// Stream of connection state changes
  ///
  /// Provides a Stream-based API for monitoring connection state changes.
  Stream<ConnectionState> get connectionStateStream =>
      _connectionStateStreamController.stream;

  ConnectionState get connectionState => _connectionState;

  /// Broadcast stream for native SDK update events.
  Stream<SdkUpdateEvent> get updatesStream => _updatesController.stream;

  /// Registers a listener and releases the previous callback after detachment.
  Future<void> setUpdateListener(SdkUpdateListener? listener) async {
    _checkDisposed();
    _requireNativeClient('setUpdateListener');
    final result = _listenerTail.then((_) => _afterNativeInitialization(() async {
          await _replaceUpdateListener(_nativePtr!, listener);
        }));
    _listenerTail =
        result.then<void>((_) {}, onError: (Object _, StackTrace __) {});
    return result;
  }

  /// Clears the native registration and closes its Dart callback.
  Future<void> clearUpdateListener() => setUpdateListener(null);

  /// Submits the replacement while retaining the old callback until confirmation.
  Future<void> _replaceUpdateListener(
    ffi.Pointer<bindings.MessagingClient> client,
    SdkUpdateListener? listener,
  ) async {
    if (listener == null && _updateCallback == null) return;
    final callback = listener == null
        ? null
        : ffi.NativeCallable<bindings.DartUpdateCallbackNative>.listener(
            (ffi.Pointer<ffi.Void> _, ffi.Pointer<ffi.Char> kind,
                    ffi.Pointer<ffi.Char> payload) =>
                _handleNativeUpdate(listener, kind, payload),
          );
    try {
      await awaitNativeString(
        _bindingsInstance,
        (completion) =>
            _bindingsInstance.mp_sdk_ffi_messaging_client_set_update_listener_async(
          client,
          ffi.nullptr,
          callback?.nativeFunction ?? ffi.nullptr,
          completion,
        ),
        _checkError,
      );
    } catch (_) {
      callback?.close();
      rethrow;
    }
    _updateCallback?.close();
    _updateCallback = callback;
  }

  /// Configure the native protocol runtime used by scoped history recovery.
  ///
  /// After this succeeds, [getUserMessageHistory] and
  /// [getMessageHistoryWithCursor] route through the core SDK hole-aware
  /// history API for concrete peer scopes instead of only reading local state.
  Future<void> configureProtocolRuntime({
    required String userId,
    required String accessToken,
    String? serverUrl,
  }) {
    return configureProtocolRuntimeWithStorage(
      userId: userId,
      accessToken: accessToken,
      serverUrl: serverUrl,
    );
  }

  /// Configure protocol runtime with explicit updates storage preferences.
  Future<void> configureProtocolRuntimeWithStorage({
    required String userId,
    required String accessToken,
    String? serverUrl,
    StorageBackendType? preferredStorageBackend,
    String? storagePath,
    int? appId,
  }) async {
    _checkDisposed();
    final normalizedUserId = userId.trim();
    final normalizedAccessToken = accessToken.trim();
    if (normalizedUserId.isEmpty) {
      throw InvalidInputError('userId must not be empty');
    }
    if (normalizedAccessToken.isEmpty) {
      throw InvalidInputError('accessToken must not be empty');
    }
    _requireNativeClient('configureProtocolRuntimeWithStorage');

    return _afterNativeInitialization(() {
      final userIdPtr = normalizedUserId.toNativeUtf8();
      final accessTokenPtr = normalizedAccessToken.toNativeUtf8();
      final serverUrlPtr = serverUrl?.toNativeUtf8();
      final storagePathPtr = storagePath?.toNativeUtf8();
      try {
        final backend = preferredStorageBackend ?? this.preferredStorageBackend;
        final result = appId != null && appId > 0
            ? _bindingsInstance
                .mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage_and_app_id(
                _nativePtr!,
                userIdPtr.cast(),
                accessTokenPtr.cast(),
                serverUrlPtr?.cast() ?? ffi.nullptr,
                backend.ffiValue,
                storagePathPtr?.cast() ?? ffi.nullptr,
                appId,
              )
            : _bindingsInstance
                .mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage(
                _nativePtr!,
                userIdPtr.cast(),
                accessTokenPtr.cast(),
                serverUrlPtr?.cast() ?? ffi.nullptr,
                backend.ffiValue,
                storagePathPtr?.cast() ?? ffi.nullptr,
              );
        _checkError(result);
        authManager.markProtocolRuntimeAuthenticated(normalizedAccessToken);
        _setConnectionState(ConnectionState.connected);
      } finally {
        malloc.free(userIdPtr);
        malloc.free(accessTokenPtr);
        if (serverUrlPtr != null) {
          malloc.free(serverUrlPtr);
        }
        if (storagePathPtr != null) {
          malloc.free(storagePathPtr);
        }
      }
    });
  }

  /// Returns the native updates storage backend name.
  Future<String> getUpdatesStorageBackendName() =>
      _afterNativeInitialization(() async {
        _requireNativeClient('getUpdatesStorageBackendName');
        return await _nativeStringRequest(
              _bindingsInstance
                  .mp_sdk_ffi_messaging_client_get_updates_storage_backend_name_async,
            ) ??
            '';
      });

  /// Reads the native hole-aware history metrics.
  Future<HoleMetricsSnapshot> getHoleMetricsSnapshot() =>
      _afterNativeInitialization(() async {
        if (!_hasNativeClient) return const HoleMetricsSnapshot.zero();
        final value = await _nativeStringRequest(
          _bindingsInstance
              .mp_sdk_ffi_messaging_client_get_hole_metrics_snapshot_json_async,
        );
        final decoded = jsonDecode(value ?? '{}');
        return decoded is Map<String, dynamic>
            ? HoleMetricsSnapshot.fromJson(decoded)
            : const HoleMetricsSnapshot.zero();
      });

  /// Reads the native E2EE and QTS synchronization metrics.
  Future<E2eeMetricsSnapshot> getE2eeMetricsSnapshot() =>
      _afterNativeInitialization(() async {
        if (!_hasNativeClient) return const E2eeMetricsSnapshot.zero();
        final value = await _nativeStringRequest(
          _bindingsInstance
              .mp_sdk_ffi_messaging_client_get_e2ee_metrics_snapshot_json_async,
        );
        final decoded = jsonDecode(value ?? '{}');
        return decoded is Map<String, dynamic>
            ? E2eeMetricsSnapshot.fromJson(decoded)
            : const E2eeMetricsSnapshot.zero();
      });

  /// Submits an operation after the native handle is available.
  Future<String?> _nativeStringRequest(
    int Function(ffi.Pointer<bindings.MessagingClient>,
            bindings.StringResultCallbackPointer)
        submit,
  ) =>
      awaitNativeString(
        _bindingsInstance,
        (callback) => submit(_nativePtr!, callback),
        _checkError,
      );

  /// Send a message
  ///
  /// Sends a message to the specified recipient with proper error handling.
  ///
  /// [content] - The message content
  /// [recipient] - The recipient identifier
  Future<void> sendMessage(String content, String recipient) async {
    _checkDisposed();

    // Check authentication
    if (!await authManager.isAuthenticated()) {
      throw AuthenticationError('Not authenticated');
    }

    // Check connection state
    if (_connectionState != ConnectionState.connected) {
      throw NetworkError('Not connected');
    }

    final sender = await authManager.getCurrentUser() ?? 'unknown';

    return _afterNativeInitialization(() {
      if (!_hasNativeClient) {
        final message = Message.withDateTime(
          id: _generateMessageId(),
          content: content,
          sender: sender,
          recipient: recipient,
          timestamp: DateTime.now(),
        );
        _addMessageToHistory(message);
        _notifyMessageListeners(message);
        return;
      }
      final contentPtr = content.toNativeUtf8();
      final recipientPtr = recipient.toNativeUtf8();

      try {
        final result =
            _bindingsInstance.mp_sdk_ffi_messaging_client_send_message(
          _nativePtr!,
          contentPtr.cast(),
          recipientPtr.cast(),
        );

        _checkError(result);

        // Create message for local history
        final message = Message.withDateTime(
          id: _generateMessageId(),
          content: content,
          sender: sender,
          recipient: recipient,
          timestamp: DateTime.now(),
        );

        // Add to history and notify listeners
        _addMessageToHistory(message);
        _notifyMessageListeners(message);
      } finally {
        malloc.free(contentPtr);
        malloc.free(recipientPtr);
      }
    });
  }

  /// Report channel spam and wait for the backend response.
  Future<void> reportChannelSpam({
    required int channelId,
    required int channelAccessHash,
    required int targetUserId,
    required List<int> messageIds,
  }) async {
    _checkDisposed();
    if (channelId <= 0 ||
        channelAccessHash == 0 ||
        targetUserId <= 0 ||
        messageIds.isEmpty ||
        messageIds.any((id) => id <= 0)) {
      throw InvalidInputError('invalid channel spam report parameters');
    }
    _requireNativeClient('reportChannelSpam');
    await _afterNativeInitialization(() {
      final ids = calloc<ffi.Int64>(messageIds.length);
      try {
        ids.asTypedList(messageIds.length).setAll(0, messageIds);
        _checkError(_bindingsInstance
            .mp_sdk_ffi_messaging_client_report_channel_spam(
          _nativePtr!,
          channelId,
          channelAccessHash,
          targetUserId,
          ids,
          messageIds.length,
        ));
      } finally {
        calloc.free(ids);
      }
    });
  }

  /// Report an anti-spam false positive and wait for the backend response.
  Future<void> reportChannelAntiSpamFalsePositive({
    required int channelId,
    required int channelAccessHash,
    required int messageId,
  }) async {
    _checkDisposed();
    if (channelId <= 0 || channelAccessHash == 0 || messageId <= 0) {
      throw InvalidInputError('invalid anti-spam false-positive parameters');
    }
    _requireNativeClient('reportChannelAntiSpamFalsePositive');
    await _afterNativeInitialization(() {
      _checkError(_bindingsInstance
          .mp_sdk_ffi_messaging_client_report_channel_antispam_false_positive(
        _nativePtr!,
        channelId,
        channelAccessHash,
        messageId,
      ));
    });
  }

  /// Invoke `account.setAuthorizationTTL` with its protobuf request payload.
  ///
  /// The response is protobuf-encoded `AccountSetAuthorizationTtlResponse`.
  Future<Uint8List> accountSetAuthorizationTtlRaw(Uint8List request) async {
    _checkDisposed();
    _requireNativeClient('accountSetAuthorizationTtlRaw');
    return _afterNativeInitialization(() {
      final requestPtr =
          request.isEmpty ? ffi.nullptr : calloc<ffi.Uint8>(request.length);
      final resultPtr = calloc<ffi.Pointer<ffi.Uint8>>();
      final resultLen = calloc<ffi.Size>();
      try {
        if (request.isNotEmpty) {
          requestPtr.asTypedList(request.length).setAll(0, request);
        }
        _checkError(_bindingsInstance
            .mp_sdk_ffi_messaging_client_account_set_authorization_ttl_raw(
          _nativePtr!,
          requestPtr,
          request.length,
          resultPtr,
          resultLen,
        ));
        if (resultPtr.value == ffi.nullptr) {
          return Uint8List(0);
        }
        return Uint8List.fromList(resultPtr.value.asTypedList(resultLen.value));
      } finally {
        if (resultPtr.value != ffi.nullptr) {
          _bindingsInstance.mp_sdk_ffi_free_bytes(resultPtr.value);
        }
        if (requestPtr != ffi.nullptr) {
          calloc.free(requestPtr);
        }
        calloc.free(resultPtr);
        calloc.free(resultLen);
      }
    });
  }

  /// Invoke `initConnection` with its protobuf request payload.
  ///
  /// The response is protobuf-encoded `InitConnectionResponse`.
  Future<Uint8List> initConnectionRaw(Uint8List request) async {
    _checkDisposed();
    _requireNativeClient('initConnectionRaw');
    return _afterNativeInitialization(() {
      final requestPtr =
          request.isEmpty ? ffi.nullptr : calloc<ffi.Uint8>(request.length);
      final resultPtr = calloc<ffi.Pointer<ffi.Uint8>>();
      final resultLen = calloc<ffi.Size>();
      try {
        if (request.isNotEmpty) {
          requestPtr.asTypedList(request.length).setAll(0, request);
        }
        _checkError(_bindingsInstance
            .mp_sdk_ffi_messaging_client_init_connection_raw(
          _nativePtr!,
          requestPtr,
          request.length,
          resultPtr,
          resultLen,
        ));
        if (resultPtr.value == ffi.nullptr) {
          return Uint8List(0);
        }
        return Uint8List.fromList(resultPtr.value.asTypedList(resultLen.value));
      } finally {
        if (resultPtr.value != ffi.nullptr) {
          _bindingsInstance.mp_sdk_ffi_free_bytes(resultPtr.value);
        }
        if (requestPtr != ffi.nullptr) {
          calloc.free(requestPtr);
        }
        calloc.free(resultPtr);
        calloc.free(resultLen);
      }
    });
  }

  /// Invoke `messages.getDhConfig` with its protobuf request payload.
  ///
  /// The response is protobuf-encoded `MessagesGetDhConfigResponse`.
  Future<Uint8List> messagesGetDhConfigRaw(Uint8List request) async {
    _checkDisposed();
    _requireNativeClient('messagesGetDhConfigRaw');
    return _afterNativeInitialization(() {
      final requestPtr =
          request.isEmpty ? ffi.nullptr : calloc<ffi.Uint8>(request.length);
      final resultPtr = calloc<ffi.Pointer<ffi.Uint8>>();
      final resultLen = calloc<ffi.Size>();
      try {
        if (request.isNotEmpty) {
          requestPtr.asTypedList(request.length).setAll(0, request);
        }
        _checkError(_bindingsInstance
            .mp_sdk_ffi_messaging_client_messages_get_dh_config_raw(
          _nativePtr!,
          requestPtr,
          request.length,
          resultPtr,
          resultLen,
        ));
        if (resultPtr.value == ffi.nullptr) {
          return Uint8List(0);
        }
        return Uint8List.fromList(resultPtr.value.asTypedList(resultLen.value));
      } finally {
        if (resultPtr.value != ffi.nullptr) {
          _bindingsInstance.mp_sdk_ffi_free_bytes(resultPtr.value);
        }
        if (requestPtr != ffi.nullptr) {
          calloc.free(requestPtr);
        }
        calloc.free(resultPtr);
        calloc.free(resultLen);
      }
    });
  }

  /// Get message history
  ///
  /// Returns the most recent messages up to the specified limit.
  ///
  /// [limit] - Maximum number of messages to return
  Future<List<Message>> getMessageHistory({int limit = 50}) async {
    _checkDisposed();

    if (limit <= 0) {
      return const [];
    }

    return _afterNativeInitialization(() {
      if (!_hasNativeClient) {
        return List<Message>.unmodifiable(
          _messageHistory.length <= limit
              ? _messageHistory
              : _messageHistory.sublist(_messageHistory.length - limit),
        );
      }
      final resultPtr = calloc<ffi.Pointer<ffi.Char>>();
      try {
        final result = _bindingsInstance
            .mp_sdk_ffi_messaging_client_get_message_history_json(
          _nativePtr!,
          limit,
          resultPtr,
        );
        _checkError(result);
        return _decodeNativeHistoryJson(resultPtr.value);
      } finally {
        calloc.free(resultPtr);
      }
    });
  }

  /// Get private user message history through the native hole-aware history API.
  ///
  /// Unlike [getMessageHistory], this method always passes a concrete user
  /// conversation scope to native code. When the native protocol runtime is
  /// configured, FFI routes this call through the core SDK hole-aware history
  /// path, so local message holes are fetched, persisted, and closed by core.
  Future<List<Message>> getUserMessageHistory({
    required String userId,
    int limit = 50,
    String? cursor,
  }) {
    final normalizedUserId = userId.trim();
    if (normalizedUserId.isEmpty) {
      throw InvalidInputError('userId must not be empty');
    }
    return getMessageHistoryWithCursor(
      limit: limit,
      cursor: cursor,
      conversationId: normalizedUserId,
    );
  }

  /// Get message history using the native cursor API.
  ///
  /// [cursor] uses the native `v1:{offset}` cursor format. [conversationId]
  /// can be a user ID, peer ID, or canonical conversation ID understood by the
  /// native SDK history merger.
  Future<List<Message>> getMessageHistoryWithCursor({
    required int limit,
    String? cursor,
    String? conversationId,
  }) async {
    _checkDisposed();

    if (limit <= 0) {
      return const [];
    }
    if (_initialization != null && !_hasNativeClient) await ready;
    if (!_hasNativeClient) {
      return getMessageHistory(limit: limit);
    }

    return _afterNativeInitialization(() {
      final cursorPtr = cursor?.toNativeUtf8();
      final conversationPtr = conversationId?.toNativeUtf8();
      final resultPtr = calloc<ffi.Pointer<ffi.Char>>();
      try {
        final result = _bindingsInstance
            .mp_sdk_ffi_messaging_client_get_message_history_with_cursor_json(
          _nativePtr!,
          limit,
          cursorPtr?.cast() ?? ffi.nullptr,
          conversationPtr?.cast() ?? ffi.nullptr,
          resultPtr,
        );
        _checkError(result);
        return _decodeNativeHistoryJson(resultPtr.value);
      } finally {
        if (cursorPtr != null) {
          malloc.free(cursorPtr);
        }
        if (conversationPtr != null) {
          malloc.free(conversationPtr);
        }
        calloc.free(resultPtr);
      }
    });
  }

  /// Get a page of local dialog summaries from the Core SDK storage layer.
  Future<SdkDialogPage> getLocalDialogsPage({
    int folderId = 0,
    int limit = 50,
    int offset = 0,
  }) async {
    _checkDisposed();

    if (folderId < 0) {
      throw InvalidInputError('folderId must be non-negative');
    }
    if (limit <= 0) {
      throw InvalidInputError('limit must be greater than zero');
    }
    if (offset < 0) {
      throw InvalidInputError('offset must be non-negative');
    }
    _requireNativeClient('getLocalDialogsPage');

    return _afterNativeInitialization(() {
      final resultPtr = calloc<ffi.Pointer<ffi.Char>>();
      try {
        final result = _bindingsInstance
            .mp_sdk_ffi_messaging_client_get_dialogs_page_json(
          _nativePtr!,
          folderId,
          limit,
          offset,
          resultPtr,
        );
        _checkError(result);
        final decoded = _decodeNativeJsonObject(resultPtr.value);
        return SdkDialogPage.fromJson(decoded);
      } finally {
        calloc.free(resultPtr);
      }
    });
  }

  /// Get one local dialog by numeric peer coordinates.
  Future<SdkDialogSummary?> getLocalDialog({
    required int peerType,
    required int peerId,
  }) async {
    _checkDisposed();

    if (peerType <= 0) {
      throw InvalidInputError('peerType must be positive');
    }
    if (peerId <= 0) {
      throw InvalidInputError('peerId must be positive');
    }
    _requireNativeClient('getLocalDialog');

    return _afterNativeInitialization(() {
      final resultPtr = calloc<ffi.Pointer<ffi.Char>>();
      try {
        final result =
            _bindingsInstance.mp_sdk_ffi_messaging_client_get_dialog_json(
          _nativePtr!,
          peerType,
          peerId,
          resultPtr,
        );
        _checkError(result);
        final decoded = _decodeNativeNullableJson(resultPtr.value);
        return decoded == null ? null : SdkDialogSummary.fromJson(decoded);
      } finally {
        calloc.free(resultPtr);
      }
    });
  }

  /// Get one local dialog by canonical `app_id:peer_type:peer_id` key.
  Future<SdkDialogSummary?> getLocalDialogById(SdkDialogId dialogId) async {
    _checkDisposed();

    if (dialogId.key.trim().isEmpty) {
      throw InvalidInputError('dialogId key must not be empty');
    }
    _requireNativeClient('getLocalDialogById');

    return _afterNativeInitialization(() {
      final dialogIdPtr = dialogId.key.toNativeUtf8();
      final resultPtr = calloc<ffi.Pointer<ffi.Char>>();
      try {
        final result = _bindingsInstance
            .mp_sdk_ffi_messaging_client_get_dialog_by_id_json(
          _nativePtr!,
          dialogIdPtr.cast(),
          resultPtr,
        );
        _checkError(result);
        final decoded = _decodeNativeNullableJson(resultPtr.value);
        return decoded == null ? null : SdkDialogSummary.fromJson(decoded);
      } finally {
        malloc.free(dialogIdPtr);
        calloc.free(resultPtr);
      }
    });
  }

  /// Mark a dialog as read through the native protocol runtime.
  Future<void> markAsRead({
    required int peerType,
    required int peerId,
    required int maxMessageId,
  }) async {
    _checkDisposed();

    if (peerType <= 0) {
      throw InvalidInputError('peerType must be positive');
    }
    if (peerId <= 0) {
      throw InvalidInputError('peerId must be positive');
    }
    if (maxMessageId <= 0) {
      throw InvalidInputError('maxMessageId must be positive');
    }
    _requireNativeClient('markAsRead');

    return _afterNativeInitialization(() {
      final result =
          _bindingsInstance.mp_sdk_ffi_messaging_client_mark_as_read(
        _nativePtr!,
        peerType,
        peerId,
        maxMessageId,
      );
      _checkError(result);
    });
  }

  /// Delete messages through the native protocol runtime.
  Future<String> deleteMessages({
    required int peerType,
    required int peerId,
    required List<int> messageIds,
    bool revoke = false,
  }) async {
    _checkDisposed();

    if (peerType <= 0) {
      throw InvalidInputError('peerType must be positive');
    }
    if (peerId <= 0) {
      throw InvalidInputError('peerId must be positive');
    }
    if (messageIds.isEmpty || messageIds.any((id) => id <= 0)) {
      throw InvalidInputError('messageIds must be non-empty and positive');
    }
    _requireNativeClient('deleteMessages');

    return _afterNativeInitialization(() {
      final idsPtr = malloc<ffi.Int64>(messageIds.length);
      final resultPtr = calloc<ffi.Pointer<ffi.Char>>();
      try {
        final ids = idsPtr.asTypedList(messageIds.length);
        for (var i = 0; i < messageIds.length; i++) {
          ids[i] = messageIds[i];
        }
        final result =
            _bindingsInstance.mp_sdk_ffi_messaging_client_delete_messages(
          _nativePtr!,
          peerType,
          peerId,
          idsPtr,
          messageIds.length,
          revoke,
          resultPtr,
        );
        _checkError(result);
        return _readNativeString(resultPtr.value);
      } finally {
        malloc.free(idsPtr);
        calloc.free(resultPtr);
      }
    });
  }

  /// Send a Feed media message to a channel.
  ///
  /// This is a limited product facade backed by the native Dart C ABI. It only
  /// covers channel-oriented Feed media publishing; Feed review, comments, and
  /// interaction management remain backend/product-facade follow-up work.
  Future<String> sendFeedMediaToChannel({
    required int channelId,
    required int channelAccessHash,
    required String feedId,
    required int contentKind,
    String? title,
    String? summary,
    String? caption,
    Uint8List? payload,
    int? sourceChannelId,
    int? sourceMessageId,
  }) async {
    _checkDisposed();

    if (channelId <= 0) {
      throw InvalidInputError('channelId must be positive');
    }
    if (channelAccessHash == 0) {
      throw InvalidInputError('channelAccessHash must be non-zero');
    }
    if (feedId.trim().isEmpty) {
      throw InvalidInputError('feedId must not be empty');
    }
    if ((sourceChannelId == null) != (sourceMessageId == null)) {
      throw InvalidInputError(
          'sourceChannelId and sourceMessageId must be provided together');
    }

    return _afterNativeInitialization(() {
      if (!_hasNativeClient) {
        return 'feed_${DateTime.now().millisecondsSinceEpoch}';
      }
      final feedIdPtr = feedId.trim().toNativeUtf8();
      final titlePtr = title?.toNativeUtf8();
      final summaryPtr = summary?.toNativeUtf8();
      final captionPtr = caption?.toNativeUtf8();
      final payloadPtr =
          payload == null ? ffi.nullptr : malloc<ffi.Uint8>(payload.length);
      final resultPtr = calloc<ffi.Pointer<ffi.Char>>();
      try {
        if (payload != null) {
          payloadPtr.asTypedList(payload.length).setAll(0, payload);
        }
        final result = _bindingsInstance
            .mp_sdk_ffi_messaging_client_send_feed_media_to_channel(
          _nativePtr!,
          channelId,
          channelAccessHash,
          feedIdPtr.cast(),
          contentKind,
          titlePtr?.cast() ?? ffi.nullptr,
          summaryPtr?.cast() ?? ffi.nullptr,
          captionPtr?.cast() ?? ffi.nullptr,
          payloadPtr,
          payload?.length ?? 0,
          sourceChannelId ?? 0,
          sourceMessageId ?? 0,
          resultPtr,
        );
        _checkError(result);
        return _readNativeString(resultPtr.value);
      } finally {
        malloc.free(feedIdPtr);
        if (titlePtr != null) {
          malloc.free(titlePtr);
        }
        if (summaryPtr != null) {
          malloc.free(summaryPtr);
        }
        if (captionPtr != null) {
          malloc.free(captionPtr);
        }
        if (payloadPtr != ffi.nullptr) {
          malloc.free(payloadPtr);
        }
        calloc.free(resultPtr);
      }
    });
  }

  /// Connect to the messaging service
  ///
  /// Establishes a connection to the messaging service with proper
  /// authentication and error handling.
  Future<void> connect() async {
    _checkDisposed();

    // Check authentication
    if (!await authManager.isAuthenticated()) {
      throw AuthenticationError('Not authenticated');
    }

    _setConnectionState(ConnectionState.connecting);

    return _afterNativeInitialization(() {
      if (!_hasNativeClient) {
        _setConnectionState(ConnectionState.connected);
        return;
      }
      final result = _bindingsInstance
          .mp_sdk_ffi_messaging_client_connect(_nativePtr!);
      _checkError(result);

      // Connection successful
      _setConnectionState(ConnectionState.connected);
    });
  }

  /// Disconnect from the messaging service
  ///
  /// Cleanly disconnects from the messaging service.
  Future<void> disconnect() async {
    _checkDisposed();

    return _afterNativeInitialization(() {
      if (_hasNativeClient) {
        _bindingsInstance
            .mp_sdk_ffi_messaging_client_disconnect(_nativePtr!);
      }
      _setConnectionState(ConnectionState.disconnected);
    });
  }

  /// Trigger one native `updates.getDifference` sync cycle.
  ///
  /// This is a diagnostic and recovery hook for app-level reconnect flows.
  Future<void> triggerUpdatesSyncOnce() {
    _checkDisposed();
    _requireNativeClient('triggerUpdatesSyncOnce');

    return _afterNativeInitialization(() {
      final result = _bindingsInstance
          .mp_sdk_ffi_messaging_client_trigger_updates_sync_once(
        _nativePtr!,
      );
      _checkError(result);
    });
  }

  /// Get current connection state
  ///
  /// Returns the current connection state.
  Future<ConnectionState> getConnectionState() async {
    _checkDisposed();
    return _connectionState;
  }

  /// Clear message history
  ///
  /// Removes all messages from the local history cache.
  void clearMessageHistory() {
    _messageHistory.clear();
  }

  /// Get message count
  ///
  /// Returns the number of messages in the local history cache.
  int getMessageCount() {
    return _messageHistory.length;
  }

  /// Simulate receiving a message (for testing)
  ///
  /// This method is used for testing and development purposes.
  void simulateReceiveMessage(Message message) {
    _addMessageToHistory(message);
    _notifyMessageListeners(message);
  }

  /// Add message to history with size limit
  void _addMessageToHistory(Message message) {
    _messageHistory.add(message);

    // Maintain history size limit (1000 messages)
    while (_messageHistory.length > 1000) {
      _messageHistory.removeAt(0);
    }
  }

  /// Set connection state and notify listeners
  void _setConnectionState(ConnectionState state) {
    _connectionState = state;
    _connectionStateListener?.call(state);
    _connectionStateStreamController.add(state);
  }

  /// Notify message listeners
  void _notifyMessageListeners(Message message) {
    _messageListener?.call(message);
    _messageStreamController.add(message);
  }

  void _handleNativeUpdate(
    SdkUpdateListener listener,
    ffi.Pointer<ffi.Char> kindPtr,
    ffi.Pointer<ffi.Char> payloadJsonPtr,
  ) {
    final kind =
        kindPtr == ffi.nullptr ? '' : kindPtr.cast<Utf8>().toDartString();
    final payloadJson = payloadJsonPtr == ffi.nullptr
        ? ''
        : payloadJsonPtr.cast<Utf8>().toDartString();
    if (kindPtr != ffi.nullptr) {
      _bindingsInstance.mp_sdk_ffi_free_string(kindPtr);
    }
    if (payloadJsonPtr != ffi.nullptr) {
      _bindingsInstance.mp_sdk_ffi_free_string(payloadJsonPtr);
    }

    final event = SdkUpdateEvent(kind: kind, payloadJson: payloadJson);
    if (_disposed) return;
    listener(event);
    if (!_updatesController.isClosed) {
      _updatesController.add(event);
    }
  }

  /// Generate a unique message ID
  String _generateMessageId() {
    return '${DateTime.now().millisecondsSinceEpoch}_${_messageHistory.length}';
  }

  List<Message> _decodeNativeHistoryJson(ffi.Pointer<ffi.Char> historyJsonPtr) {
    if (historyJsonPtr == ffi.nullptr) {
      return const [];
    }

    try {
      final decoded = jsonDecode(historyJsonPtr.cast<Utf8>().toDartString());
      if (decoded is! List) {
        throw InternalError('Native message history response was not a list');
      }
      return decoded
          .whereType<Map>()
          .map((entry) => Message.fromJson(Map<String, dynamic>.from(entry)))
          .toList(growable: false);
    } finally {
      _bindingsInstance.mp_sdk_ffi_free_string(historyJsonPtr);
    }
  }

  Map<String, dynamic> _decodeNativeJsonObject(ffi.Pointer<ffi.Char> jsonPtr) {
    final decoded = _decodeNativeNullableJson(jsonPtr);
    if (decoded == null) {
      throw InternalError('Native JSON response was null');
    }
    return decoded;
  }

  Map<String, dynamic>? _decodeNativeNullableJson(
      ffi.Pointer<ffi.Char> jsonPtr) {
    if (jsonPtr == ffi.nullptr) {
      return null;
    }

    try {
      final decoded = jsonDecode(jsonPtr.cast<Utf8>().toDartString());
      if (decoded == null) {
        return null;
      }
      if (decoded is! Map) {
        throw InternalError('Native JSON response was not an object');
      }
      return Map<String, dynamic>.from(decoded);
    } finally {
      _bindingsInstance.mp_sdk_ffi_free_string(jsonPtr);
    }
  }

  String _readNativeString(ffi.Pointer<ffi.Char> valuePtr) {
    if (valuePtr == ffi.nullptr) {
      throw InternalError('Native string response was null');
    }
    try {
      return valuePtr.cast<Utf8>().toDartString();
    } finally {
      _bindingsInstance.mp_sdk_ffi_free_string(valuePtr);
    }
  }

  /// Waits for native initialization when required before running the operation.
  Future<T> _afterNativeInitialization<T>(FutureOr<T> Function() operation) async {
    _checkDisposed();
    if (_initialization != null && !_hasNativeClient) await ready;
    _checkDisposed();
    return operation();
  }

  /// Rejects new calls and waits for native listener and handle release.
  Future<void> dispose() {
    _disposed = true;
    return _disposal ??= _listenerTail.then((_) => _finishDisposal());
  }

  /// Releases resources after outstanding listener changes have settled.
  Future<void> _finishDisposal() async {
    final startup = _initialization;
    if (_nativePtr == null && startup != null) {
      await startup.then<void>((_) {}, onError: (Object _, StackTrace __) {});
    }
    final ptr = _nativePtr;
    try {
      if (ptr != null) await _replaceUpdateListener(ptr, null);
    } finally {
      if (ptr != null) {
        _bindingsInstance.mp_sdk_ffi_messaging_client_free(ptr);
        _nativePtr = null;
      }
      _updateCallback?.close();
      _updateCallback = null;
      unawaited(_messageStreamController.close());
      unawaited(_connectionStateStreamController.close());
      unawaited(_updatesController.close());
    }
  }
}
