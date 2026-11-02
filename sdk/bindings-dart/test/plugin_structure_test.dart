import 'package:test/test.dart';
import 'package:mp_sdk/mp_sdk.dart';

void main() {
  group('Plugin Structure Tests', () {
    test('library loader should be available', () {
      expect(LibraryLoader, isNotNull);
    });

    test('SDK types should be available', () {
      final config = SdkConfig(
        apiEndpoint: 'https://test.example.com',
        storagePath: null,
        cacheSizeLimit: 1024 * 1024,
        chunkSize: 1024,
        enableAutoRetry: true,
      );

      expect(config, isNotNull);
      expect(config.apiEndpoint, equals('https://test.example.com'));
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

    test('library loading status should be checkable', () {
      final isLoaded = LibraryLoader.isLibraryLoaded();
      expect(isLoaded, isA<bool>());
    });
  });
}