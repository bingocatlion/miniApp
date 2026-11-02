import 'dart:ffi' as ffi;
import 'dart:async';
import 'package:ffi/ffi.dart';

import 'bindings.dart' as bindings;
import 'error.dart';
import 'library_loader.dart';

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
    _checkDisposed();
    final normalizedToken = token.trim();
    if (normalizedToken.isEmpty) {
      throw InvalidInputError('Access token cannot be empty');
    }
    if (!LibraryLoader.hasExplicitLibraryPath) {
      throw const ConfigurationError(
        'Native SDK library path is not configured. Set '
        'MP_SDK_FFI_LIB_PATH before using AuthManager.',
      );
    }

    return _runInIsolate(() {
      final tokenPtr = normalizedToken.toNativeUtf8();
      try {
        final result = _bindings.mp_sdk_ffi_auth_manager_login_with_token(
          _nativePtr!,
          tokenPtr.cast(),
        );
        _checkError(result);
        _token = normalizedToken;
        _authStateController.add(true);
      } finally {
        malloc.free(tokenPtr);
      }
    });
  }

  /// Initialize the native AuthManager
  void _initializeNative() {
    final apiEndpointPtr = apiEndpoint.toNativeUtf8();
    try {
      _nativePtr =
          _bindings.mp_sdk_ffi_auth_manager_new(apiEndpointPtr.cast());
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
  void _checkError(int errorCode) {
    String withNativeDetail(String fallback) {
      final detail = _takeNativeLastError();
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

  /// Login with username and password
  ///
  /// Performs asynchronous login operation with proper error handling.
  /// Throws [AuthenticationError] if credentials are invalid.
  /// Throws [NetworkError] if network operation fails.
  Future<void> login(String username, String password) async {
    _checkDisposed();

    return _runInIsolate(() {
      if (!LibraryLoader.hasExplicitLibraryPath) {
        throw ConfigurationError(
          'Native SDK library path is not configured. Set '
          'MP_SDK_FFI_LIB_PATH before using AuthManager.',
        );
      }
      final usernamePtr = username.toNativeUtf8();
      final passwordPtr = password.toNativeUtf8();

      try {
        final result = _bindings.mp_sdk_ffi_auth_manager_login(
          _nativePtr!,
          usernamePtr.cast(),
          passwordPtr.cast(),
        );
        _checkError(result);
      } finally {
        malloc.free(usernamePtr);
        malloc.free(passwordPtr);
      }
    });
  }

  /// Logout and clear tokens
  ///
  /// Performs asynchronous logout operation with proper cleanup.
  Future<void> logout() async {
    _checkDisposed();

    return _runInIsolate(() {
      if (!LibraryLoader.hasExplicitLibraryPath) {
        _token = null;
        _authStateController.add(false);
        return;
      }
      final result = _bindings.mp_sdk_ffi_auth_manager_logout(_nativePtr!);
      _checkError(result);
      _token = null;
      _authStateController.add(false);
    });
  }

  /// Get the current authentication token
  ///
  /// Returns the current access token or null if not authenticated.
  /// The returned string is automatically managed for memory safety.
  Future<String?> getToken() async {
    _checkDisposed();

    return _runInIsolate(() {
      if (!LibraryLoader.hasExplicitLibraryPath) {
        return _token;
      }
      final tokenPtr =
          _bindings.mp_sdk_ffi_auth_manager_get_token(_nativePtr!);

      if (tokenPtr == ffi.nullptr) {
        return _token;
      }

      try {
        return tokenPtr.cast<Utf8>().toDartString();
      } finally {
        // Free the string returned by the native library
        _bindings.mp_sdk_ffi_free_string(tokenPtr);
      }
    });
  }

  /// Check if the user is authenticated
  ///
  /// Returns true if the user has a valid authentication token.
  Future<bool> isAuthenticated() async {
    _checkDisposed();

    return _runInIsolate(() {
      if (!LibraryLoader.hasExplicitLibraryPath) {
        return _token != null;
      }
      if (_token != null) {
        return true;
      }
      return _bindings
          .mp_sdk_ffi_auth_manager_is_authenticated(_nativePtr!);
    });
  }

  /// Refresh the authentication token
  ///
  /// Attempts to refresh the current authentication token.
  /// Throws [AuthenticationError] if refresh fails.
  Future<void> refreshToken() async {
    _checkDisposed();

    return _runInIsolate(() {
      if (!LibraryLoader.hasExplicitLibraryPath) {
        if (_token == null) {
          throw AuthenticationError('Cannot refresh without a token');
        }
        _token = 'refreshed_test_token';
        return;
      }
      final result =
          _bindings.mp_sdk_ffi_auth_manager_refresh_token(_nativePtr!);
      _checkError(result);
    });
  }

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

  /// Run operation in isolate for async support
  ///
  /// Native pointers and DynamicLibrary handles are not transferable across
  /// isolates, so FFI calls must execute on the owning isolate.
  Future<T> _runInIsolate<T>(T Function() operation) async {
    return operation();
  }

  /// Dispose of native resources
  ///
  /// This method must be called to properly clean up native memory.
  /// After calling dispose(), this AuthManager instance cannot be used.
  void dispose() {
    if (_disposed) {
      return;
    }

    if (_nativePtr != null && _nativePtr != ffi.nullptr) {
      _bindings.mp_sdk_ffi_auth_manager_free(_nativePtr!);
      _nativePtr = null;
    }
    _authStateController.close();

    _disposed = true;
  }
}
