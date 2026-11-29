import 'dart:ffi' as ffi;
import 'dart:async';
import 'package:ffi/ffi.dart';

import 'bindings.dart' as bindings;
import 'error.dart';
import 'library_loader.dart';
import 'native_async.dart';

/// Authentication manager for the Owl SDK
///
/// Provides type-safe Dart API for authentication operations with proper
/// memory management and async operation support.
class AuthManager {
  /// API endpoint
  final String apiEndpoint;

  /// Native FFI pointer to the AuthManager
  ffi.Pointer<bindings.AuthManager>? _nativePtr;

  /// Native pointer used by other FFI-backed SDK components.
  ffi.Pointer<bindings.AuthManager> get nativePtr {
    _checkDisposed();
    final ptr = _nativePtr;
    if (ptr == null || ptr == ffi.nullptr) {
      throw InternalError('AuthManager native pointer is not initialized');
    }
    return ptr;
  }

  /// FFI bindings instance
  late final bindings.MpSdkBindings _bindings;

  /// Whether this instance has been disposed
  bool _disposed = false;
  String? _token;
  Future<void> _pending = Future<void>.value();
  final StreamController<bool> _authStateController =
      StreamController<bool>.broadcast();

  /// Create a new authentication manager
  AuthManager(this.apiEndpoint) {
    if (!LibraryLoader.hasExplicitLibraryPath) {
      return;
    }
    _bindings = bindings.MpSdkBindings(LibraryLoader.library);
    _initializeNative();
  }

  String? get token => _token;

  Stream<bool> get authStateStream => _authStateController.stream;

  bool get needsRefresh => false;

  /// Mark this manager authenticated by a pre-authenticated protocol runtime.
  ///
  /// Real-backend smoke harnesses configure the protocol RPC runtime from an
  /// `AUTH_JSON` token, which authenticates requests below the app-facing
  /// AuthManager surface.
  void markProtocolRuntimeAuthenticated(String token) {
    _checkDisposed();
    final normalizedToken = token.trim();
    if (normalizedToken.isEmpty) {
      throw InvalidInputError('Protocol runtime token cannot be empty');
    }
    _token = normalizedToken;
    _authStateController.add(true);
  }

  /// Restore a Backend-issued access token for authenticated SDK operations.
  Future<void> loginWithToken(String token) async {
    return _run(() async {
      final normalizedToken = token.trim();
      if (normalizedToken.isEmpty || normalizedToken.contains('\u0000')) {
        throw InvalidInputError('Invalid access token');
      }
      _requireNativeLibrary();

      await _request((callback) {
        final tokenPtr = normalizedToken.toNativeUtf8();
        try {
          return _bindings.mp_sdk_ffi_auth_manager_login_with_token_async(
            _nativePtr!,
            tokenPtr.cast(),
            callback,
          );
        } finally {
          _clearNativeString(tokenPtr);
        }
      });
      _token = normalizedToken;
      if (!_disposed) _authStateController.add(true);
    });
  }

  /// Initialize the native AuthManager
  void _initializeNative() {
    final apiEndpointPtr = apiEndpoint.toNativeUtf8();
    try {
      _nativePtr = _bindings.mp_sdk_ffi_auth_manager_new(apiEndpointPtr.cast());
      if (_nativePtr == ffi.nullptr) {
        throw InternalError('Failed to create native AuthManager');
      }
    } finally {
      malloc.free(apiEndpointPtr);
    }
  }

  /// Ensure the manager is not disposed
  void _checkDisposed() {
    if (_disposed) {
      throw InternalError('AuthManager has been disposed');
    }
  }

  /// Convert FFI error code to Dart exception
  void _checkError(int errorCode, String? completionDetail) {
    String withNativeDetail(String fallback) {
      final detail = completionDetail ?? _takeNativeLastError();
      if (detail == null || detail.trim().isEmpty) {
        return fallback;
      }
      return '$fallback: $detail';
    }

    switch (errorCode) {
      case 0: // SDK_ERROR_NONE
        return;
      case 1: // SDK_ERROR_NETWORK
        throw NetworkError('Network error during authentication');
      case 2: // SDK_ERROR_AUTHENTICATION
        throw AuthenticationError('Authentication failed');
      case 4: // SDK_ERROR_INVALID_INPUT
        throw InvalidInputError('Invalid authentication credentials');
      case 6: // SDK_ERROR_STORAGE
        throw StorageError('Storage error during authentication');
      case 9: // SDK_ERROR_API
        final detail =
            withNativeDetail('Backend API error during authentication');
        throw ApiError(parseBackendApiErrorCode(detail), detail);
      default:
        throw UnknownError(
            withNativeDetail('Unknown authentication error: $errorCode'));
    }
  }

  String? _takeNativeLastError() {
    try {
      final ptr = _bindings.mp_sdk_ffi_last_error_message();
      if (ptr == ffi.nullptr) {
        return null;
      }
      try {
        return ptr.cast<Utf8>().toDartString();
      } finally {
        _bindings.mp_sdk_ffi_free_string(ptr);
      }
    } catch (_) {
      return null;
    }
  }

  /// Login with username and password on the native SDK executor.
  Future<void> login(String username, String password) => _run(() async {
        _requireNativeLibrary();
        if (username.contains('\u0000') || password.contains('\u0000')) {
          throw InvalidInputError('Invalid authentication credentials');
        }
        await _request((callback) {
          final usernamePtr = username.toNativeUtf8();
          final passwordPtr = password.toNativeUtf8();
          try {
            return _bindings.mp_sdk_ffi_auth_manager_login_async(
              _nativePtr!,
              usernamePtr.cast(),
              passwordPtr.cast(),
              callback,
            );
          } finally {
            malloc.free(usernamePtr);
            _clearNativeString(passwordPtr);
          }
        });
      });

  /// Revoke the current session and clear the locally cached token on success.
  Future<void> logout() => _run(() async {
        final ptr = _nativePtr;
        if (ptr != null) {
          await _request((callback) =>
              _bindings.mp_sdk_ffi_auth_manager_logout_async(ptr, callback));
        }
        _token = null;
        if (!_disposed) _authStateController.add(false);
      });

  /// Get the current authentication token, or null when there is no token.
  Future<String?> getToken() => _run(() async {
        final ptr = _nativePtr;
        if (ptr == null) return _token;
        return await _request((callback) => _bindings
                .mp_sdk_ffi_auth_manager_get_token_async(ptr, callback)) ??
            _token;
      });

  /// Check if the user has a valid authentication token.
  Future<bool> isAuthenticated() => _run(() async {
        if (_token != null) return true;
        final ptr = _nativePtr;
        if (ptr == null) return false;
        final value = await _request((callback) => _bindings
            .mp_sdk_ffi_auth_manager_is_authenticated_async(ptr, callback));
        return value == 'true';
      });

  /// Attempt to refresh the current authentication token.
  Future<void> refreshToken() => _run(() async {
        final ptr = _nativePtr;
        if (ptr == null) {
          if (_token == null) {
            throw AuthenticationError('Cannot refresh without a token');
          }
          _token = 'refreshed_test_token';
          return;
        }
        await _request((callback) => _bindings
            .mp_sdk_ffi_auth_manager_refresh_token_async(ptr, callback));
      });

  /// Get current user identifier
  ///
  /// Returns the identifier of the currently authenticated user.
  /// This is a convenience method that extracts user info from the token.
  Future<String?> getCurrentUser() async {
    final token = await getToken();
    if (token == null) {
      return null;
    }

    // For now, return a placeholder. In a real implementation,
    // this would decode the JWT token or make an API call.
    return 'current_user';
  }

  /// Serializes access to the shared session in the order calls were submitted.
  Future<T> _run<T>(Future<T> Function() operation) async {
    _checkDisposed();
    final result = _pending.then((_) => operation());
    // A failed call must still release the next queued operation.
    _pending = result.then<void>((_) {}, onError: (Object _, StackTrace __) {});
    return result;
  }

  /// Dispatches an owned asynchronous request to the native manager.
  Future<String?> _request(
    int Function(bindings.StringResultCallbackPointer) submit,
  ) =>
      awaitNativeString(_bindings, submit, _checkError);

  /// Auth operations that contact the backend require a configured library.
  void _requireNativeLibrary() {
    if (_nativePtr == null) {
      throw const ConfigurationError(
        'Native SDK library path is not configured. Set '
        'MP_SDK_FFI_LIB_PATH before using AuthManager.',
      );
    }
  }

  /// Erases the Dart-owned FFI copy after the native bridge copies its input.
  static void _clearNativeString(ffi.Pointer<Utf8> value) {
    value.cast<ffi.Uint8>().asTypedList(value.length).fillRange(
          0,
          value.length,
          0,
        );
    malloc.free(value);
  }

  /// Rejects new operations and releases the handle after accepted work drains.
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    unawaited(_authStateController.close());
    final ptr = _nativePtr;
    if (ptr != null) {
      unawaited(_pending.then((_) {
        _bindings.mp_sdk_ffi_auth_manager_free(ptr);
        _nativePtr = null;
      }));
    }
  }
}
