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
    switch (code) {
      case bindings.SdkError.SDK_ERROR_NETWORK:
        throw NetworkError(detail);
      case bindings.SdkError.SDK_ERROR_AUTHENTICATION:
        throw AuthenticationError(detail);
      case bindings.SdkError.SDK_ERROR_INVALID_INPUT:
        throw InvalidInputError(detail);
      case bindings.SdkError.SDK_ERROR_OPERATION_CANCELLED:
        throw OperationCancelledError(detail);
      case bindings.SdkError.SDK_ERROR_API:
        throw ApiError(parseBackendApiErrorCode(detail), detail);
      default:
        throw UnknownError(detail);
    }
  }
}
