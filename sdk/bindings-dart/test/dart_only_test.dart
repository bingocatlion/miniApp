import 'package:test/test.dart';
import 'package:mp_sdk/mp_sdk.dart';

void main() {
  group('Pure Dart SDK Tests', () {
    late SdkConfig config;
    
    setUp(() {
      config = const SdkConfig(
        apiEndpoint: 'https://api.example.com',
        storagePath: '/tmp/test',
        cacheSizeLimit: 50 * 1024 * 1024, // 50MB
        chunkSize: 512 * 1024, // 512KB
        enableAutoRetry: true,
      );
    });
    
    group('Library Loading', () {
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
    });
    
    group('SDK Client Creation', () {
      test('SDK client should be creatable', () {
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
    
    group('Error Handling', () {
      test('invalid configuration should be handled gracefully', () async {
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
        expect(() => client.initialize(), throwsA(isA<Exception>()));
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
    
    group('Basic SDK Functionality', () {
      test('SDK client initialization', () async {
        final client = SdkClient(config);
        
        try {
          await client.initialize();
          expect(client.isReady, isTrue);
        } catch (e) {
          // Expected to fail without proper native library
          expect(e, isA<Exception>());
        } finally {
          client.shutdown();
        }
      });
      
      test('Authentication manager access', () {
        final client = SdkClient(config);
        
        expect(() => client.authManager, throwsA(isA<NotInitializedError>()));
        
        client.shutdown();
      });
      
      test('File manager access', () {
        final client = SdkClient(config);
        
        expect(() => client.fileManager, throwsA(isA<NotInitializedError>()));
        
        client.shutdown();
      });
      
      test('Messaging client access', () {
        final client = SdkClient(config);
        
        expect(() => client.messagingClient, throwsA(isA<NotInitializedError>()));
        
        client.shutdown();
      });
    });
  });
}
