// Runs the platform IM constructor, signer callback and push lifecycle.
import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:mp_sdk/mp_sdk.dart';

Future<void> main() async {
  final commands = StreamController<Map<String, dynamic>>();
  final replies = <int, Completer<List<int>>>{};
  var nextProof = 0;
  final renewed = Completer<void>();
  final source =
      stdin.transform(utf8.decoder).transform(const LineSplitter()).listen(
    (line) {
      final data = jsonDecode(line) as Map<String, dynamic>;
      if (data['action'] == 'proof') {
        replies.remove(data['id'])!.complete(base64Decode(data['signature']));
      } else {
        commands.add(data);
      }
    },
    onDone: () {
      for (final reply in replies.values) {
        reply.completeError(StateError('Test signer disconnected'));
      }
      unawaited(commands.close());
    },
  );
  final input = StreamIterator(commands.stream);
  ImClient? client;
  try {
    if (!await input.moveNext()) throw StateError('Missing platform config');
    final config = input.current;
    Future<ImClient> open(FutureOr<List<int>> Function(List<int>) sign) =>
        ImClient.fromPlatform(
          authOrigin: config['authOrigin'] as String,
          wireAppRef: config['wireAppRef'] as String,
          deviceSession: config['deviceSession'] as String,
          appAccessToken: config['appAccessToken'] as String,
          noisePrivateKey: base64Decode(config['noisePrivateKey'] as String),
          signDeviceProof: sign,
          encryption: ImEncryption.plain,
        );
    try {
      final invalid = await open((_) => const []);
      invalid.dispose();
      throw StateError('Platform IM accepted an invalid signature');
    } on AuthenticationError {
      // The failed constructor must release its signer and completion callbacks.
    }
    client = await open((payload) async {
      final id = ++nextProof;
      final reply = replies[id] = Completer<List<int>>();
      stdout.writeln('IM_HOST_PROOF ${jsonEncode({
            'id': id,
            'payload': base64Encode(payload),
          })}');
      await stdout.flush();
      final signature = await reply.future;
      if (id > 1 && !renewed.isCompleted) renewed.complete();
      return signature;
    });
    stdout.writeln('IM_HOST_RESULT ready');
    await stdout.flush();
    while (await input.moveNext()) {
      final request = input.current;
      switch (request['action']) {
        case 'register':
          await client.registerPushToken(
              ImPushTokenProvider.fcm, request['token'] as String);
          stdout.writeln('IM_HOST_RESULT registered');
          await stdout.flush();
        case 'renewal':
          await renewed.future.timeout(const Duration(seconds: 10));
          stdout.writeln('IM_HOST_RESULT renewed');
          await stdout.flush();
        case 'logout':
          await client.onHostLogout();
          try {
            await client.registerPushToken(
                ImPushTokenProvider.fcm, 'after-logout');
            throw StateError('Platform IM accepted a token after logout');
          } on OperationCancelledError {
            // The native host no longer owns an authenticated session.
          }
          stdout.writeln('IM_HOST_RESULT logged-out');
          await stdout.flush();
          return;
        default:
          throw StateError('Unknown platform IM smoke command');
      }
    }
    throw StateError('Missing platform IM logout');
  } finally {
    client?.dispose();
    await input.cancel();
    await source.cancel();
  }
}
