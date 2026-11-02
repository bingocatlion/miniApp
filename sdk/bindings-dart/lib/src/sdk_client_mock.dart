/// Deprecated guard for the removed mock SDK client.
///
/// This library is not exported by `package:mp_sdk/mp_sdk.dart`.
/// Production apps must use the FFI-backed `src/sdk_client.dart` entrypoint.
library mp_sdk.sdk_client_mock;

import 'types.dart';

const String _removedMockMessage =
    'sdk_client_mock.dart was removed from the production SDK package. '
    'Use package:mp_sdk/mp_sdk.dart with the FFI-backed SdkClient, '
    'or place test doubles under test/support in the consuming application.';

UnsupportedError _removedMockError() => UnsupportedError(_removedMockMessage);

@Deprecated('Use the FFI-backed SdkClient from package:mp_sdk/mp_sdk.dart.')
class SdkClient {
  SdkClient(SdkConfig config) {
    throw _removedMockError();
  }

  SdkConfig get config => throw _removedMockError();

  Future<void> initialize() async => throw _removedMockError();

  Object get authManager => throw _removedMockError();

  Object get fileManager => throw _removedMockError();

  Object get messagingClient => throw _removedMockError();

  bool get isReady => throw _removedMockError();

  bool get isDisposed => throw _removedMockError();

  static String? getVersion() => null;

  static String? getGitSha() => null;

  void shutdown() {}
}

@Deprecated('Use the FFI-backed SdkClientFactory from package:mp_sdk/mp_sdk.dart.')
class SdkClientFactory {
  static Future<SdkClient> createAndInitialize(SdkConfig config) async {
    throw _removedMockError();
  }

  static SdkClient createDefault(String apiEndpoint) {
    throw _removedMockError();
  }
}
