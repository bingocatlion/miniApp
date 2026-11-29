import 'auth.dart';

/// Authentication wrapper used by the enhanced FFI demonstration.
class EnhancedAuthManager extends AuthManager {
  /// Uses the same native async session operations as the public manager.
  EnhancedAuthManager(super.apiEndpoint);
}
