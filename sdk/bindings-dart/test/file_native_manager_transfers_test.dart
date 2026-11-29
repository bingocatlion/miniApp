import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:mp_sdk/mp_sdk.dart';
import 'package:test/test.dart';

void main() {
  test('native file manager transfers retain their original app and lifetime',
      () async {
    expect(
      LibraryLoader.library.providesSymbol(
          'mp_sdk_ffi_file_manager_probe_cached_file_json_async'),
      isTrue,
    );
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    final endpoint = 'http://127.0.0.1:${server.port}';
    final auth = AuthManager(endpoint);
    addTearDown(auth.dispose);
    final file = FileClient(endpoint, auth, appId: 73419);
    addTearDown(file.dispose);
    final manager = FileManager(file);
    addTearDown(manager.dispose);
    await file.setAppId(73420);
    final started = Completer<void>();
    final respond = Completer<void>();
    final fixtureBytes = [0, 255, 128, 17, 0];
    final transferId = 'download-${server.port}';
    final uploadedId = 'uploaded-${server.port}';

    server.listen((request) async {
      final response = request.response;
      switch (request.uri.path) {
        case '/api/v1/auth/login':
          await request.drain<void>();
          response.headers.contentType = ContentType.json;
          response.write(jsonEncode({
            'access_token': 'loopback-manager-access',
            'user_id': 55,
          }));
        case '/api/v1/files/upload':
          expect(request.headers.value('x-app-id'), '73419');
          final content = await request.expand((chunk) => chunk).toList();
          expect(latin1.decode(content), contains(latin1.decode(fixtureBytes)));
          response.headers.contentType = ContentType.json;
          response.write(jsonEncode({'file_id': uploadedId}));
        case final path when path == '/api/v1/files/$transferId/download':
          expect(request.headers.value('x-app-id'), '73419');
          started.complete();
          await respond.future;
          response.headers.contentType = ContentType.binary;
          response.add(fixtureBytes);
        case final path
            when path == '/api/v1/files/$uploadedId/info' ||
                path == '/api/v1/files/$transferId/info':
          expect(request.headers.value('x-app-id'), '73419');
          response.headers.contentType = ContentType.json;
          response.write(jsonEncode({'mime_type': 'application/octet-stream'}));
        default:
          fail('Unexpected file manager request ${request.uri.path}');
      }
      await response.close();
    });

    await auth.login('fixture-user', 'fixture-password');
    final input = Uint8List.fromList(fixtureBytes);
    final upload = manager.uploadLargeFile(input, 'fixture.bin');
    input.fillRange(0, input.length, 2);
    expect(await upload, uploadedId);
    final prepared = jsonDecode(await manager.prepareLocalFileFromBytesJson(
      Uint8List.fromList(fixtureBytes),
      'fixture-local.bin',
      mimeType: 'application/octet-stream',
    )) as Map<String, dynamic>;
    expect(await File(prepared['local_path'] as String).readAsBytes(),
        fixtureBytes);
    final saved = jsonDecode(await manager.uploadCachedFileJson(
      prepared['file_id'] as String,
    )) as Map<String, dynamic>;
    expect(saved['server_file_id'], uploadedId);
    final combined = jsonDecode(await manager.prepareAndUploadFileFromBytesJson(
      Uint8List.fromList(fixtureBytes),
      'combined.bin',
    )) as Map<String, dynamic>;
    expect(combined['server_file_id'], uploadedId);
    final cached = await manager.probeCachedFile(uploadedId);
    expect(cached?.size, fixtureBytes.length);
    final hit = await manager.getOrDownloadCachedFile(uploadedId);
    expect(hit.cacheHit, isTrue);
    final variant = await manager.getOrDownloadCachedVariant(
      uploadedId,
      const FileVariantSpec.original(),
    );
    expect(variant.localPath, hit.localPath);
    final fileLease = jsonDecode(await manager.getOrPrepareFileJson(uploadedId))
        as Map<String, dynamic>;
    expect(await File(fileLease['local_path'] as String).readAsBytes(),
        fixtureBytes);
    await manager.releaseUsableFile(fileLease['handle_id'] as String);
    final media = jsonDecode(await manager.getOrPrepareMediaJson(uploadedId))
        as Map<String, dynamic>;
    expect(media['primary_file_id'], uploadedId);
    final primary = media['primary'] as Map<String, dynamic>;
    await manager.releaseUsableFile(primary['handle_id'] as String);
    expect(jsonDecode(await manager.probeCachedMediaJson(uploadedId)),
        isA<Map<String, dynamic>>());
    expect(
        await manager.reconcileCacheIndex(), isA<FileCacheReconcileReport>());
    await manager.removeCachedVariant(
        uploadedId, const FileVariantSpec.original());
    await manager.removeCachedFileFamily(uploadedId);
    expect(await manager.probeCachedFile(uploadedId), isNull);
    await manager.prepareLocalFileFromBytesJson(
        Uint8List.fromList(fixtureBytes), 'fixture-to-clear.bin');
    expect(await manager.getCacheSize(), greaterThan(0));
    await manager.clearCache();
    expect(await manager.getCacheSize(), 0);
    final progress = <(int, int)>[];
    final download = manager.downloadFile(
      transferId,
      progressCallback: (current, total) => progress.add((current, total)),
    );
    await started.future;
    manager.dispose();
    file.dispose();
    respond.complete();
    expect(await download, fixtureBytes);
    expect(progress, [(fixtureBytes.length, fixtureBytes.length)]);
  }, skip: !LibraryLoader.hasExplicitLibraryPath);

  test('native enqueue callbacks return durable transfer task snapshots',
      () async {
    expect(
      LibraryLoader.library
          .providesSymbol('mp_sdk_ffi_file_manager_pause_transfer_async'),
      isTrue,
    );
    const endpoint = 'http://127.0.0.1:1';
    final storage = await Directory.systemTemp.createTemp('mp-sdk-file-queue-');
    addTearDown(() => storage.delete(recursive: true));
    final auth = AuthManager(endpoint);
    addTearDown(auth.dispose);
    final file = FileClient(endpoint, auth, appId: 73421);
    addTearDown(file.dispose);
    final manager = FileManager(file);
    addTearDown(manager.dispose);
    await manager.setUploadConcurrency(2);
    await manager.setDownloadConcurrency(2);
    await expectLater(
        manager.setUploadConcurrency(0), throwsA(isA<InvalidInputError>()));
    await manager.pauseAllUploads();
    await manager.pauseAllDownloads();
    final bytes = Uint8List.fromList([1, 0, 2]);
    final path = '${storage.path}/target.bin';

    final upload = await manager.enqueueUploadFile(bytes, 'queued.bin');
    final download = await manager.enqueueDownloadFile('remote-cache');
    final local = await manager.enqueueDownloadFileToPath('remote-path', path);
    expect(upload.totalBytes, bytes.length);
    expect(upload.filename, 'queued.bin');
    expect(download.fileId, 'remote-cache');
    expect(local.fileId, 'remote-path');
    expect(local.localPath, path);

    await manager.pauseTransfer(upload.taskId);
    final paused = await manager.listTransferTasks(
      kind: FileTransferKind.upload,
      status: FileTransferStatus.paused,
    );
    expect(paused.map((task) => task.taskId), contains(upload.taskId));
    await manager.resumeTransfer(upload.taskId);
    expect((await manager.getTransferTask(upload.taskId)).status,
        FileTransferStatus.pending);
    await manager.cancelTransfer(upload.taskId);
    expect((await manager.getTransferTask(upload.taskId)).status,
        FileTransferStatus.cancelled);
    await manager.retryTransfer(upload.taskId);
    expect((await manager.getTransferTask(upload.taskId)).status,
        FileTransferStatus.pending);

    for (final task in [upload, download, local]) {
      expect((await manager.getTransferTask(task.taskId)).taskId, task.taskId);
      await manager.removeTransfer(task.taskId);
    }
    await manager.resumeAllUploads();
    await manager.resumeAllDownloads();
  }, skip: !LibraryLoader.hasExplicitLibraryPath);

  test('native file send record callbacks keep filtering and counts', () async {
    expect(
      LibraryLoader.library.providesSymbol(
          'mp_sdk_ffi_file_manager_record_file_send_json_async'),
      isTrue,
    );
    const endpoint = 'http://127.0.0.1:1';
    final auth = AuthManager(endpoint);
    addTearDown(auth.dispose);
    final file = FileClient(endpoint, auth, appId: 73422);
    addTearDown(file.dispose);
    final manager = FileManager(file);
    addTearDown(manager.dispose);
    final key = 'send-file-${DateTime.now().microsecondsSinceEpoch}';
    addTearDown(() => manager.removeFileSendRecordsForFile(key));
    final first = await manager.recordFileSend(
      fileId: key,
      recipient: 'recipient-1',
      caption: '发送记录',
      messageId: 'message-1',
    );
    final second = await manager.recordFileSend(
      fileId: key,
      recipient: 'recipient-2',
    );
    expect(first.caption, '发送记录');
    expect(first.messageId, 'message-1');
    expect(second.caption, isNull);
    final filtered = await manager.listFileSendRecords(
      fileId: key,
      status: first.status,
    );
    expect(filtered.map((record) => record.recordId), contains(first.recordId));
    await manager.removeFileSendRecord(first.recordId);
    final left = await manager.listFileSendRecords(fileId: key);
    expect(left.map((record) => record.recordId), [second.recordId]);
    expect(await manager.removeFileSendRecordsForFile(key), 1);
    expect(await manager.removeFileSendRecordsForFile(key), 0);
    expect(await manager.listFileSendRecords(fileId: key), isEmpty);
  }, skip: !LibraryLoader.hasExplicitLibraryPath);

  test('native media commands preserve typed task snapshots and errors',
      () async {
    expect(
      LibraryLoader.library.providesSymbol(
          'mp_sdk_ffi_file_manager_enqueue_media_task_json_async'),
      isTrue,
    );
    const endpoint = 'http://127.0.0.1:1';
    final auth = AuthManager(endpoint);
    addTearDown(auth.dispose);
    final file = FileClient(endpoint, auth, appId: 73423);
    addTearDown(file.dispose);
    final manager = FileManager(file);
    addTearDown(manager.dispose);
    final request = jsonEncode({
      'op': 'compose',
      'output': {
        'container': 'mov',
        'video_codec': 'h264',
        'audio_codec': 'aac',
        'orientation_policy': 'bake',
      },
      'timeline': {
        'duration_ms': 1000,
        'canvas': {'width': 640, 'height': 360},
        'tracks': [
          {
            'id': 'main-video',
            'kind': 'video',
            'source': {'kind': 'cached_file', 'file_id': 'video-id'},
            'transform': {'coordinate_space': 'normalized', 'opacity': 1.0},
          },
        ],
      },
    });
    final enqueued = await manager.enqueueMediaTaskJson(request);
    final composed = await manager.enqueueMediaCompositionJson(request);
    for (final task in [enqueued, composed]) {
      expect(task.status, MediaTaskStatus.failed);
      expect(task.error, contains('UnsupportedCodec'));
      await manager.cancelMediaTask(task.taskId);
      expect((await manager.getMediaTask(task.taskId)).status, task.status);
    }
    final failed = await manager.listMediaTasks(status: MediaTaskStatus.failed);
    expect(failed.map((task) => task.taskId),
        containsAll([enqueued.taskId, composed.taskId]));
    await expectLater(manager.decodeCachedWebmFirstFramePng('missing-webm'),
        throwsA(isA<SdkError>()));
    await expectLater(manager.decodeCachedWebmFrameSequenceJson('missing-webm'),
        throwsA(isA<SdkError>()));
    await expectLater(manager.prepareAndUploadVideoWithCoverJson('', 'cover'),
        throwsA(isA<SdkError>()));
    await expectLater(manager.prepareAndUploadVideoExtractingCoverJson(''),
        throwsA(isA<SdkError>()));
  }, skip: !LibraryLoader.hasExplicitLibraryPath);
}
