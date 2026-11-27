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
  final client = ImClient(
    appId: config['appId'] as int,
    serverUrl: config['serverUrl'] as String,
    credentialsJson: jsonEncode(config['credentials']),
  );
  try {
    stdout.writeln('IM_HOST_RESULT ready');
    await stdout.flush();
    while (await lines.moveNext()) {
      final request = jsonDecode(lines.current) as Map<String, dynamic>;
      if (request['action'] == 'logout') {
        client.onHostLogout();
        stdout.writeln('IM_HOST_RESULT logged-out');
        await stdout.flush();
        return;
      }
      if (request['action'] != 'register') {
        throw const FormatException('Expected register or logout');
      }
      client.registerPushToken(
        ImPushTokenProvider.fcm,
        request['token'] as String,
      );
      stdout.writeln('IM_HOST_RESULT registered');
      await stdout.flush();
    }
    throw const FormatException('Missing logout request');
  } finally {
    client.dispose();
    await lines.cancel();
  }
}
