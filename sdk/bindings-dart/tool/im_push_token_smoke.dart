// Runs one host-owned Wire2 session against a test server.
import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:mp_sdk/mp_sdk.dart';

Future<void> main() async {
  final lines = StreamIterator(
    stdin.transform(utf8.decoder).transform(const LineSplitter()),
  );
  if (!await lines.moveNext()) {
    throw const FormatException('Missing Wire2 host configuration');
  }
  final config = jsonDecode(lines.current) as Map<String, dynamic>;
  Future<ImClient> connect() => ImClient.create(
        appId: config['appId'] as int,
        serverUrl: config['serverUrl'] as String,
        credentialsJson: jsonEncode(config['credentials']),
      );
  var client = await connect();
  Directory? storage;
  try {
    stdout.writeln('IM_HOST_RESULT ready');
    await stdout.flush();
    while (await lines.moveNext()) {
      final request = jsonDecode(lines.current) as Map<String, dynamic>;
      if (request['action'] == 'outbox') {
        final root =
            storage = await Directory.systemTemp.createTemp('mp-im-outbox-');
        final conversation = request['conversation'] as String;
        final entries = request['messages'] as Map<String, dynamic>;
        await client.configureOutbox(root.path);
        await client.disconnect();
        for (final entry in entries.entries) {
          await client.send(conversation, entry.key, entry.value as String);
          if ((await client.sendStatus(entry.key))?.state !=
              ImSendState.queued) {
            throw StateError(
                'Disconnected Dart host must persist queued messages');
          }
        }
        final pendingStatus = client.sendStatus(entries.keys.last);
        client.dispose();
        if ((await pendingStatus)?.state != ImSendState.queued) {
          throw StateError(
              'A submitted status callback must retain the native handle');
        }
        client = await connect();
        await client.configureOutbox(root.path);
        var previous = 0;
        for (final entry in entries.entries) {
          final deadline = DateTime.now().add(const Duration(seconds: 10));
          ImSendStatus? delivery;
          while (DateTime.now().isBefore(deadline)) {
            delivery = await client.sendStatus(entry.key);
            if (delivery != null && delivery.state != ImSendState.queued) break;
            await Future<void>.delayed(const Duration(milliseconds: 20));
          }
          final sequence = delivery?.convSeq;
          if (delivery?.state != ImSendState.sent ||
              sequence == null ||
              sequence <= previous) {
            throw StateError(
                'Dart host must replay the committed queue in order');
          }
          previous = sequence;
          await client.send(conversation, entry.key, entry.value as String);
          if ((await client.sendStatus(entry.key))?.convSeq != sequence) {
            throw StateError('Dart retry must keep the original Wire2 receipt');
          }
          try {
            await client.send(
                conversation, entry.key, '${entry.value} changed');
            throw StateError(
                'Dart accepted changed content for a duplicate UUID');
          } on ApiError catch (error) {
            if (error.code != 409) rethrow;
          }
        }
        stdout.writeln('IM_HOST_RESULT outbox-sent');
        await stdout.flush();
        continue;
      }
      if (request['action'] == 'logout') {
        await client.onHostLogout();
        if (storage != null) {
          try {
            await client.sendStatus('019a0000-0000-7000-8000-000000000001');
            throw StateError('Dart logout must close offline outbox access');
          } on OperationCancelledError {
            // The host no longer has a local outbox authority.
          }
        }
        stdout.writeln('IM_HOST_RESULT logged-out');
        await stdout.flush();
        return;
      }
      if (request['action'] != 'register') {
        throw const FormatException('Expected register or logout');
      }
      await client.registerPushToken(
        ImPushTokenProvider.fcm,
        request['token'] as String,
      );
      stdout.writeln('IM_HOST_RESULT registered');
      await stdout.flush();
    }
    throw const FormatException('Missing logout request');
  } finally {
    client.dispose();
    await storage?.delete(recursive: true);
    await lines.cancel();
  }
}
