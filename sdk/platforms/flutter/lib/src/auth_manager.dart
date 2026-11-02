/// Authentication manager for the Owl SDK Flutter plugin
library mp_sdk_flutter.auth_manager;

import 'dart:async';
import 'package:mp_sdk/src/auth.dart' as dart_auth;
import 'library_loader.dart';
import 'exceptions.dart';

/// Manages user authentication and token handling
class AuthManager {
  final String _apiEndpoint;
  String? _token;
  bool _isAuthenticated = false;
  dart_auth.AuthManager? _nativeAuthManager;

  /// Create a new authentication manager
  AuthManager(this._apiEndpoint);

  /// Get the API endpoint
  String get apiEndpoint => _apiEndpoint;

  /// Get the current authentication token
  String? get token => _token;

  /// Native Dart FFI auth manager used by file transfer bindings when present.
  dart_auth.AuthManager? get nativeAuthManager => _nativeAuthManager;

  /// Ensure the native Dart FFI auth manager exists for protocol runtime APIs.
  dart_auth.AuthManager? ensureNativeAuthManager() {
    if (!LibraryLoader.hasSdkSymbols) {
      return null;
    }
    return _nativeAuthManager ??= dart_auth.AuthManager(_apiEndpoint);
  }

  /// Check if the user is currently authenticated
  bool get isAuthenticated => _isAuthenticated && _token != null;

  /// Mark this wrapper authenticated by a configured native protocol runtime.
  ///
  /// This is used when `AUTH_JSON` has already authenticated the lower-level
  /// Dart/FFI protocol runtime for real backend RPCs.
  void markProtocolRuntimeAuthenticated(String token) {
    final normalizedToken = token.trim();
    if (normalizedToken.isEmpty) {
      throw const InvalidInputException(
          'Protocol runtime token cannot be empty');
    }
    _token = normalizedToken;
    _isAuthenticated = true;
  }

  /// Restore a Backend-issued access token through the platform FFI runtime.
  ///
  /// Public Logout must start from the same native auth state that performs the
  /// HTTP request, so this deliberately does not fall back to the mock path.
  Future<void> loginWithToken(String token) async {
    final normalizedToken = token.trim();
    if (normalizedToken.isEmpty) {
      throw const InvalidInputException('Access token cannot be empty');
    }
    if (!LibraryLoader.isLoaded) {
      await LibraryLoader.loadLibrary();
    }
    if (!LibraryLoader.hasSdkSymbols) {
      throw const AuthenticationException(
        'Native SDK runtime is required to restore an access token',
      );
    }

    try {
      final nativeAuth = ensureNativeAuthManager()!;
      await nativeAuth.loginWithToken(normalizedToken);
      _token = await nativeAuth.getToken();
      _isAuthenticated = await nativeAuth.isAuthenticated();
    } catch (error) {
      if (error is SdkException) {
        rethrow;
      }
      throw AuthenticationException('Token login failed: $error', cause: error);
    }
  }

  /// Login with username and password
  ///
  /// Throws [AuthenticationException] if login fails
  Future<void> login(String username, String password) async {
    if (username.isEmpty || password.isEmpty) {
      throw const InvalidInputException(
          'Username and password cannot be empty');
    }

    try {
      if (LibraryLoader.hasSdkSymbols) {
        try {
          final nativeAuth = ensureNativeAuthManager()!;
          await nativeAuth.login(username, password);
          _token = await nativeAuth.getToken();
          _isAuthenticated = await nativeAuth.isAuthenticated();
        } catch (e) {
          if (!_isNativeLibraryUnavailable(e)) {
            rethrow;
          }
          _nativeAuthManager = null;
          await _mockLogin(username, password);
        }
      } else {
        await _mockLogin(username, password);
      }
    } catch (e) {
      if (e is SdkException) {
        rethrow;
      }
      throw AuthenticationException('Login failed: $e', cause: e);
    }
  }

  /// Logout the current user
  ///
  /// Throws [AuthenticationException] if logout fails
  Future<void> logout() async {
    if (!_isAuthenticated) {
      return; // Already logged out
    }

    try {
      if (_nativeAuthManager != null) {
        await _nativeAuthManager!.logout();
      } else {
        await _mockLogout();
      }
      _token = null;
      _isAuthenticated = false;
    } catch (e) {
      if (e is SdkException) {
        rethrow;
      }
      throw AuthenticationException('Logout failed: $e', cause: e);
    }
  }

  /// Refresh the current authentication token
  ///
  /// Throws [AuthenticationException] if refresh fails
  Future<void> refreshToken() async {
    if (!_isAuthenticated) {
      throw const AuthenticationException('Not authenticated. Login first.');
    }

    try {
      if (_nativeAuthManager != null) {
        await _nativeAuthManager!.refreshToken();
        _token = await _nativeAuthManager!.getToken();
        _isAuthenticated = await _nativeAuthManager!.isAuthenticated();
      } else {
        await _mockRefreshToken();
      }
    } catch (e) {
      if (e is SdkException) {
        rethrow;
      }
      throw AuthenticationException('Token refresh failed: $e', cause: e);
    }
  }

  /// Check if the current token is valid
  Future<bool> isTokenValid() async {
    if (!_isAuthenticated || _token == null) {
      return false;
    }

    try {
      if (_nativeAuthManager != null) {
        return await _nativeAuthManager!.isAuthenticated();
      }
      return await _mockIsTokenValid();
    } catch (e) {
      return false;
    }
  }

  /// Get user information for the authenticated user
  Future<Map<String, dynamic>?> getUserInfo() async {
    if (!_isAuthenticated) {
      throw const AuthenticationException('Not authenticated. Login first.');
    }

    try {
      // For now, use a mock implementation
      return await _mockGetUserInfo();
    } catch (e) {
      if (e is SdkException) {
        rethrow;
      }
      throw AuthenticationException('Failed to get user info: $e', cause: e);
    }
  }

  // Mock implementations for the wrapper structure
  // These would be replaced with actual FFI calls to the native library

  Future<void> _mockLogin(String username, String password) async {
    // Simulate network delay
    await Future.delayed(const Duration(milliseconds: 500));

    // Mock authentication logic
    if (username == 'test' && password == 'password') {
      _token = 'mock_token_${DateTime.now().millisecondsSinceEpoch}';
      _isAuthenticated = true;
    } else {
      throw const AuthenticationException('Invalid username or password');
    }
  }

  Future<void> _mockLogout() async {
    // Simulate network delay
    await Future.delayed(const Duration(milliseconds: 200));

    _token = null;
    _isAuthenticated = false;
  }

  Future<void> _mockRefreshToken() async {
    // Simulate network delay
    await Future.delayed(const Duration(milliseconds: 300));

    if (_isAuthenticated) {
      _token = 'refreshed_token_${DateTime.now().millisecondsSinceEpoch}';
    } else {
      throw const AuthenticationException(
          'Cannot refresh token: not authenticated');
    }
  }

  Future<bool> _mockIsTokenValid() async {
    // Simulate network delay
    await Future.delayed(const Duration(milliseconds: 100));

    // Mock token validation (tokens are valid for 1 hour in this mock)
    if (_token != null && _token!.startsWith('mock_token_')) {
      final tokenTime = int.tryParse(_token!.substring('mock_token_'.length));
      if (tokenTime != null) {
        final now = DateTime.now().millisecondsSinceEpoch;
        return (now - tokenTime) < (60 * 60 * 1000); // 1 hour
      }
    }
    return false;
  }

  Future<Map<String, dynamic>?> _mockGetUserInfo() async {
    // Simulate network delay
    await Future.delayed(const Duration(milliseconds: 200));

    if (_isAuthenticated) {
      return {
        'id': 'user_123',
        'username': 'test',
        'email': 'test@example.com',
        'displayName': 'Test User',
        'createdAt':
            DateTime.now().subtract(const Duration(days: 30)).toIso8601String(),
        'lastLoginAt': DateTime.now().toIso8601String(),
      };
    }
    return null;
  }

  bool _isNativeLibraryUnavailable(Object error) {
    final text = error.toString();
    return text.contains('Failed to load') ||
        text.contains('DynamicLibrary.open') ||
        text.contains('no such file') ||
        text.contains('Native library not loaded');
  }

  @override
  String toString() {
    return 'AuthManager(apiEndpoint: $_apiEndpoint, isAuthenticated: $isAuthenticated)';
  }
}
