import 'dart:ffi' as ffi;
import 'package:ffi/ffi.dart';

import 'bindings.dart' as bindings;
import 'error.dart';
import 'library_loader.dart';

/// Enhanced authentication manager with proper FFI integration
/// 
/// This is a simplified version that demonstrates the key concepts
/// without the complex isolate usage that was causing compilation issues.
class EnhancedAuthManager {
  /// API endpoint
  final String apiEndpoint;
  
  /// Native FFI pointer to the AuthManager
  ffi.Pointer<bindings.AuthManager>? _nativePtr;
  
  /// FFI bindings instance
  late final bindings.MpSdkBindings _bindings;
  
  /// Whether this instance has been disposed
  bool _disposed = false;

  /// Create a new enhanced authentication manager
  EnhancedAuthManager(this.apiEndpoint) {
    if (!LibraryLoader.hasExplicitLibraryPath) {
      return;
    }
    _bindings = bindings.MpSdkBindings(LibraryLoader.library);
    _initializeNative();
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
  void _checkError(int errorCode) {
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
      default:
        throw UnknownError('Unknown authentication error: $errorCode');
    }
  }

  /// Login with username and password (synchronous version for demo)
  /// 
  /// In a production implementation, this would be async and use isolates.
  void loginSync(String username, String password) {
    _checkDisposed();
    if (!LibraryLoader.hasExplicitLibraryPath) {
      throw AuthenticationError('Native SDK library path is not configured');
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
  }

  /// Logout and clear tokens (synchronous version for demo)
  void logoutSync() {
    _checkDisposed();
    if (!LibraryLoader.hasExplicitLibraryPath) {
      return;
    }
    
    final result = _bindings.mp_sdk_ffi_auth_manager_logout(_nativePtr!);
    _checkError(result);
  }

  /// Get the current authentication token (synchronous version for demo)
  String? getTokenSync() {
    _checkDisposed();
    if (!LibraryLoader.hasExplicitLibraryPath) {
      return null;
    }
    
    final tokenPtr = _bindings.mp_sdk_ffi_auth_manager_get_token(_nativePtr!);
    
    if (tokenPtr == ffi.nullptr) {
      return null;
    }
    
    try {
      return tokenPtr.cast<Utf8>().toDartString();
    } finally {
      // Free the string returned by the native library
      _bindings.mp_sdk_ffi_free_string(tokenPtr);
    }
  }

  /// Check if the user is authenticated (synchronous version for demo)
  bool isAuthenticatedSync() {
    _checkDisposed();
    if (!LibraryLoader.hasExplicitLibraryPath) {
      return false;
    }
    
    return _bindings.mp_sdk_ffi_auth_manager_is_authenticated(_nativePtr!);
  }

  /// Refresh the authentication token (synchronous version for demo)
  void refreshTokenSync() {
    _checkDisposed();
    if (!LibraryLoader.hasExplicitLibraryPath) {
      return;
    }
    
    final result = _bindings.mp_sdk_ffi_auth_manager_refresh_token(_nativePtr!);
    _checkError(result);
  }

  /// Get current user identifier
  String? getCurrentUserSync() {
    final token = getTokenSync();
    if (token == null) {
      return null;
    }
    
    // For demo purposes, return a placeholder
    return 'current_user';
  }
  
  /// Dispose of native resources
  void dispose() {
    if (_disposed) {
      return;
    }
    
    if (_nativePtr != null && _nativePtr != ffi.nullptr) {
      _bindings.mp_sdk_ffi_auth_manager_free(_nativePtr!);
      _nativePtr = null;
    }
    
    _disposed = true;
  }
}
