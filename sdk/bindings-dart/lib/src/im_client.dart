import 'dart:async';
import 'dart:convert';
import 'dart:ffi' as ffi;

import 'package:ffi/ffi.dart';

import 'bindings.dart' as bindings;
import 'error.dart';
import 'library_loader.dart';

/// Provider and environment for a host notification token.
enum ImPushTokenProvider {
  apns(1),
  apnsSandbox(2),
  fcm(3),
  harmony(4);

  const ImPushTokenProvider(this._native);
  final int _native;
}

/// Delivery state of a locally stored Wire2 submission.
enum ImSendState { queued, sent, rejected }

/// Native outbox receipt. Integer fields retain the full Wire2 positions.
final class ImSendStatus {
  final ImSendState state;
  final int? convSeq;
  final int? randomId;
  final int? pts;
  final int? sentAtMs;
  final int? rejectionCode;

  ImSendStatus._(Map<String, dynamic> json)
      : state = ImSendState.values.byName(json['state'] as String),
        convSeq = json['convSeq'] as int?,
        randomId = json['randomId'] as int?,
        pts = json['pts'] as int?,
        sentAtMs = json['sentAtMs'] as int?,
        rejectionCode = json['rejectionCode'] as int?;
}

/// One app's authenticated Wire2 session owned by a native host.
final class ImClient {
  final bindings.MpSdkBindings _bindings;
  ffi.Pointer<bindings.ImClient> _handle;

  ImClient._(this._bindings, this._handle);

  /// Open a Wire2 session using the host's issued credentials and pinned trust.
  factory ImClient({
    required int appId,
    required String serverUrl,
    required String credentialsJson,
  }) {
    final native = bindings.MpSdkBindings(LibraryLoader.library);
    final url = serverUrl.toNativeUtf8();
    final credentials = credentialsJson.toNativeUtf8();
    final handle = calloc<ffi.Pointer<bindings.ImClient>>();
    try {
      _check(
        native,
        native.mp_sdk_ffi_im_client_new(
          appId,
          url.cast(),
          credentials.cast(),
          handle,
        ),
      );
      return ImClient._(native, handle.value);
    } finally {
      calloc.free(handle);
      malloc.free(credentials);
      malloc.free(url);
    }
  }

  /// Enable durable sends in the host's absolute application storage directory.
  Future<void> configureOutbox(String storageRoot) async {
    final path = storageRoot.toNativeUtf8();
    try {
      await _outboxRequest((callback) =>
          _bindings.mp_sdk_ffi_im_client_configure_outbox(
              _handle, path.cast(), callback));
    } finally {
      malloc.free(path);
    }
  }

  /// Persist PLAIN text using the same UUIDv7 for retries.
  Future<void> send(
      String conversation, String clientMessageId, String text) async {
    final peer = conversation.toNativeUtf8();
    final id = clientMessageId.toNativeUtf8();
    final message = text.toNativeUtf8();
    try {
      await _outboxRequest((callback) => _bindings.mp_sdk_ffi_im_client_send(
          _handle, peer.cast(), id.cast(), message.cast(), callback));
    } finally {
      malloc.free(message);
      malloc.free(id);
      malloc.free(peer);
    }
  }

  /// Return the committed local status, or null if the UUID is unknown.
  Future<ImSendStatus?> sendStatus(String clientMessageId) async {
    final id = clientMessageId.toNativeUtf8();
    try {
      final payload = await _outboxRequest((callback) => _bindings
          .mp_sdk_ffi_im_client_send_status(_handle, id.cast(), callback));
      return payload == null
          ? null
          : ImSendStatus._(jsonDecode(payload) as Map<String, dynamic>);
    } finally {
      malloc.free(id);
    }
  }

  /// Close the Wire2 connection while keeping access to local submissions.
  Future<void> disconnect() async {
    await _outboxRequest((callback) =>
        _bindings.mp_sdk_ffi_im_client_disconnect(_handle, callback));
  }

  /// Transfers a single native completion back to this Dart isolate.
  Future<String?> _outboxRequest(
      int Function(bindings.ImOutboxCallbackPointer) start) async {
    _ensureOpen();
    final result = Completer<String?>();
    final callback =
        ffi.NativeCallable<bindings.ImOutboxCallbackNative>.listener(
      (int code, ffi.Pointer<ffi.Char> value) {
        try {
          final payload =
              value == ffi.nullptr ? null : value.cast<Utf8>().toDartString();
          if (code != bindings.SdkError.SDK_ERROR_NONE) {
            _throwError(code, payload ?? 'Native IM outbox operation failed');
          }
          result.complete(payload);
        } catch (error, trace) {
          result.completeError(error, trace);
        } finally {
          if (value != ffi.nullptr) _bindings.mp_sdk_ffi_free_string(value);
        }
      },
    );
    try {
      _check(_bindings, start(callback.nativeFunction));
      return await result.future;
    } finally {
      callback.close();
    }
  }

  /// Register or replace the token for this app, device and provider.
  void registerPushToken(ImPushTokenProvider provider, String token) {
    _ensureOpen();
    final value = token.toNativeUtf8();
    try {
      _check(
        _bindings,
        _bindings.mp_sdk_ffi_im_client_register_push_token(
          _handle,
          provider._native,
          value.cast(),
        ),
      );
    } finally {
      malloc.free(value);
    }
  }

  /// Remove the token and then invalidate the current IM authorization.
  void onHostLogout() {
    _ensureOpen();
    _check(_bindings, _bindings.mp_sdk_ffi_im_client_on_host_logout(_handle));
  }

  /// Release the transport and native handle.
  void dispose() {
    if (_handle != ffi.nullptr) {
      _bindings.mp_sdk_ffi_im_client_free(_handle);
      _handle = ffi.nullptr;
    }
  }

  void _ensureOpen() {
    if (_handle == ffi.nullptr) throw const NotInitializedError();
  }

  static void _check(bindings.MpSdkBindings native, int code) {
    if (code == bindings.SdkError.SDK_ERROR_NONE) return;
    final message = native.mp_sdk_ffi_last_error_message();
    var detail = 'Native IM operation failed';
    if (message != ffi.nullptr) {
      try {
        detail = message.cast<Utf8>().toDartString();
      } finally {
        native.mp_sdk_ffi_free_string(message);
      }
    }
    _throwError(code, detail);
  }

  static Never _throwError(int code, String detail) {
    switch (code) {
      case bindings.SdkError.SDK_ERROR_NETWORK:
        throw NetworkError(detail);
      case bindings.SdkError.SDK_ERROR_AUTHENTICATION:
        throw AuthenticationError(detail);
      case bindings.SdkError.SDK_ERROR_INVALID_INPUT:
        throw InvalidInputError(detail);
      case bindings.SdkError.SDK_ERROR_OPERATION_CANCELLED:
        throw OperationCancelledError(detail);
      case bindings.SdkError.SDK_ERROR_STORAGE:
        throw StorageError(detail);
      case bindings.SdkError.SDK_ERROR_API:
        throw ApiError(parseBackendApiErrorCode(detail), detail);
      default:
        throw UnknownError(detail);
    }
  }
}
