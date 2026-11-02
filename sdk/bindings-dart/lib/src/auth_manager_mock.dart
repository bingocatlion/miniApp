/// Deprecated guard for the removed mock authentication manager.
///
/// This library is not exported by `package:mp_sdk/mp_sdk.dart`.
/// Production and integration tests must use the FFI-backed `auth.dart`.
library mp_sdk.auth_manager_mock;

import 'types.dart';

const String _removedMockMessage =
    'auth_manager_mock.dart was removed from the production SDK package. '
    'Use package:mp_sdk/mp_sdk.dart with the FFI-backed AuthManager, '
    'or place test doubles under test/support in the consuming application.';

UnsupportedError _removedMockError() => UnsupportedError(_removedMockMessage);

@Deprecated('Use the FFI-backed AuthManager from package:mp_sdk/mp_sdk.dart.')
class AuthManager {
  AuthManager(SdkConfig config) {
    throw _removedMockError();
  }

  Future<void> initialize() async => throw _removedMockError();

  Stream<bool> get authStateStream => throw _removedMockError();

  Future<void> login(String username, String password) async =>
      throw _removedMockError();

  Future<void> logout() async => throw _removedMockError();

  String? get token => throw _removedMockError();

  Object? get currentToken => throw _removedMockError();

  bool get isAuthenticated => throw _removedMockError();

  Future<void> refreshToken() async => throw _removedMockError();

  bool get needsRefresh => throw _removedMockError();

  Future<void> autoRefreshIfNeeded() async => throw _removedMockError();

  void dispose() {}
}
