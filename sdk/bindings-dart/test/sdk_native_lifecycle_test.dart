import 'dart:async';
import 'dart:io';

import 'package:mp_sdk/mp_sdk.dart';
import 'package:test/test.dart';

void main() {
  test('native lifecycle transitions settle in submission order', () async {
    final storage = await Directory.systemTemp.createTemp('mp-sdk-lifecycle-');
    addTearDown(() => storage.delete(recursive: true));
    final sdk = SdkClient(
      SdkConfig(apiEndpoint: 'http://127.0.0.1:1', storagePath: storage.path),
    );
    addTearDown(sdk.shutdown);

    final first = sdk.initialize();
    final second = sdk.initialize();
    expect(sdk.isReady, isFalse);
    final background = sdk.onAppBackground();
    final paused = sdk.lifecycleState;
    final foreground = sdk.onAppForeground();

    await Future.wait([first, second, background, foreground]);
    expect(await paused, 'soft_paused');
    expect(await sdk.lifecycleState, 'active');
    expect(sdk.isReady, isTrue);

    final finalBackground = sdk.onAppBackground();
    final closed = sdk.updatesStream.isEmpty;
    final shutdown = sdk.shutdown();
    expect(sdk.isDisposed, isTrue);
    expect(sdk.isReady, isFalse);
    expect(sdk.shutdown(), same(shutdown));
    await finalBackground;
    await shutdown;
    expect(await closed, isTrue);
    await expectLater(sdk.initialize(), throwsStateError);
  }, skip: !LibraryLoader.hasExplicitLibraryPath);

  test('native hard pause drops readiness and foreground restores it',
      () async {
    final storage = await Directory.systemTemp.createTemp('mp-sdk-hard-pause-');
    addTearDown(() => storage.delete(recursive: true));
    final sdk = SdkClient(
      SdkConfig(apiEndpoint: 'http://127.0.0.1:1', storagePath: storage.path),
    );
    addTearDown(sdk.shutdown);
    await sdk.initialize();
    final set = sdk.setUpdateListener((_) {});
    final replace = sdk.setUpdateListener((_) {});
    await Future.wait([set, replace]);
    await sdk.onAppBackground();
    expect(sdk.isReady, isTrue);

    await Future.doWhile(() async {
      if (await sdk.lifecycleState == 'hard_paused') return false;
      await Future<void>.delayed(const Duration(milliseconds: 100));
      return true;
    }).timeout(const Duration(seconds: 23));
    expect(sdk.isReady, isFalse);
    await sdk.clearUpdateListener();
    await sdk.onAppForeground();
    expect(await sdk.lifecycleState, 'active');
    expect(sdk.isReady, isTrue);
    await sdk.setUpdateListener((_) {});
    await sdk.shutdown();
    await sdk.clearUpdateListener();
  }, skip: !LibraryLoader.hasExplicitLibraryPath);
}
