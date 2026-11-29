import 'dart:io';

import 'package:mp_sdk/mp_sdk.dart';
import 'package:test/test.dart';

void main() {
  test('native SDK sync leaves the owning Dart isolate available', () async {
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    final storage = await Directory.systemTemp.createTemp('mp-sdk-protocol-');
    addTearDown(() => storage.delete(recursive: true));
    final sdk = SdkClient(SdkConfig(
      apiEndpoint: 'http://127.0.0.1:${server.port}',
      storagePath: storage.path,
      preferredStorageBackend: StorageBackendType.memory,
    ));
    addTearDown(sdk.shutdown);

    var upgradeRequests = 0;
    server.listen((request) async {
      expect(request.headers.value(HttpHeaders.upgradeHeader), 'websocket');
      upgradeRequests++;
      request.response.statusCode = HttpStatus.forbidden;
      await request.response.close();
    });

    await sdk.initialize();
    await sdk.setUpdateListener((_) {});
    final configured = sdk.configureProtocolRuntimeWithStorage(
      userId: '11',
      accessToken: 'AUTH_JSON:{}',
      serverUrl: 'ws://127.0.0.1:${server.port}/ws',
    );
    final initialMetrics = sdk.getE2eeMetricsSnapshot();
    await configured;
    expect((await initialMetrics).e2eeSyncBatchTotal, 0);
    await expectLater(
      sdk.triggerUpdatesSyncOnce(),
      throwsA(isA<NetworkError>().having(
        (error) => error.toString(),
        'detail',
        contains('403'),
      )),
    );
    expect(upgradeRequests, 1);
    expect(await sdk.drainFileRuntimeDiagnostics(), isEmpty);
    await expectLater(
      sdk.configureProtocolRuntimeWithStorage(
        userId: '11',
        accessToken: 'AUTH_JSON_PTS_TOTAL_LIMIT:0:{}',
      ),
      throwsA(isA<InvalidInputError>().having(
        (error) => error.toString(),
        'detail',
        contains('must be positive'),
      )),
    );
    expect((await sdk.getE2eeMetricsSnapshot()).decryptFailureTotal, 0);
    await sdk.clearUpdateListener();
  }, skip: !LibraryLoader.hasExplicitLibraryPath);

  test('native P2P mailbox reports the paused SDK state asynchronously',
      () async {
    final storage = await Directory.systemTemp.createTemp('mp-sdk-mailbox-');
    addTearDown(() => storage.delete(recursive: true));
    final sdk = SdkClient(SdkConfig(
      apiEndpoint: 'http://127.0.0.1:1',
      storagePath: storage.path,
      preferredStorageBackend: StorageBackendType.memory,
    ));
    addTearDown(sdk.shutdown);
    await sdk.initialize();
    await sdk.onAppBackground();
    await expectLater(
      sdk.syncP2pMailboxOnce(accountId: 11, deviceId: 1, nowMs: 42),
      throwsA(isA<OperationCancelledError>()),
    );
  },
      skip: !LibraryLoader.hasExplicitLibraryPath ||
          Platform.environment['MP_TEST_DART_P2P'] != '1');
}
