import 'dart:io';
import 'dart:typed_data';

import 'package:test/test.dart';
import 'package:mp_sdk/mp_sdk.dart';

const _libraryPath = String.fromEnvironment('MP_SDK_FFI_LIB_PATH');
const _baseUrl = String.fromEnvironment(
  'SDK_BACKEND_BASE_URL',
  defaultValue: 'http://127.0.0.1:8080',
);
const _username = String.fromEnvironment(
  'E2E_TEST_USERNAME',
  defaultValue: 'testuser2',
);
const _password = String.fromEnvironment(
  'E2E_TEST_PASSWORD',
  defaultValue: 'test123',
);

void main() {
  test('Dart FFI FileManager queue roundtrips against real backend', () async {
    final libraryPath = _runtimeConfig(
      'MP_SDK_FFI_LIB_PATH',
      _libraryPath,
    );
    if (libraryPath.isEmpty) {
      markTestSkipped('MP_SDK_FFI_LIB_PATH is not set');
      return;
    }
    expect(File(libraryPath).existsSync(), isTrue);

    final baseUrl = _runtimeConfig('SDK_BACKEND_BASE_URL', _baseUrl);
    final username = _runtimeConfig('E2E_TEST_USERNAME', _username);
    final password = _runtimeConfig('E2E_TEST_PASSWORD', _password);

    final auth = AuthManager(baseUrl);
    final fileClient = FileClient(baseUrl, auth, appId: 1);
    expect(await fileClient.appId(), 1);
    final manager = FileManager(fileClient);
    final dir = await Directory.systemTemp.createTemp('mp-dart-file-e2e-');

    try {
      await auth.login(username, password);
      await manager.setUploadConcurrency(2);
      await manager.setDownloadConcurrency(2);

      final bytes = Uint8List.fromList(
        List<int>.generate(128 * 1024, (index) => index % 251),
      );

      await manager.pauseAllUploads();
      final pausedUpload = await manager.enqueueUploadFile(
        bytes,
        'dart-paused-upload.bin',
      );
      expect(pausedUpload.status, FileTransferStatus.pending);
      await manager.resumeAllUploads();

      final completedUpload = await _waitForStatus(
        manager,
        pausedUpload.taskId,
        FileTransferStatus.completed,
      );
      expect(completedUpload.fileId, isNotEmpty);

      await manager.pauseAllDownloads();
      final downloadPath = '${dir.path}/dart-download.bin';
      final pausedDownload = await manager.enqueueDownloadFileToPath(
        completedUpload.fileId!,
        downloadPath,
      );
      expect(pausedDownload.status, FileTransferStatus.pending);
      await manager.resumeAllDownloads();

      await _waitForStatus(
        manager,
        pausedDownload.taskId,
        FileTransferStatus.completed,
      );
      expect(await File(downloadPath).readAsBytes(), bytes);
    } finally {
      manager.dispose();
      fileClient.dispose();
      auth.dispose();
      await dir.delete(recursive: true);
    }
  }, timeout: const Timeout(Duration(minutes: 3)));
}

String _runtimeConfig(String key, String defineValue) {
  if (defineValue.isNotEmpty) {
    return defineValue;
  }
  return Platform.environment[key]?.trim() ?? '';
}

Future<FileTransferTask> _waitForStatus(
  FileManager manager,
  String taskId,
  FileTransferStatus expected,
) async {
  final deadline = DateTime.now().add(const Duration(seconds: 45));
  while (DateTime.now().isBefore(deadline)) {
    final task = await manager.getTransferTask(taskId);
    if (task.status == expected) {
      return task;
    }
    if (task.status == FileTransferStatus.failed) {
      fail('task $taskId failed: ${task.errorMessage}');
    }
    await Future<void>.delayed(const Duration(milliseconds: 100));
  }
  final task = await manager.getTransferTask(taskId);
  fail('task $taskId did not reach $expected; last status was ${task.status}');
}
