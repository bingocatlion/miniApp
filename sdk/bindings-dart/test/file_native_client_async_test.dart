import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:mp_sdk/mp_sdk.dart';
import 'package:test/test.dart';

void main() {
  test('native file client copies binary data and completes after disposal',
      () async {
    expect(
      LibraryLoader.library
          .providesSymbol('mp_sdk_ffi_file_client_upload_with_progress_async'),
      isTrue,
    );
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    final endpoint = 'http://127.0.0.1:${server.port}';
    final auth = AuthManager(endpoint);
    addTearDown(auth.dispose);
    final files = FileClient(endpoint, auth, appId: 17);
    addTearDown(files.dispose);
    final downloadStarted = Completer<void>();
    final respondToDownload = Completer<void>();
    final fixtureBytes = [0, 255, 128, 3, 0];

    server.listen((request) async {
      final response = request.response;
      switch (request.uri.path) {
        case '/api/v1/auth/login':
          await request.drain<void>();
          response.headers.contentType = ContentType.json;
          response.write(jsonEncode({
            'access_token': 'local-file-access',
            'user_id': 55,
          }));
        case '/api/v1/files/upload':
          expect(request.headers.value('x-app-id'), '17');
          expect(request.headers.value(HttpHeaders.authorizationHeader),
              'Bearer local-file-access');
          final content = await request.expand((chunk) => chunk).toList();
          expect(latin1.decode(content), contains(latin1.decode(fixtureBytes)));
          response.headers.contentType = ContentType.json;
          response.write(jsonEncode({'file_id': 'loopback-file'}));
        case '/api/v1/files/missing/download':
          response.statusCode = HttpStatus.forbidden;
          response.write('fixture-download-denied');
        case '/api/v1/files/loopback-file/download':
          expect(request.headers.value('x-app-id'), '17');
          expect(request.headers.value(HttpHeaders.authorizationHeader),
              'Bearer local-file-access');
          downloadStarted.complete();
          await respondToDownload.future;
          response.headers.contentType = ContentType.binary;
          response.add(fixtureBytes);
        default:
          fail('Unexpected file test request ${request.uri.path}');
      }
      await response.close();
    });

    await expectLater(
      files.downloadWithProgress('loopback-file'),
      throwsA(isA<AuthenticationError>()),
    );
    await auth.login('fixture-user', 'fixture-password');
    final input = Uint8List.fromList(fixtureBytes);
    final pendingUpload = files.uploadWithProgress(input, 'fixture.bin');
    input.fillRange(0, input.length, 2);
    expect(await pendingUpload, 'loopback-file');
    await files.cancelOperation('already-finished');
    await expectLater(
      files.downloadWithProgress('missing'),
      throwsA(isA<FileOperationError>().having(
        (error) => error.toString(),
        'detail',
        contains('fixture-download-denied'),
      )),
    );

    final pendingDownload = files.downloadWithProgress('loopback-file');
    await downloadStarted.future;
    files.dispose();
    auth.dispose();
    respondToDownload.complete();
    expect(await pendingDownload, fixtureBytes);
    await expectLater(
      files.downloadWithProgress('loopback-file'),
      throwsA(isA<InternalError>()),
    );
  }, skip: !LibraryLoader.hasExplicitLibraryPath);
}
