import 'dart:io';

import 'package:mp_sdk/mp_sdk.dart';
import 'package:test/test.dart';

void main() {
  test('legacy messaging opens storage and reads diagnostics asynchronously',
      () async {
    final storage = await Directory.systemTemp.createTemp('mp-sdk-legacy-open-');
    addTearDown(() => storage.delete(recursive: true));
    const endpoint = 'http://127.0.0.1:1';
    final auth = AuthManager(endpoint);
    addTearDown(auth.dispose);
    final client = MessagingClient(
      endpoint,
      auth,
      preferredStorageBackend: StorageBackendType.sqlite,
      storagePath: storage.path,
    );
    addTearDown(client.dispose);

    final backend = client.getUpdatesStorageBackendName();
    final holeMetrics = client.getHoleMetricsSnapshot();
    final e2eeMetrics = client.getE2eeMetricsSnapshot();
    await client.ready;
    expect(await backend, 'rusqlite');
    expect((await holeMetrics).historyFetchTotal, 0);
    expect((await e2eeMetrics).decryptFailureTotal, 0);
    await client.setUpdateListener((_) {});
    await client.clearUpdateListener();
    await client.disconnect();
    expect(client.connectionState, ConnectionState.disconnected);
  }, skip: !LibraryLoader.hasExplicitLibraryPath);

  test('legacy storage startup reports typed errors and supports disposal',
      () async {
    final storage = await Directory.systemTemp.createTemp('mp-sdk-legacy-bad-');
    addTearDown(() => storage.delete(recursive: true));
    final occupied = await File('${storage.path}/file').writeAsString('fixture');
    const endpoint = 'http://127.0.0.1:1';
    final auth = AuthManager(endpoint);
    addTearDown(auth.dispose);
    final invalid = MessagingClient(endpoint, auth, storagePath: occupied.path);
    addTearDown(invalid.dispose);
    await expectLater(
      invalid.ready,
      throwsA(isA<InvalidInputError>().having(
        (error) => error.toString(),
        'detail',
        contains('directory'),
      )),
    );
    final pending = MessagingClient(
      endpoint,
      auth,
      preferredStorageBackend: StorageBackendType.memory,
    );
    final finished = pending.ready;
    pending.dispose();
    await finished;
    await expectLater(
      pending.getHoleMetricsSnapshot(),
      throwsA(isA<InternalError>()),
    );
  }, skip: !LibraryLoader.hasExplicitLibraryPath);
}
