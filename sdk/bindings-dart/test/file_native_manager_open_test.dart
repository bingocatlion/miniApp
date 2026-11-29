import 'package:mp_sdk/mp_sdk.dart';
import 'package:test/test.dart';

void main() {
  test('native file manager opens asynchronously and shares its file client',
      () async {
    const endpoint = 'http://127.0.0.1:1';
    final auth = AuthManager(endpoint);
    addTearDown(auth.dispose);
    final file = FileClient(endpoint, auth, appId: 73416);
    addTearDown(file.dispose);
    final manager = FileManager(file);
    addTearDown(manager.dispose);

    final cacheSize = manager.getCacheSize();
    await manager.ready;
    expect(await file.appId(), 73416);
    expect(await cacheSize, greaterThanOrEqualTo(0));
    expect(await manager.drainFileRuntimeDiagnostics(), isEmpty);
    file.dispose();
    expect(await manager.listTransferTasks(), isA<List<FileTransferTask>>());
  }, skip: !LibraryLoader.hasExplicitLibraryPath);

  test('disposing a file manager while opening releases its eventual handle',
      () async {
    const endpoint = 'http://127.0.0.1:1';
    final auth = AuthManager(endpoint);
    addTearDown(auth.dispose);
    final file = FileClient(endpoint, auth, appId: 73417);
    addTearDown(file.dispose);
    final manager = FileManager(file);
    final nativeCompletion = manager.ready;
    manager.dispose();
    file.dispose();
    await nativeCompletion;
    await expectLater(manager.getCacheSize(), throwsA(isA<InternalError>()));
  }, skip: !LibraryLoader.hasExplicitLibraryPath);
}
