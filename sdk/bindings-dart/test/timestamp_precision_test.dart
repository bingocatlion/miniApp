import 'package:test/test.dart';
import 'package:mp_sdk/mp_sdk.dart';

void main() {
  group('Timestamp Precision Tests', () {
    test('Message timestamp precision is preserved at millisecond level', () {
      // Create a DateTime with millisecond precision (for FFI compatibility)
      final originalTimestamp = DateTime.fromMillisecondsSinceEpoch(
        DateTime.now().millisecondsSinceEpoch
      );
      
      final message = Message(
        id: 'test_msg',
        content: 'Test message',
        sender: 'sender',
        recipient: 'recipient',
        timestamp: originalTimestamp,
      );
      
      // Convert to map and back
      final map = message.toMap();
      final restoredMessage = Message.fromMap(map);
      
      // Verify that millisecond precision is preserved
      expect(restoredMessage.timestamp, equals(originalTimestamp));
      expect(restoredMessage.timestamp.millisecondsSinceEpoch, equals(originalTimestamp.millisecondsSinceEpoch));
    });
    
    test('FileInfo timestamp precision is preserved at millisecond level', () {
      // Create a DateTime with millisecond precision (for FFI compatibility)
      final originalTimestamp = DateTime.fromMillisecondsSinceEpoch(
        DateTime.now().millisecondsSinceEpoch
      );
      
      final fileInfo = FileInfo(
        id: 'test_file',
        filename: 'test.txt',
        size: 1024,
        mimeType: 'text/plain',
        uploadedAt: originalTimestamp,
      );
      
      // Convert to map and back
      final map = fileInfo.toMap();
      final restoredFileInfo = FileInfo.fromMap(map);
      
      // Verify that millisecond precision is preserved
      expect(restoredFileInfo.uploadedAt, equals(originalTimestamp));
      expect(restoredFileInfo.uploadedAt!.millisecondsSinceEpoch, equals(originalTimestamp.millisecondsSinceEpoch));
    });
    
    test('TokenInfo timestamp precision is preserved at millisecond level', () {
      // Create a DateTime with millisecond precision (for FFI compatibility)
      final originalTimestamp = DateTime.fromMillisecondsSinceEpoch(
        DateTime.now().add(const Duration(hours: 1)).millisecondsSinceEpoch
      );
      
      final tokenInfo = TokenInfo(
        accessToken: 'test_token',
        refreshToken: 'refresh_token',
        expiresAt: originalTimestamp,
        tokenType: 'Bearer',
      );
      
      // Convert to map and back
      final map = tokenInfo.toMap();
      final restoredTokenInfo = TokenInfo.fromMap(map);
      
      // Verify that millisecond precision is preserved
      expect(restoredTokenInfo.expiresAt, equals(originalTimestamp));
      expect(restoredTokenInfo.expiresAt!.millisecondsSinceEpoch, equals(originalTimestamp.millisecondsSinceEpoch));
    });
    
    test('Cross-platform timestamp consistency with FFI compatibility', () {
      // Test that timestamps work consistently with FFI layer (millisecond precision)
      final timestamps = [
        DateTime.now(),
        DateTime.fromMillisecondsSinceEpoch(1706544000000), // Exact milliseconds
        DateTime.fromMillisecondsSinceEpoch(1706544000123), // With milliseconds
        DateTime.fromMicrosecondsSinceEpoch(1706544000123456), // From microseconds (will lose precision)
      ];
      
      for (final timestamp in timestamps) {
        final message = Message(
          id: 'test',
          content: 'test',
          sender: 'test',
          recipient: 'test',
          timestamp: timestamp,
        );
        
        final restored = Message.fromMap(message.toMap());
        
        // Verify that the serialization preserves millisecond precision
        expect(restored.timestamp.millisecondsSinceEpoch, equals(timestamp.millisecondsSinceEpoch));
        
        // Note: Microsecond precision may be lost, which is expected for FFI compatibility
        final precisionLoss = timestamp.microsecondsSinceEpoch - restored.timestamp.microsecondsSinceEpoch;
        expect(precisionLoss.abs(), lessThan(1000)); // Less than 1 millisecond
      }
    });
    
    test('FFI timestamp compatibility', () {
      // Test that our timestamp handling is compatible with the FFI layer expectations
      final testTimestamp = DateTime.now();
      
      // Create a message
      final message = Message(
        id: 'test',
        content: 'test',
        sender: 'test',
        recipient: 'test',
        timestamp: testTimestamp,
      );
      
      // Serialize to map (this should use millisecondsSinceEpoch)
      final map = message.toMap();
      final serializedTimestamp = map['timestamp'] as int;
      
      // Verify that the serialized timestamp is in milliseconds (not microseconds)
      expect(serializedTimestamp, equals(testTimestamp.millisecondsSinceEpoch));
      
      // Verify that it's not in microseconds (would be 1000x larger)
      expect(serializedTimestamp, isNot(equals(testTimestamp.microsecondsSinceEpoch)));
      
      // Deserialize and verify
      final restored = Message.fromMap(map);
      expect(restored.timestamp.millisecondsSinceEpoch, equals(testTimestamp.millisecondsSinceEpoch));
    });
  });
}