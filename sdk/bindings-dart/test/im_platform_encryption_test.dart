import 'package:mp_sdk/mp_sdk.dart';
import 'package:test/test.dart';

void main() {
  test('platform IM rejects E2EE before loading native code or signing',
      () async {
    var signCalls = 0;
    await expectLater(
      ImClient.fromPlatform(
        authOrigin: 'https://auth.example.test',
        wireAppRef: 'app_test',
        deviceSession: 'mpdv_test',
        noisePrivateKey: const [],
        signDeviceProof: (_) {
          signCalls++;
          return List<int>.filled(64, 0);
        },
        encryption: ImEncryption.e2ee,
      ),
      throwsA(isA<ApiError>().having((error) => error.code, 'code', 9012)),
    );
    expect(signCalls, 0);
  });
}
