import 'package:test/test.dart';
import 'package:mp_sdk/mp_sdk.dart';

void main() {
  group('Flutter Plugin Tests', () {
    test('library loader should be available', () {
      expect(LibraryLoader, isNotNull);
    });

    test('SDK version should be available', () {
      final version = LibraryLoader.getSdkVersion();
      expect(version, isNotNull);
      expect(version, isNotEmpty);
    });

    test('library loading status should be checkable', () {
      final isLoaded = LibraryLoader.isLibraryLoaded();
      expect(isLoaded, isA<bool>());
    });

    test('SDK client should be creatable', () {
      final config = SdkConfig(
        apiEndpoint: 'https://test.example.com',
        storagePath: null,
        cacheSizeLimit: 1024 * 1024,
        chunkSize: 1024,
        enableAutoRetry: true,
      );

      expect(() => SdkClient(config), returnsNormally);
    });

    test('SDK client factory should work', () {
      final client = SdkClientFactory.createDefault('https://test.example.com');
      expect(client, isNotNull);
      expect(client.config.apiEndpoint, equals('https://test.example.com'));
    });

    test('SDK version should be accessible statically', () {
      final version = SdkClient.getVersion();
      expect(version, isNotNull);
      expect(version, isNotEmpty);
    });

    test('SDK git SHA should be accessible statically', () {
      final gitSha = SdkClient.getGitSha();
      expect(gitSha, isNotNull);
      expect(gitSha, isNotEmpty);
    });
  });

  group('Platform Integration Tests', () {
    // Note: testWidgets is not available in dart:test, only in flutter_test
    // This test is adapted for Dart-only environment
    test('Flutter plugin should be available in Dart context', () {
      // This test verifies that the plugin can be used in a Dart context
      expect(MpSdkPlugin.isFlutterEnvironment, isFalse); // Should be false in Dart-only context
    });

    test('platform info should be retrievable', () async {
      final info = await MpSdkPlugin.getPlatformInfo();
      expect(info, isA<Map<String, dynamic>>());
      expect(info['platform'], isNotNull);
      expect(info['isLibraryLoaded'], isA<bool>());
    });
  });

  group('Error Handling Tests', () {
    test('invalid configuration should be handled gracefully', () {
      final config = SdkConfig(
        apiEndpoint: '', // Invalid empty endpoint
        storagePath: null,
        cacheSizeLimit: 0,
        chunkSize: 0,
        enableAutoRetry: false,
      );

      final client = SdkClient(config);
      expect(client, isNotNull);
      
      // Initialization should fail gracefully
      expect(() async => await client.initialize(), throwsA(isA<Exception>()));
    });

    test('disposed client should throw appropriate errors', () {
      final config = SdkConfig(
        apiEndpoint: 'https://test.example.com',
        storagePath: null,
        cacheSizeLimit: 1024 * 1024,
        chunkSize: 1024,
        enableAutoRetry: true,
      );

      final client = SdkClient(config);
      client.shutdown();

      expect(() => client.authManager, throwsStateError);
      expect(() => client.fileManager, throwsStateError);
      expect(() => client.messagingClient, throwsStateError);
    });
  });
}