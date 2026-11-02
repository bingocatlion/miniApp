import 'package:test/test.dart';
import 'package:mp_sdk/mp_sdk.dart';

void main() {
  group('Owl SDK Tests', () {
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
    
    group('SdkConfig', () {
      test('creates config with required parameters', () {
        const config = SdkConfig(apiEndpoint: 'https://api.example.com');
        
        expect(config.apiEndpoint, equals('https://api.example.com'));
        expect(config.storagePath, isNull);
        expect(config.cacheSizeLimit, equals(100 * 1024 * 1024)); // Default 100MB
        expect(config.chunkSize, equals(1024 * 1024)); // Default 1MB
        expect(config.enableAutoRetry, isTrue);
      });
      
      test('creates config with all parameters', () {
        expect(config.apiEndpoint, equals('https://api.example.com'));
        expect(config.storagePath, equals('/tmp/test'));
        expect(config.cacheSizeLimit, equals(50 * 1024 * 1024));
        expect(config.chunkSize, equals(512 * 1024));
        expect(config.enableAutoRetry, isTrue);
      });
      
      test('converts to and from map', () {
        final map = config.toMap();
        final restored = SdkConfig.fromMap(map);
        
        expect(restored, equals(config));
      });
      
      test('has proper string representation', () {
        final str = config.toString();
        expect(str, contains('SdkConfig'));
        expect(str, contains('https://api.example.com'));
      });
    });
    
    group('Message', () {
      test('creates message with all fields', () {
        // Use millisecond precision for FFI compatibility
        final timestamp = DateTime.fromMillisecondsSinceEpoch(DateTime.now().millisecondsSinceEpoch);
        final message = Message(
          id: 'msg_123',
          content: 'Hello, world!',
          sender: 'user1',
          recipient: 'user2',
          timestamp: timestamp,
        );
        
        expect(message.id, equals('msg_123'));
        expect(message.content, equals('Hello, world!'));
        expect(message.sender, equals('user1'));
        expect(message.recipient, equals('user2'));
        expect(message.timestamp, equals(timestamp));
      });
      
      test('converts to and from map', () {
        // Use millisecond precision for FFI compatibility
        final timestamp = DateTime.fromMillisecondsSinceEpoch(DateTime.now().millisecondsSinceEpoch);
        final message = Message(
          id: 'msg_123',
          content: 'Hello, world!',
          sender: 'user1',
          recipient: 'user2',
          timestamp: timestamp,
        );
        
        final map = message.toMap();
        final restored = Message.fromMap(map);
        
        expect(restored, equals(message));
      });
    });
    
    group('ConnectionState', () {
      test('has correct descriptions', () {
        expect(ConnectionState.connected.description, equals('Connected'));
        expect(ConnectionState.disconnected.description, equals('Disconnected'));
        expect(ConnectionState.connecting.description, equals('Connecting'));
        expect(ConnectionState.reconnecting.description, equals('Reconnecting'));
      });
      
      test('identifies active connections', () {
        expect(ConnectionState.connected.isActive, isTrue);
        expect(ConnectionState.disconnected.isActive, isFalse);
        expect(ConnectionState.connecting.isActive, isFalse);
        expect(ConnectionState.reconnecting.isActive, isFalse);
      });
      
      test('identifies connecting states', () {
        expect(ConnectionState.connected.isConnecting, isFalse);
        expect(ConnectionState.disconnected.isConnecting, isFalse);
        expect(ConnectionState.connecting.isConnecting, isTrue);
        expect(ConnectionState.reconnecting.isConnecting, isTrue);
      });
    });
    
    group('ProgressInfo', () {
      test('calculates progress correctly', () {
        const progress = ProgressInfo(current: 50, total: 100);
        
        expect(progress.progress, equals(0.5));
        expect(progress.progressPercent, equals(50));
        expect(progress.isComplete, isFalse);
      });
      
      test('handles completion', () {
        const progress = ProgressInfo(current: 100, total: 100);
        
        expect(progress.progress, equals(1.0));
        expect(progress.progressPercent, equals(100));
        expect(progress.isComplete, isTrue);
      });
      
      test('handles zero total', () {
        const progress = ProgressInfo(current: 0, total: 0);
        
        expect(progress.progress, equals(0.0));
        expect(progress.progressPercent, equals(0));
        expect(progress.isComplete, isFalse);
      });
    });
    
    group('FileInfo', () {
      test('creates file info with all fields', () {
        // Use millisecond precision for FFI compatibility
        final uploadTime = DateTime.fromMillisecondsSinceEpoch(DateTime.now().millisecondsSinceEpoch);
        final fileInfo = FileInfo(
          id: 'file_123',
          filename: 'document.pdf',
          size: 1024,
          mimeType: 'application/pdf',
          uploadedAt: uploadTime,
        );
        
        expect(fileInfo.id, equals('file_123'));
        expect(fileInfo.filename, equals('document.pdf'));
        expect(fileInfo.size, equals(1024));
        expect(fileInfo.mimeType, equals('application/pdf'));
        expect(fileInfo.uploadedAt, equals(uploadTime));
      });
      
      test('converts to and from map', () {
        // Use millisecond precision for FFI compatibility
        final uploadTime = DateTime.fromMillisecondsSinceEpoch(DateTime.now().millisecondsSinceEpoch);
        final fileInfo = FileInfo(
          id: 'file_123',
          filename: 'document.pdf',
          size: 1024,
          mimeType: 'application/pdf',
          uploadedAt: uploadTime,
        );
        
        final map = fileInfo.toMap();
        final restored = FileInfo.fromMap(map);
        
        expect(restored, equals(fileInfo));
      });
    });
    
    group('TokenInfo', () {
      test('creates token info', () {
        final expiresAt = DateTime.now().add(const Duration(hours: 1));
        final tokenInfo = TokenInfo(
          accessToken: 'access_token_123',
          refreshToken: 'refresh_token_456',
          expiresAt: expiresAt,
          tokenType: 'Bearer',
        );
        
        expect(tokenInfo.accessToken, equals('access_token_123'));
        expect(tokenInfo.refreshToken, equals('refresh_token_456'));
        expect(tokenInfo.expiresAt, equals(expiresAt));
        expect(tokenInfo.tokenType, equals('Bearer'));
      });
      
      test('detects expired tokens', () {
        final expiredToken = TokenInfo(
          accessToken: 'token',
          expiresAt: DateTime.now().subtract(const Duration(hours: 1)),
        );
        
        final validToken = TokenInfo(
          accessToken: 'token',
          expiresAt: DateTime.now().add(const Duration(hours: 1)),
        );
        
        expect(expiredToken.isExpired, isTrue);
        expect(validToken.isExpired, isFalse);
      });
      
      test('detects tokens that will expire soon', () {
        final soonToExpireToken = TokenInfo(
          accessToken: 'token',
          expiresAt: DateTime.now().add(const Duration(minutes: 2)),
        );
        
        final validToken = TokenInfo(
          accessToken: 'token',
          expiresAt: DateTime.now().add(const Duration(hours: 1)),
        );
        
        expect(soonToExpireToken.willExpireSoon, isTrue);
        expect(validToken.willExpireSoon, isFalse);
      });
    });
    
    group('Exceptions', () {
      test('creates network exception', () {
        const exception = NetworkException(
          'Connection failed',
          'Timeout after 30 seconds',
          'TIMEOUT',
          408,
        );
        
        expect(exception.message, equals('Connection failed'));
        expect(exception.details, equals('Timeout after 30 seconds'));
        expect(exception.code, equals('TIMEOUT'));
        expect(exception.statusCode, equals(408));
        expect(exception.isTimeout, isTrue);
      });
      
      test('creates authentication exception', () {
        final exception = AuthenticationException.invalidCredentials();
        
        expect(exception.message, equals('Invalid username or password'));
        expect(exception.code, equals('INVALID_CREDENTIALS'));
      });
      
      test('creates file operation exception', () {
        final exception = FileOperationException.fileNotFound('file_123');
        
        expect(exception.message, equals('File not found'));
        expect(exception.code, equals('FILE_NOT_FOUND'));
        expect(exception.fileId, equals('file_123'));
      });
      
      test('creates exception from error code', () {
        final exception = createExceptionFromCode(
          'NETWORK_ERROR',
          'Connection failed',
          'Network timeout',
        );
        
        expect(exception, isA<NetworkException>());
        expect(exception.message, equals('Connection failed'));
        expect(exception.details, equals('Network timeout'));
        expect(exception.code, equals('NETWORK_ERROR'));
      });
    });
    
    group('SdkClient', () {
      test('creates client with config', () {
        final client = SdkClient(config);
        
        expect(client.config, equals(config));
        expect(client.isReady, isFalse);
        expect(client.isDisposed, isFalse);
      });
      
      test('gets version information', () {
        final version = SdkClient.getVersion();
        final gitSha = SdkClient.getGitSha();
        
        expect(version, isNotEmpty);
        expect(gitSha, isNotEmpty);
      });
      
      test('factory creates and initializes client', () async {
        expect(
          () => SdkClientFactory.createAndInitialize(config),
          throwsA(isA<ConfigurationError>()),
        );
      });
      
      test('factory creates default client', () {
        final client = SdkClientFactory.createDefault('https://api.example.com');
        
        expect(client.config.apiEndpoint, equals('https://api.example.com'));
      });
    });
  });
}
