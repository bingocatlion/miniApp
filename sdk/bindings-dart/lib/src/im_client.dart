import 'dart:async';
import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

import 'bindings.dart' as bindings;
import 'error.dart';
import 'library_loader.dart';

/// Requested encryption mode for a platform IM session.
enum ImEncryption { plain, e2ee }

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
  final _PlatformSigner? _platformSigner;

  ImClient._(this._bindings, this._handle, [this._platformSigner]);

  /// Open a Wire2 session using the host's issued credentials and pinned trust.
  static Future<ImClient> create({
    required int appId,
    required String serverUrl,
    required String credentialsJson,
  }) async {
    if ([serverUrl, credentialsJson]
        .any((value) => value.contains(String.fromCharCode(0)))) {
      throw const InvalidInputError('Invalid Wire2 IM credentials');
    }
    final native = bindings.MpSdkBindings(LibraryLoader.library);
    final handle = await _openNative(native, (callback) {
      final url = serverUrl.toNativeUtf8();
      final credentials = credentialsJson.toNativeUtf8();
      try {
        return native.mp_sdk_ffi_im_client_new_async(
          appId,
          url.cast(),
          credentials.cast(),
          callback,
        );
      } finally {
        _clearNativeString(credentials);
        malloc.free(url);
      }
    });
    return ImClient._(native, handle);
  }

  /// Open an authenticated session using platform credentials and a host signer.
  ///
  /// E2EE requests return [ApiError] code 9012 before credential exchange.
  static Future<ImClient> fromPlatform({
    required String authOrigin,
    required String wireAppRef,
    required String deviceSession,
    String? appAccessToken,
    required List<int> noisePrivateKey,
    required FutureOr<List<int>> Function(List<int>) signDeviceProof,
    ImEncryption encryption = ImEncryption.plain,
  }) async {
    if (encryption == ImEncryption.e2ee) {
      throw const ApiError(
          9012, 'application IM encryption mode is unavailable');
    }
    if (noisePrivateKey.length != 32 ||
        !_isByteList(noisePrivateKey) ||
        [authOrigin, wireAppRef, deviceSession, appAccessToken]
            .any((value) => value?.contains(String.fromCharCode(0)) ?? false)) {
      throw const InvalidInputError('Invalid platform IM credentials');
    }

    final native = bindings.MpSdkBindings(LibraryLoader.library);
    final signer = _PlatformSigner(native, signDeviceProof);
    try {
      final handle = await _openNative(native, (callback) {
        final origin = authOrigin.toNativeUtf8();
        final app = wireAppRef.toNativeUtf8();
        final device = deviceSession.toNativeUtf8();
        final access = appAccessToken?.toNativeUtf8() ?? ffi.nullptr;
        final key = calloc<ffi.Uint8>(32);
        try {
          key.asTypedList(32).setAll(0, noisePrivateKey);
          return native.mp_sdk_ffi_im_client_from_platform(
            origin.cast(),
            app.cast(),
            device.cast(),
            access.cast(),
            key,
            32,
            signer.handle,
            callback,
          );
        } finally {
          key.asTypedList(32).fillRange(0, 32, 0);
          calloc.free(key);
          _clearNativeString(device);
          _clearNativeString(access);
          malloc.free(app);
          malloc.free(origin);
        }
      });
      return ImClient._(native, handle, signer);
    } catch (_) {
      signer.close();
      rethrow;
    }
  }

  /// Awaits one native open and takes ownership of the returned handle.
  static Future<ffi.Pointer<bindings.ImClient>> _openNative(
    bindings.MpSdkBindings native,
    int Function(bindings.ImPlatformOpenCallbackPointer) start,
  ) async {
    final opened = Completer<ffi.Pointer<bindings.ImClient>>();
    final completion =
        ffi.NativeCallable<bindings.ImPlatformOpenCallbackNative>.listener(
      (int code, ffi.Pointer<bindings.ImClient> client,
          ffi.Pointer<ffi.Char> error) {
        try {
          if (code != bindings.SdkError.SDK_ERROR_NONE) {
            final detail = error == ffi.nullptr
                ? 'Native IM connection failed'
                : error.cast<Utf8>().toDartString();
            _throwError(code, detail);
          }
          if (client == ffi.nullptr) throw const NotInitializedError();
          opened.complete(client);
        } catch (failure, trace) {
          if (client != ffi.nullptr) native.mp_sdk_ffi_im_client_free(client);
          opened.completeError(failure, trace);
        } finally {
          if (error != ffi.nullptr) native.mp_sdk_ffi_free_string(error);
        }
      },
    );
    try {
      _check(native, start(completion.nativeFunction));
      return await opened.future;
    } finally {
      completion.close();
    }
  }

  /// Enable durable sends in the host's absolute application storage directory.
  Future<void> configureOutbox(String storageRoot) async {
    final path = storageRoot.toNativeUtf8();
    try {
      await _nativeRequest((callback) =>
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
      await _nativeRequest((callback) => _bindings.mp_sdk_ffi_im_client_send(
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
      final payload = await _nativeRequest((callback) => _bindings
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
    await _nativeRequest((callback) =>
        _bindings.mp_sdk_ffi_im_client_disconnect(_handle, callback));
  }

  /// Transfers a single native completion back to this Dart isolate.
  Future<String?> _nativeRequest(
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
            _throwError(code, payload ?? 'Native IM operation failed');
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
  Future<void> registerPushToken(
      ImPushTokenProvider provider, String token) async {
    if (token.contains(String.fromCharCode(0))) {
      throw const InvalidInputError('Invalid IM push token');
    }
    final value = token.toNativeUtf8();
    try {
      await _nativeRequest((callback) =>
          _bindings.mp_sdk_ffi_im_client_register_push_token_async(
            _handle,
            provider._native,
            value.cast(),
            callback,
          ));
    } finally {
      _clearNativeString(value);
    }
  }

  /// Remove the token and then invalidate the current IM authorization.
  Future<void> onHostLogout() async {
    await _nativeRequest((callback) =>
        _bindings.mp_sdk_ffi_im_client_on_host_logout_async(_handle, callback));
    _platformSigner?.close();
  }

  /// Release the transport and native handle.
  void dispose() {
    if (_handle != ffi.nullptr) {
      _platformSigner?.close();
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

/// Keeps the listener live for startup and every subsequent credential renewal.
final class _PlatformSigner {
  final bindings.MpSdkBindings _native;
  final FutureOr<List<int>> Function(List<int>) _sign;
  late final ffi.NativeCallable<bindings.ImPlatformProofCallbackNative>
      _callback;
  ffi.Pointer<bindings.DartPlatformImSigner> handle = ffi.nullptr;

  _PlatformSigner(this._native, this._sign) {
    _callback =
        ffi.NativeCallable<bindings.ImPlatformProofCallbackNative>.listener(
      (int id, int length) => unawaited(_signProof(id, length)),
    );
    try {
      handle =
          _native.mp_sdk_ffi_im_platform_signer_new(_callback.nativeFunction);
      if (handle == ffi.nullptr) throw const NotInitializedError();
    } catch (_) {
      _callback.close();
      rethrow;
    }
  }

  /// Reads the challenge and submits the result once the host finishes signing.
  Future<void> _signProof(int id, int length) async {
    if (handle == ffi.nullptr) return;
    final buffer = calloc<ffi.Uint8>(length);
    Uint8List proof;
    try {
      final code = _native.mp_sdk_ffi_im_platform_signer_read(
          handle, id, buffer, length);
      if (code != bindings.SdkError.SDK_ERROR_NONE) return;
      proof = Uint8List.fromList(buffer.asTypedList(length));
    } finally {
      calloc.free(buffer);
    }
    List<int>? signature;
    try {
      final signed = await _sign(proof);
      if (signed.length == 64 && _isByteList(signed)) signature = signed;
    } catch (_) {
      // A keystore failure ends this proof. The native constructor reports it.
    }
    if (handle == ffi.nullptr) return;
    if (signature == null) {
      _native.mp_sdk_ffi_im_platform_signer_complete(
          handle, id, ffi.nullptr, 0);
      return;
    }
    final encoded = calloc<ffi.Uint8>(64);
    try {
      encoded.asTypedList(64).setAll(0, signature);
      _native.mp_sdk_ffi_im_platform_signer_complete(handle, id, encoded, 64);
    } finally {
      calloc.free(encoded);
    }
  }

  /// Prevents new native listener calls before releasing the Dart trampoline.
  void close() {
    if (handle == ffi.nullptr) return;
    final current = handle;
    handle = ffi.nullptr;
    _native.mp_sdk_ffi_im_platform_signer_close(current);
    _callback.close();
  }
}

/// Rejects values that would be silently truncated in a native byte buffer.
bool _isByteList(List<int> value) =>
    value.every((byte) => 0 <= byte && byte <= 255);

/// Releases a temporary native copy of a platform credential.
void _clearNativeString(ffi.Pointer<Utf8> value) {
  if (value == ffi.nullptr) return;
  final length = value.length;
  value.cast<ffi.Uint8>().asTypedList(length).fillRange(0, length, 0);
  malloc.free(value);
}
