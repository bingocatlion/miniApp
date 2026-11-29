import 'dart:io';
import 'dart:typed_data';

import 'package:mp_sdk/mp_sdk.dart';
import 'package:test/test.dart';

void main() {
  test('native KV preserves queued binary writes and isolates SQLite apps',
      () async {
    final storage = await Directory.systemTemp.createTemp('mp-sdk-kv-');
    addTearDown(() => storage.delete(recursive: true));

    SdkClient create(int appId) {
      final sdk = SdkClient(SdkConfig(
        appId: appId,
        apiEndpoint: 'http://127.0.0.1:1',
        storagePath: storage.path,
        preferredStorageBackend: StorageBackendType.sqlite,
      ));
      addTearDown(sdk.shutdown);
      return sdk;
    }

    const key = 'fixture-数据';
    final sdk = create(101);
    final initialization = sdk.initialize();
    await initialization;
    final product = sdk.product;
    final bytes = Uint8List.fromList([0, 255, 128, 0, 21]);
    final write = product.kvSet(key, bytes);
    bytes.fillRange(0, bytes.length, 3);
    final read = product.kvGet(key);
    final closed = sdk.shutdown();
    await write;
    expect(await read, [0, 255, 128, 0, 21]);
    await closed;

    final otherApp = create(202);
    await otherApp.initialize();
    expect(await otherApp.product.kvGet(key), isNull);
    await otherApp.shutdown();

    final reopened = create(101);
    await reopened.initialize();
    expect(await reopened.kvGet(key), [0, 255, 128, 0, 21]);
    await expectLater(
      reopened.kvDelete('$key\u0000suffix'),
      throwsA(isA<InvalidInputError>()),
    );
    expect(await reopened.kvGet(key), [0, 255, 128, 0, 21]);
    await reopened.kvDelete(key);
    expect(await reopened.kvGet(key), isNull);
    await reopened.kvSet(key, Uint8List(0));
    expect(await reopened.kvGet(key), isNull);
    await reopened.onAppBackground();
    await expectLater(
        reopened.kvGet(key), throwsA(isA<OperationCancelledError>()));
  }, skip: !LibraryLoader.hasExplicitLibraryPath);

  test('native pending request snapshots resolve through the product facade',
      () async {
    final storage = await Directory.systemTemp.createTemp('mp-sdk-pending-');
    addTearDown(() => storage.delete(recursive: true));
    final sdk = SdkClient(SdkConfig(
      apiEndpoint: 'http://127.0.0.1:1',
      storagePath: storage.path,
      preferredStorageBackend: StorageBackendType.memory,
    ));
    addTearDown(sdk.shutdown);
    await sdk.initialize();
    final product = sdk.product;
    expect(await product.pendingUpdateRequestCount(), 0);
    expect(await product.pendingUpdateRequests(), isEmpty);
    expect(await product.retryFailedUpdateRequests(), 0);
    await sdk.onAppBackground();
    expect(await product.pendingUpdateRequestCount(), 0);
    await expectLater(product.pendingUpdateRequests(),
        throwsA(isA<OperationCancelledError>()));
  }, skip: !LibraryLoader.hasExplicitLibraryPath);
}
