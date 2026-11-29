import 'dart:io';
import 'dart:typed_data';

import 'package:mp_sdk/mp_sdk.dart';
import 'package:test/test.dart';

void main() {
  test('legacy protocol changes and update sync await the instance executor',
      () async {
    expect(
      LibraryLoader.library
          .providesSymbol('mp_sdk_ffi_messaging_client_connect_async'),
      isTrue,
    );
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    final storage = await Directory.systemTemp.createTemp('mp-legacy-rpc-');
    addTearDown(() => storage.delete(recursive: true));
    final origin = 'http://127.0.0.1:${server.port}';
    final endpoint = 'ws://127.0.0.1:${server.port}/ws';
    final auth = AuthManager(origin);
    addTearDown(auth.dispose);
    final client = MessagingClient(
      endpoint,
      auth,
      preferredStorageBackend: StorageBackendType.memory,
      storagePath: storage.path,
    );
    addTearDown(client.dispose);

    var requests = 0;
    server.listen((request) async {
      expect(request.headers.value(HttpHeaders.upgradeHeader), 'websocket');
      requests++;
      request.response.statusCode = HttpStatus.forbidden;
      await request.response.close();
    });

    await expectLater(client.connect(), throwsA(isA<AuthenticationError>()));
    await auth.loginWithToken('fixture-access');
    await expectLater(client.connect(), throwsA(isA<SdkError>()));
    expect(client.connectionState, ConnectionState.disconnected);
    final beforeSync = requests;

    final configure = client.configureProtocolRuntimeWithStorage(
      userId: '55',
      accessToken: 'AUTH_JSON:{}',
      serverUrl: endpoint,
      appId: 73,
    );
    final sync = expectLater(
      client.triggerUpdatesSyncOnce(),
      throwsA(isA<NetworkError>().having(
        (error) => error.toString(),
        'detail',
        contains('403'),
      )),
    );
    await configure;
    await sync;
    expect(requests, beforeSync + 1);
    expect(client.connectionState, ConnectionState.connected);

    await expectLater(
      client.configureProtocolRuntimeWithStorage(
        userId: '55',
        accessToken: 'AUTH_JSON_PTS_TOTAL_LIMIT:0:{}',
        serverUrl: endpoint,
      ),
      throwsA(isA<InvalidInputError>().having(
        (error) => error.toString(),
        'detail',
        contains('must be positive'),
      )),
    );
    expect(client.connectionState, ConnectionState.connected);
    expect(
      LibraryLoader.library.providesSymbol(
          'mp_sdk_ffi_messaging_client_init_connection_raw_async'),
      isTrue,
    );
    final networkRejection = throwsA(isA<NetworkError>().having(
      (error) => error.toString(),
      'detail',
      contains('403'),
    ));
    final startRaw = requests;
    await expectLater(
      client.accountSetAuthorizationTtlRaw(Uint8List.fromList([0x08, 30])),
      networkRejection,
    );
    await expectLater(
      client.initConnectionRaw(
          Uint8List.fromList([0x08, 9, 0x12, 1, 0x78, 0x52, 1, 1])),
      networkRejection,
    );
    await expectLater(
      client.messagesGetDhConfigRaw(Uint8List.fromList([0x08, 1, 0x10, 16])),
      networkRejection,
    );
    await expectLater(
      client.reportChannelSpam(
        channelId: 8,
        channelAccessHash: 12,
        targetUserId: 55,
        messageIds: [91, 92],
      ),
      networkRejection,
    );
    await expectLater(
      client.reportChannelAntiSpamFalsePositive(
        channelId: 8,
        channelAccessHash: 12,
        messageId: 91,
      ),
      networkRejection,
    );
    expect(requests, startRaw + 5);
    await expectLater(client.initConnectionRaw(Uint8List.fromList([0xff])),
        throwsA(isA<InvalidInputError>()));
    await client.setUpdateListener((_) {});
    await client.disconnect();
    expect(client.connectionState, ConnectionState.disconnected);
    await client.dispose();
  }, skip: !LibraryLoader.hasExplicitLibraryPath);
}
