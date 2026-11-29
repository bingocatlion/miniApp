/// Main SDK client implementation
library mp_sdk.sdk_client;

import 'dart:convert';
import 'dart:async';
import 'dart:ffi';
import 'dart:io';
import 'dart:typed_data';
import 'package:ffi/ffi.dart';
import 'package:path/path.dart' as path;

import 'bindings.dart' as bindings;
import 'types.dart';
import 'error.dart';
import 'auth.dart' as auth;
import 'file.dart' as file;
import 'library_loader.dart';
import 'messaging.dart' as messaging;
import 'messaging.dart' show E2eeMetricsSnapshot;
import 'native_async.dart';
import 'product_facade.dart';
import 'updates.dart';
export 'updates.dart';

/// Storage backend used by the native private E2EE runtime.
enum E2eePrivateStoreBackend {
  memory,
  sqlite,
  redb,
}

/// Summary returned by one P2P mailbox pull, local persist, and ack-delete run.
class P2pMailboxSyncSummary {
  final int pulledCount;
  final int ackedCount;
  final List<String> deletedItemIds;
  final List<String> missingItemIds;

  const P2pMailboxSyncSummary({
    required this.pulledCount,
    required this.ackedCount,
    required this.deletedItemIds,
    required this.missingItemIds,
  });

  factory P2pMailboxSyncSummary.fromJson(Map<String, dynamic> json) {
    return P2pMailboxSyncSummary(
      pulledCount: json['pulled_count'] as int? ?? 0,
      ackedCount: json['acked_count'] as int? ?? 0,
      deletedItemIds: _stringList(json['deleted_item_ids']),
      missingItemIds: _stringList(json['missing_item_ids']),
    );
  }

  Map<String, dynamic> toJson() => {
        'pulled_count': pulledCount,
        'acked_count': ackedCount,
        'deleted_item_ids': deletedItemIds,
        'missing_item_ids': missingItemIds,
      };

  static List<String> _stringList(Object? value) {
    if (value is List) {
      return value.map((item) => item.toString()).toList(growable: false);
    }
    return const <String>[];
  }
}

/// Main SDK client class
class SdkClient {
  static DynamicLibrary? _library;
  static bindings.MpSdkBindings? _bindings;
  static const String _libraryPathEnvKey = 'MP_SDK_FFI_LIB_PATH';
  static const String _libraryPathDefine =
      String.fromEnvironment(_libraryPathEnvKey);

  final SdkConfig _config;
  auth.AuthManager? _authManager;
  file.FileClient? _fileClient;
  file.FileManager? _fileManager;
  messaging.MessagingClient? _messagingClient;
  Pointer<bindings.SdkClient>? _nativePtr;
  NativeCallable<bindings.DartUpdateCallbackNative>? _updateCallback;
  final StreamController<SdkUpdateEvent> _updatesController =
      StreamController<SdkUpdateEvent>.broadcast();

  bool _initialized = false;
  bool _disposed = false;
  Future<void> _operationTail = Future<void>.value();
  Future<void>? _shutdown;

  /// Return the native SDK version when the FFI library is available.
  static String? getVersion() =>
      _lookupNativeCString('mp_sdk_ffi_version') ??
      LibraryLoader.fallbackSdkVersion;

  /// Return the native SDK git SHA when the FFI library is available.
  static String? getGitSha() =>
      _lookupNativeCString('mp_sdk_ffi_git_sha') ?? 'unknown';

  /// Record SDK P2P call signals as native media-engine commands.
  static String recordP2pCallMediaCommandsJson(String inputJson) {
    _loadLibrary();
    final inputPtr = inputJson.toNativeUtf8();
    final resultPtr = malloc<Pointer<Char>>();
    try {
      resultPtr.value = nullptr;
      final errorCode =
          _bindings!.mp_sdk_ffi_record_p2p_call_media_commands_json(
        inputPtr.cast(),
        resultPtr,
      );
      _checkStaticError(errorCode, 'record P2P call media commands');
      if (resultPtr.value == nullptr) {
        return '';
      }
      return resultPtr.value.cast<Utf8>().toDartString();
    } finally {
      if (resultPtr.value != nullptr) {
        _bindings!.mp_sdk_ffi_free_string(resultPtr.value);
      }
      malloc.free(inputPtr);
      malloc.free(resultPtr);
    }
  }

  /// Create a new SDK client with the given configuration
  SdkClient(this._config);

  /// SDK configuration used by this client.
  SdkConfig get config => _config;

  /// Initializes the SDK and awaits its native resources.
  Future<void> initialize() => _runSdkOperation(() async {
        if (_initialized) return;
        if (!LibraryLoader.hasExplicitLibraryPath) {
          throw ConfigurationError(
            'Native SDK library path is not configured. Set '
            'MP_SDK_FFI_LIB_PATH before initializing SdkClient.',
          );
        }
        _ensureNativeClient();
        await _nativeStringRequest(
          _bindingsInstance.mp_sdk_ffi_client_initialize_async,
          'initialize SDK client',
        );
        _initialized = true;
      });

  /// Get the authentication manager
  auth.AuthManager get authManager {
    _checkReady();
    return _authManager ??= auth.AuthManager(_config.apiEndpoint);
  }

  /// Get the file manager
  file.FileManager get fileManager {
    _checkReady();
    return _fileManager ??= file.FileManager(fileClient);
  }

  /// Get the messaging client
  messaging.MessagingClient get messagingClient {
    _checkReady();
    return _messagingClient ??= messaging.MessagingClient(
      _config.apiEndpoint,
      authManager,
      preferredStorageBackend: _config.preferredStorageBackend,
      storagePath: _config.storagePath,
    );
  }

  file.FileClient get fileClient {
    _checkReady();
    return _fileClient ??= file.FileClient(
      _config.apiEndpoint,
      authManager,
      appId: _config.appId > 0 ? _config.appId : null,
    );
  }

  /// Product-level facade for App integration entrypoints.
  ProductSdkFacade get product {
    _checkReady();
    return ProductSdkFacade.attach(this);
  }

  /// Check if the SDK is ready
  bool get isReady =>
      _initialized &&
      !_disposed &&
      _nativePtr != null &&
      _nativePtr != nullptr &&
      _bindingsInstance.mp_sdk_ffi_client_is_ready(nativePtr);

  /// Check if the SDK has been disposed.
  bool get isDisposed => _disposed;

  /// Stops accepting SDK operations and then releases native resources.
  Future<void> shutdown() {
    _disposed = true;
    return _shutdown ??= _queueOperation(_finishShutdown);
  }

  /// Completes teardown after previously accepted operations finish.
  Future<void> _finishShutdown() async {
    final ptr = _nativePtr;
    try {
      if (_initialized) {
        await _messagingClient?.dispose();
        _fileManager?.dispose();
        _fileClient?.dispose();
        _authManager?.dispose();
        await _nativeStringRequest(
          _bindingsInstance.mp_sdk_ffi_client_shutdown_async,
          'shut down SDK client',
        );
      }
    } finally {
      if (ptr != null) {
        _bindingsInstance.mp_sdk_ffi_client_free(ptr);
        _nativePtr = null;
      }
      _updateCallback?.close();
      _updateCallback = null;
      _initialized = false;
      unawaited(_updatesController.close());
    }
  }

  /// Requests shutdown for callers using the synchronous dispose pattern.
  void dispose() {
    unawaited(shutdown().then<void>((_) {}, onError: (Object _, StackTrace __) {}));
  }

  /// Waits for the host background transition to complete.
  Future<void> onAppBackground() => _runSdkOperation(() async {
        _checkInitialized();
        await _nativeStringRequest(
          _bindingsInstance.mp_sdk_ffi_client_on_app_background_async,
          'move SDK client to background',
        );
      });

  /// Waits for the host foreground transition to complete.
  Future<void> onAppForeground() => _runSdkOperation(() async {
        _checkInitialized();
        await _nativeStringRequest(
          _bindingsInstance.mp_sdk_ffi_client_on_app_foreground_async,
          'move SDK client to foreground',
        );
      });

  /// Reads the current native lifecycle state, including automatic transitions.
  Future<String> get lifecycleState => _runSdkOperation(() async {
        _checkInitialized();
        final state = await _nativeStringRequest(
          _bindingsInstance.mp_sdk_ffi_client_get_lifecycle_state_async,
          'read SDK lifecycle state',
        );
        if (state == null) {
          throw InternalError('Failed to read SDK lifecycle state');
        }
        return state;
      });

  /// Rejects new SDK operations when shutdown has been requested.
  Future<T> _runSdkOperation<T>(Future<T> Function() operation) async {
    if (_disposed) {
      throw StateError('SDK client has been disposed');
    }
    return _queueOperation(operation);
  }

  /// Preserves submission order for stateful commands and reads.
  Future<T> _queueOperation<T>(Future<T> Function() operation) {
    final result = _operationTail.then((_) => operation());
    _operationTail =
        result.then<void>((_) {}, onError: (Object _, StackTrace __) {});
    return result;
  }

  /// Submits a string or status request to the native SDK executor.
  Future<String?> _nativeStringRequest(
    int Function(Pointer<bindings.SdkClient>, bindings.StringResultCallbackPointer)
        submit,
    String operation,
  ) =>
      awaitNativeString(
        _bindingsInstance,
        (callback) => submit(nativePtr, callback),
        (code, detail) => _checkError(code, operation, detail),
      );

  /// Store a snapshot of an application-scoped binary value.
  Future<void> kvSet(String key, Uint8List value) {
    final snapshot = Uint8List.fromList(value);
    return _runSdkOperation(() async {
      _checkInitialized();
      await _nativeStringRequest((client, callback) {
        final data = snapshot.isEmpty ? nullptr : malloc<Uint8>(snapshot.length);
        try {
          if (data != nullptr) {
            data.asTypedList(snapshot.length).setAll(0, snapshot);
          }
          return _submitKvKey(
            key,
            (keyPtr) => _bindingsInstance.mp_sdk_ffi_client_kv_set_async(
              client, keyPtr, data, snapshot.length, callback,
            ),
          );
        } finally {
          if (data != nullptr) malloc.free(data);
        }
      }, 'set SDK KV value');
    });
  }

  /// Read an application-scoped value into Dart-owned memory.
  Future<Uint8List?> kvGet(String key) => _runSdkOperation(() {
        _checkInitialized();
        return awaitNativeBytes(
          _bindingsInstance,
          (callback) => _submitKvKey(
            key,
            (keyPtr) => _bindingsInstance.mp_sdk_ffi_client_kv_get_async(
              nativePtr, keyPtr, callback,
            ),
          ),
          (code, detail) => _checkError(code, 'get SDK KV value', detail),
        );
      });

  /// Delete an application-scoped KV value.
  Future<void> kvDelete(String key) => _runSdkOperation(() async {
        _checkInitialized();
        await _nativeStringRequest(
          (client, callback) => _submitKvKey(
            key,
            (keyPtr) => _bindingsInstance.mp_sdk_ffi_client_kv_delete_async(
              client, keyPtr, callback,
            ),
          ),
          'delete SDK KV value',
        );
      });

  /// Allocates a key for submission. The C ABI copies it before returning.
  static int _submitKvKey(String key, int Function(Pointer<Char>) submit) {
    if (key.contains('\u0000')) {
      throw InvalidInputError('SDK KV keys cannot contain a NUL character');
    }
    final keyPtr = key.toNativeUtf8();
    try {
      return submit(keyPtr.cast());
    } finally {
      malloc.free(keyPtr);
    }
  }

  /// Number of pending update requests known to the native SDK runtime.
  Future<int> pendingRequestCount() => _runSdkOperation(() async {
        _checkInitialized();
        final count = await _nativeStringRequest(
          _bindingsInstance.mp_sdk_ffi_client_pending_request_count_async,
          'count pending update requests',
        );
        return int.parse(count ?? '0');
      });

  /// Pending update requests as decoded JSON objects.
  Future<List<dynamic>> getPendingRequests() async {
    final decoded = jsonDecode(await getPendingRequestsJson());
    if (decoded is List<dynamic>) {
      return decoded;
    }
    throw InternalError('Native pending requests payload is not a JSON array');
  }

  /// Pending update requests as raw JSON.
  Future<String> getPendingRequestsJson() => _runSdkOperation(() async {
        _checkInitialized();
        return await _nativeStringRequest(
              _bindingsInstance.mp_sdk_ffi_client_get_pending_requests_json_async,
              'get pending update requests',
            ) ??
            '[]';
      });

  /// Retry all failed pending update requests.
  Future<int> retryAllFailedRequests() => _runSdkOperation(() async {
        _checkInitialized();
        final count = await _nativeStringRequest(
          _bindingsInstance.mp_sdk_ffi_client_retry_all_failed_requests_async,
          'retry failed update requests',
        );
        return int.parse(count ?? '0');
      });

  /// Trigger one native `updates.getDifference` sync cycle.
  ///
  /// This is a diagnostic and recovery hook for app-level reconnect flows. The
  /// native core SDK persists returned messages and closes ordinary history holes.
  Future<void> triggerUpdatesSyncOnce() => _runSdkOperation(() async {
        _checkInitialized();
        await _nativeStringRequest(
          _bindingsInstance.mp_sdk_ffi_client_trigger_updates_sync_once_async,
          'trigger updates sync once',
        );
      });

  /// Drain diagnostic events emitted by file-transfer-only runtimes.
  Future<List<FileRuntimeDiagnostic>> drainFileRuntimeDiagnostics() =>
      _runSdkOperation(() async {
        _checkInitialized();
        final jsonText = await _nativeStringRequest(
          _bindingsInstance
              .mp_sdk_ffi_client_drain_file_runtime_diagnostics_json_async,
          'drain file runtime diagnostics',
        );
        final decoded = jsonDecode(jsonText ?? '');
        if (decoded is List<dynamic>) {
          return decoded
              .whereType<Map<String, dynamic>>()
              .map(FileRuntimeDiagnostic.fromMap)
              .toList(growable: false);
        }
        throw InternalError(
            'Native file diagnostics payload is not a JSON array');
      });

  /// Return SDK E2EE/QTS sync metrics from the native core runtime.
  Future<E2eeMetricsSnapshot> getE2eeMetricsSnapshot() =>
      _runSdkOperation(() async {
        _checkInitialized();
        final jsonText = await _nativeStringRequest(
          _bindingsInstance
              .mp_sdk_ffi_client_get_e2ee_metrics_snapshot_json_async,
          'get SDK E2EE metrics snapshot',
        );
        final decoded = jsonDecode(jsonText ?? '');
        if (decoded is Map<String, dynamic>) {
          return E2eeMetricsSnapshot.fromJson(decoded);
        }
        return const E2eeMetricsSnapshot.zero();
      });

  /// Rewire the native SDK API runtime to a real protocol websocket transport.
  ///
  /// This App-facing hook is used by reconnect/recovery diagnostics before
  /// calling [triggerUpdatesSyncOnce]. It currently supports the smoke-test
  /// `AUTH_JSON:<json>` token format used by backend service process harnesses.
  Future<void> configureProtocolRuntimeWithStorage({
    required String userId,
    required String accessToken,
    String? serverUrl,
    StorageBackendType? preferredStorageBackend,
    String? storagePath,
    int? appId,
  }) =>
      _runSdkOperation(() async {
        _checkInitialized();
        final normalizedUserId = userId.trim();
        final normalizedAccessToken = accessToken.trim();
        if (normalizedUserId.isEmpty) {
          throw InvalidInputError('userId must not be empty');
        }
        if (normalizedAccessToken.isEmpty) {
          throw InvalidInputError('accessToken must not be empty');
        }
        if ([normalizedUserId, normalizedAccessToken, serverUrl, storagePath]
            .whereType<String>()
            .any((value) => value.contains('\u0000'))) {
          throw InvalidInputError(
              'SDK protocol configuration contains a NUL character');
        }
        await _nativeStringRequest((client, callback) {
          final userIdPtr = normalizedUserId.toNativeUtf8();
          final accessTokenPtr = normalizedAccessToken.toNativeUtf8();
          final serverUrlPtr = serverUrl?.toNativeUtf8();
          final storagePathPtr = storagePath?.toNativeUtf8();
          try {
            final backend =
                preferredStorageBackend ?? _config.preferredStorageBackend;
            return _bindingsInstance
                .mp_sdk_ffi_client_configure_protocol_runtime_with_storage_and_app_id_async(
              client,
              userIdPtr.cast(),
              accessTokenPtr.cast(),
              serverUrlPtr?.cast() ?? nullptr,
              backend.ffiValue,
              storagePathPtr?.cast() ?? nullptr,
              appId ?? _config.appId,
              callback,
            );
          } finally {
            malloc.free(userIdPtr);
            freeNativeSecret(accessTokenPtr);
            if (serverUrlPtr != null) malloc.free(serverUrlPtr);
            if (storagePathPtr != null) malloc.free(storagePathPtr);
          }
        }, 'configure SDK protocol runtime');
      });

  /// Pull P2P mailbox envelopes, persist locally, then ack-delete server rows.
  Future<P2pMailboxSyncSummary> syncP2pMailboxOnce({
    required int accountId,
    required int deviceId,
    int limit = 100,
    required int nowMs,
  }) async {
    final jsonText = await syncP2pMailboxOnceJson(
      accountId: accountId,
      deviceId: deviceId,
      limit: limit,
      nowMs: nowMs,
    );
    final decoded = jsonDecode(jsonText);
    if (decoded is Map<String, dynamic>) {
      return P2pMailboxSyncSummary.fromJson(decoded);
    }
    throw InternalError('Native P2P mailbox sync payload is not a JSON map');
  }

  /// Raw JSON summary for one P2P mailbox sync transaction.
  Future<String> syncP2pMailboxOnceJson({
    required int accountId,
    required int deviceId,
    int limit = 100,
    required int nowMs,
  }) =>
      _runSdkOperation(() async {
        _checkInitialized();
        return await _nativeStringRequest(
              (client, callback) => _bindingsInstance
                  .mp_sdk_ffi_client_sync_p2p_mailbox_once_json_async(
                client,
                accountId,
                deviceId,
                limit,
                nowMs,
                callback,
              ),
              'sync P2P mailbox once',
            ) ??
            '';
      });

  /// Broadcast stream for native SDK update events.
  Stream<SdkUpdateEvent> get updatesStream => _updatesController.stream;

  /// Registers or replaces the native SDK update listener.
  Future<void> setUpdateListener(SdkUpdateListener? listener) =>
      _runSdkOperation(() {
        _checkInitialized();
        return _replaceUpdateListener(listener);
      });

  /// Detaches the native listener before releasing its callback.
  Future<void> clearUpdateListener() async {
    if (_disposed) return;
    return _queueOperation(() => _replaceUpdateListener(null));
  }

  /// Updates the native registration before closing the previous callback.
  Future<void> _replaceUpdateListener(SdkUpdateListener? listener) async {
    if (listener == null && _updateCallback == null) return;
    final callback = listener == null
        ? null
        : NativeCallable<bindings.DartUpdateCallbackNative>.listener(
            (Pointer<Void> _, Pointer<Char> kind, Pointer<Char> payload) =>
                _handleNativeUpdate(listener, kind, payload),
          );
    try {
      await _nativeStringRequest(
        (client, completion) =>
            _bindingsInstance.mp_sdk_ffi_client_set_update_listener_async(
          client,
          nullptr,
          callback?.nativeFunction ?? nullptr,
          completion,
        ),
        listener == null ? 'clear SDK update listener' : 'set SDK update listener',
      );
    } catch (_) {
      callback?.close();
      rethrow;
    }
    _updateCallback?.close();
    _updateCallback = callback;
  }

  /// Native private E2EE runtime capability snapshot.
  Map<String, String> e2eeRuntimeCapabilities() {
    final jsonText = _readNativeString(
      (resultPtr) => _bindingsInstance
          .mp_sdk_ffi_client_e2ee_runtime_capabilities_json(
        nativePtr,
        resultPtr,
      ),
      'get E2EE runtime capabilities',
    );
    final decoded = jsonDecode(jsonText);
    if (decoded is Map<String, dynamic>) {
      return decoded.map(
        (key, value) => MapEntry(key, value?.toString() ?? ''),
      );
    }
    throw InternalError('Native E2EE capabilities payload is not a JSON map');
  }

  /// Initialize the native private E2EE runtime.
  ///
  /// Default SDK builds may return [UnsupportedError] unless the native library
  /// is compiled with the E2EE feature enabled.
  void e2eeInitPrivateRuntime({
    required int userId,
    required String deviceId,
    E2eePrivateStoreBackend storeBackend = E2eePrivateStoreBackend.memory,
    String? storePath,
    String? storageKeyHex,
  }) {
    _checkReady();
    final deviceIdPtr = deviceId.toNativeUtf8();
    final storePathPtr = storePath?.toNativeUtf8();
    final storageKeyHexPtr = storageKeyHex?.toNativeUtf8();
    try {
      _checkError(
        _bindingsInstance.mp_sdk_ffi_client_e2ee_init_private_runtime(
          nativePtr,
          userId,
          deviceIdPtr.cast(),
          storeBackend.index,
          storePathPtr?.cast() ?? nullptr,
          storageKeyHexPtr?.cast() ?? nullptr,
        ),
        'initialize private E2EE runtime',
      );
    } finally {
      malloc.free(deviceIdPtr);
      if (storePathPtr != null) {
        malloc.free(storePathPtr);
      }
      if (storageKeyHexPtr != null) {
        malloc.free(storageKeyHexPtr);
      }
    }
  }

  /// Attach the initialized private E2EE runtime to Updates decryption.
  void e2eeAttachPrivateRuntimeToUpdates() {
    _checkReady();
    _checkError(
      _bindingsInstance
          .mp_sdk_ffi_client_e2ee_attach_private_runtime_to_updates(
        nativePtr,
      ),
      'attach private E2EE runtime to updates',
    );
  }

  /// Set explicit chat to peer mapping for encrypted update decryption.
  void e2eeSetChatPeerMapping(int chatId, int peerUserId) {
    _checkReady();
    _checkError(
      _bindingsInstance.mp_sdk_ffi_client_e2ee_set_chat_peer_mapping(
        nativePtr,
        chatId,
        peerUserId,
      ),
      'set E2EE chat peer mapping',
    );
  }

  /// Set encrypted chat candidate peers for update decryption.
  void e2eeSetChatPeerCandidates(int chatId, List<int> peerUserIds) {
    _checkReady();
    final peersPtr =
        peerUserIds.isEmpty ? nullptr : malloc<Int64>(peerUserIds.length);
    try {
      if (peerUserIds.isNotEmpty) {
        final peers = peersPtr.asTypedList(peerUserIds.length);
        peers.setAll(0, peerUserIds);
      }
      _checkError(
        _bindingsInstance.mp_sdk_ffi_client_e2ee_set_chat_peer_candidates(
          nativePtr,
          chatId,
          peersPtr,
          peerUserIds.length,
        ),
        'set E2EE chat peer candidates',
      );
    } finally {
      if (peersPtr != nullptr) {
        malloc.free(peersPtr);
      }
    }
  }

  /// Encrypt private plaintext using the native E2EE runtime.
  Uint8List e2eeEncryptPrivateWithAutoSession({
    required String localDeviceId,
    required int peerUserId,
    required String peerDeviceId,
    required Uint8List plaintext,
  }) {
    _checkReady();
    final localDeviceIdPtr = localDeviceId.toNativeUtf8();
    final peerDeviceIdPtr = peerDeviceId.toNativeUtf8();
    final plaintextPtr = malloc<Uint8>(plaintext.length);
    final resultPtr = malloc<Pointer<Uint8>>();
    final resultLen = malloc<Size>();
    try {
      plaintextPtr.asTypedList(plaintext.length).setAll(0, plaintext);
      resultPtr.value = nullptr;
      resultLen.value = 0;
      _checkError(
        _bindingsInstance
            .mp_sdk_ffi_client_e2ee_encrypt_private_with_auto_session(
          nativePtr,
          localDeviceIdPtr.cast(),
          peerUserId,
          peerDeviceIdPtr.cast(),
          plaintextPtr,
          plaintext.length,
          resultPtr,
          resultLen,
        ),
        'encrypt private E2EE payload',
      );
      return _copyNativeBytes(resultPtr.value, resultLen.value);
    } finally {
      if (resultPtr.value != nullptr) {
        _bindingsInstance.mp_sdk_ffi_free_bytes(resultPtr.value);
      }
      malloc.free(localDeviceIdPtr);
      malloc.free(peerDeviceIdPtr);
      malloc.free(plaintextPtr);
      malloc.free(resultPtr);
      malloc.free(resultLen);
    }
  }

  /// Decrypt private ciphertext using the native E2EE runtime.
  Uint8List e2eeDecryptPrivate({
    required int peerUserId,
    required Uint8List ciphertext,
  }) {
    _checkReady();
    final ciphertextPtr = malloc<Uint8>(ciphertext.length);
    final resultPtr = malloc<Pointer<Uint8>>();
    final resultLen = malloc<Size>();
    try {
      ciphertextPtr.asTypedList(ciphertext.length).setAll(0, ciphertext);
      resultPtr.value = nullptr;
      resultLen.value = 0;
      _checkError(
        _bindingsInstance.mp_sdk_ffi_client_e2ee_decrypt_private(
          nativePtr,
          peerUserId,
          ciphertextPtr,
          ciphertext.length,
          resultPtr,
          resultLen,
        ),
        'decrypt private E2EE payload',
      );
      return _copyNativeBytes(resultPtr.value, resultLen.value);
    } finally {
      if (resultPtr.value != nullptr) {
        _bindingsInstance.mp_sdk_ffi_free_bytes(resultPtr.value);
      }
      malloc.free(ciphertextPtr);
      malloc.free(resultPtr);
      malloc.free(resultLen);
    }
  }

  void _checkReady() {
    if (_disposed) {
      throw StateError('SDK client has been disposed');
    }
    _checkInitialized();
  }

  /// Validates initialization when executing a previously accepted operation.
  void _checkInitialized() {
    if (!_initialized) {
      throw const NotInitializedError();
    }
  }

  /// Load the native library
  static void _loadLibrary() {
    if (_library != null) return;

    final libraryPath = _getLibraryPath();
    _library = DynamicLibrary.open(libraryPath);
    _bindings = bindings.MpSdkBindings(_library!);
  }

  static String? _lookupNativeCString(String symbol) {
    if (!LibraryLoader.hasExplicitLibraryPath) {
      return null;
    }
    try {
      _loadLibrary();
      final fn = _library!
          .lookupFunction<Pointer<Char> Function(), Pointer<Char> Function()>(
              symbol);
      final ptr = fn();
      if (ptr == nullptr) {
        return null;
      }
      return ptr.cast<Utf8>().toDartString();
    } catch (_) {
      return null;
    }
  }

  static void _checkStaticError(int errorCode, String operation) {
    final nativeDetail = errorCode == bindings.SdkError.SDK_ERROR_NONE
        ? null
        : _takeNativeLastErrorStatic();
    String message(String fallback) {
      if (nativeDetail == null || nativeDetail.isEmpty) {
        return fallback;
      }
      return '$fallback: $nativeDetail';
    }

    switch (errorCode) {
      case bindings.SdkError.SDK_ERROR_NONE:
        return;
      case bindings.SdkError.SDK_ERROR_NETWORK:
        throw NetworkError(message('Network error during $operation'));
      case bindings.SdkError.SDK_ERROR_AUTHENTICATION:
        throw AuthenticationError(
            message('Authentication failed during $operation'));
      case bindings.SdkError.SDK_ERROR_FILE_OPERATION:
        throw FileOperationError(
            message('File operation failed during $operation'));
      case bindings.SdkError.SDK_ERROR_INVALID_INPUT:
        throw InvalidInputError(message('Invalid input during $operation'));
      case bindings.SdkError.SDK_ERROR_OPERATION_CANCELLED:
        throw OperationCancelledError();
      case bindings.SdkError.SDK_ERROR_STORAGE:
        throw StorageError(message('Storage error during $operation'));
      case bindings.SdkError.SDK_ERROR_FEATURE_NOT_SUPPORTED:
        throw UnsupportedError(
            message('SDK feature is not supported during $operation'));
      default:
        throw UnknownError(
            message('Unknown SDK error during $operation: $errorCode'));
    }
  }

  static String? _takeNativeLastErrorStatic() {
    try {
      final ptr = _bindings!.mp_sdk_ffi_last_error_message();
      if (ptr == nullptr) {
        return null;
      }
      try {
        return ptr.cast<Utf8>().toDartString();
      } finally {
        _bindings!.mp_sdk_ffi_free_string(ptr);
      }
    } catch (_) {
      return null;
    }
  }

  void _initializeNative() {
    _loadLibrary();
    final apiEndpointPtr = _config.apiEndpoint.toNativeUtf8();
    final storagePathPtr = _config.storagePath?.toNativeUtf8();
    final nativeConfig = calloc<bindings.SdkConfig>();
    try {
      nativeConfig.ref
        ..app_id = _config.appId
        ..api_endpoint = apiEndpointPtr.cast()
        ..storage_path = storagePathPtr?.cast() ?? nullptr
        ..preferred_storage_backend = _config.preferredStorageBackend.ffiValue
        ..cache_size_limit = _config.cacheSizeLimit
        ..chunk_size = _config.chunkSize
        ..enable_auto_retry = _config.enableAutoRetry
        ..file_transfer_max_connections_per_device =
            _config.fileTransferConnections.maxConnectionsPerDevice
        ..file_transfer_idle_timeout_ms =
            _config.fileTransferConnections.idleTimeoutMs
        ..file_transfer_request_timeout_ms =
            _config.fileTransferConnections.requestTimeoutMs;
      _nativePtr = _bindingsInstance.mp_sdk_ffi_create_client(
        nativeConfig.ref,
      );
      if (_nativePtr == nullptr) {
        throw InternalError('Failed to create native SDK client');
      }
    } finally {
      calloc.free(nativeConfig);
      malloc.free(apiEndpointPtr);
      if (storagePathPtr != null) {
        malloc.free(storagePathPtr);
      }
    }
  }

  void _ensureNativeClient() {
    final ptr = _nativePtr;
    if (ptr == null || ptr == nullptr) {
      _initializeNative();
    }
  }

  Pointer<bindings.SdkClient> get nativePtr {
    final ptr = _nativePtr;
    if (ptr == null || ptr == nullptr) {
      throw InternalError('SDK client native pointer is not initialized');
    }
    return ptr;
  }

  bindings.MpSdkBindings get _bindingsInstance {
    final bindings = _bindings;
    if (bindings == null) {
      throw StateError('SDK native library has not been loaded');
    }
    return bindings;
  }

  void _checkError(int errorCode, String operation, [String? completedDetail]) {
    final nativeDetail = errorCode == bindings.SdkError.SDK_ERROR_NONE
        ? null
        : completedDetail ?? _takeNativeLastError();
    String message(String fallback) {
      if (nativeDetail == null || nativeDetail.isEmpty) {
        return fallback;
      }
      return '$fallback: $nativeDetail';
    }

    switch (errorCode) {
      case bindings.SdkError.SDK_ERROR_NONE:
        return;
      case bindings.SdkError.SDK_ERROR_NETWORK:
        throw NetworkError(message('Network error during $operation'));
      case bindings.SdkError.SDK_ERROR_AUTHENTICATION:
        throw AuthenticationError(
            message('Authentication failed during $operation'));
      case bindings.SdkError.SDK_ERROR_FILE_OPERATION:
        throw FileOperationError(
            message('File operation failed during $operation'));
      case bindings.SdkError.SDK_ERROR_INVALID_INPUT:
        throw InvalidInputError(message('Invalid input during $operation'));
      case bindings.SdkError.SDK_ERROR_OPERATION_CANCELLED:
        throw OperationCancelledError();
      case bindings.SdkError.SDK_ERROR_STORAGE:
        throw StorageError(message('Storage error during $operation'));
      case bindings.SdkError.SDK_ERROR_FEATURE_NOT_SUPPORTED:
        throw UnsupportedError(
            message('SDK feature is not supported during $operation'));
      default:
        throw UnknownError(
            message('Unknown SDK error during $operation: $errorCode'));
    }
  }

  String? _takeNativeLastError() {
    try {
      final ptr = _bindingsInstance.mp_sdk_ffi_last_error_message();
      if (ptr == nullptr) {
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

  String _readNativeString(
    int Function(Pointer<Pointer<Char>> resultPtr) call,
    String operation,
  ) {
    _checkReady();
    final resultPtr = malloc<Pointer<Char>>();
    try {
      resultPtr.value = nullptr;
      _checkError(call(resultPtr), operation);
      if (resultPtr.value == nullptr) {
        return '';
      }
      return resultPtr.value.cast<Utf8>().toDartString();
    } finally {
      if (resultPtr.value != nullptr) {
        _bindingsInstance.mp_sdk_ffi_free_string(resultPtr.value);
      }
      malloc.free(resultPtr);
    }
  }

  Uint8List _copyNativeBytes(Pointer<Uint8> ptr, int length) {
    if (ptr == nullptr || length == 0) {
      return Uint8List(0);
    }
    return Uint8List.fromList(ptr.asTypedList(length));
  }

  void _handleNativeUpdate(
    SdkUpdateListener listener,
    Pointer<Char> kindPtr,
    Pointer<Char> payloadJsonPtr,
  ) {
    final kind = kindPtr == nullptr ? '' : kindPtr.cast<Utf8>().toDartString();
    final payloadJson = payloadJsonPtr == nullptr
        ? ''
        : payloadJsonPtr.cast<Utf8>().toDartString();
    if (kindPtr != nullptr) {
      _bindingsInstance.mp_sdk_ffi_free_string(kindPtr);
    }
    if (payloadJsonPtr != nullptr) {
      _bindingsInstance.mp_sdk_ffi_free_string(payloadJsonPtr);
    }

    if (_disposed) return;
    final event = SdkUpdateEvent(kind: kind, payloadJson: payloadJson);
    listener(event);
    if (!_updatesController.isClosed) {
      _updatesController.add(event);
    }
  }

  /// Get the platform-specific library path
  static String _getLibraryPath() {
    final overridePath = _libraryPathOverride();
    if (overridePath != null) {
      return overridePath;
    }

    if (Platform.isAndroid) {
      return 'libmp_sdk_ffi.so';
    } else if (Platform.isIOS) {
      return 'MpSdk.framework/MpSdk';
    } else if (Platform.isLinux) {
      return _desktopLibraryPath('linux-x64', 'libmp_sdk_ffi.so');
    } else if (Platform.isMacOS) {
      return _desktopLibraryPath(
        Platform.version.contains('arm64') ? 'macos-arm64' : 'macos-x64',
        'libmp_sdk_ffi.dylib',
      );
    } else if (Platform.isWindows) {
      return _desktopLibraryPath('windows-x64', 'mp_sdk_ffi.dll');
    } else {
      throw UnsupportedError(
          'Unsupported platform: ${Platform.operatingSystem}');
    }
  }

  static String _desktopLibraryPath(String platformDir, String libraryName) {
    final executableDir = path.dirname(Platform.resolvedExecutable);
    final candidates = [
      path.join('lib', 'native', platformDir, libraryName),
      path.join(
        path.dirname(path.dirname(Platform.script.toFilePath())),
        'lib',
        'native',
        platformDir,
        libraryName,
      ),
      path.join(executableDir, 'lib', libraryName),
      path.join(executableDir, libraryName),
      path.join(executableDir, '..', 'lib', libraryName),
    ];

    for (final candidate in candidates) {
      final absolutePath = path.absolute(candidate);
      if (File(absolutePath).existsSync()) {
        return absolutePath;
      }
    }

    return path.absolute(path.join('lib', 'native', platformDir, libraryName));
  }

  static String? _libraryPathOverride() {
    final definePath = _libraryPathDefine.trim();
    if (definePath.isNotEmpty) {
      return definePath;
    }

    final envPath = Platform.environment[_libraryPathEnvKey]?.trim();
    if (envPath != null && envPath.isNotEmpty) {
      return envPath;
    }

    return null;
  }
}

/// Factory for creating FFI-backed SDK clients.
class SdkClientFactory {
  /// Create and initialize an SDK client.
  static Future<SdkClient> createAndInitialize(SdkConfig config) async {
    final client = SdkClient(config);
    await client.initialize();
    return client;
  }

  /// Create an SDK client with default configuration.
  static SdkClient createDefault(String apiEndpoint) {
    return SdkClient(SdkConfig(apiEndpoint: apiEndpoint));
  }
}

extension SdkClientLegacyVersionApi on SdkClient {
  /// Instance-style compatibility wrapper around [SdkClient.getVersion].
  Future<String?> getVersion() async => SdkClient.getVersion();

  /// Instance-style compatibility wrapper around [SdkClient.getGitSha].
  Future<String?> getGitSha() async => SdkClient.getGitSha();
}

extension SdkClientP2pCallMediaRecorderApi on SdkClient {
  /// Instance-style wrapper around [SdkClient.recordP2pCallMediaCommandsJson].
  String recordP2pCallMediaCommandsJson(String inputJson) =>
      SdkClient.recordP2pCallMediaCommandsJson(inputJson);
}
