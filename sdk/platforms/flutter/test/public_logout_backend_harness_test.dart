import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:mp_sdk_flutter/mp_sdk_flutter.dart';

String requiredEnvironment(String key) {
  final value = Platform.environment[key];
  if (value == null || value.trim().isEmpty) {
    throw StateError('missing required env var: $key');
  }
  return value;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('preserves token on 503 and clears it after public backend logout',
      () async {
    final mode = requiredEnvironment('SMOKE_MODE');
    expect(<String>['public_logout_503', 'public_logout_success'], contains(mode));

    final accessToken = requiredEnvironment('AUTH_ACCESS_TOKEN');
    final authManager = AuthManager(requiredEnvironment('FLUTTER_API_ENDPOINT'));
    await authManager.loginWithToken(accessToken);
    expect(authManager.token, accessToken);

    if (mode == 'public_logout_503') {
      await expectLater(authManager.logout(), throwsA(isA<SdkException>()));
      expect(authManager.token, accessToken);
      return;
    }

    await authManager.logout();
    expect(authManager.token, isNull);
  });
}
