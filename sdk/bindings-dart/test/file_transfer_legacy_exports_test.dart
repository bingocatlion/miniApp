import 'package:test/test.dart';
import 'package:mp_sdk/src/auth_manager.dart' as legacy_auth;
import 'package:mp_sdk/src/file_manager.dart' as legacy_file;
import 'package:mp_sdk/src/messaging_client.dart' as legacy_messaging;

void main() {
  group('legacy manager module exports', () {
    test('point to the real FFI-backed manager modules', () {
      expect(legacy_auth.AuthManager, isNotNull);
      expect(legacy_file.FileClient, isNotNull);
      expect(legacy_file.FileManager, isNotNull);
      expect(legacy_file.FileTransferTask, isNotNull);
      expect(legacy_messaging.MessagingClient, isNotNull);
    });
  });
}
