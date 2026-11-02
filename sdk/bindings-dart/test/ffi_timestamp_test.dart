import 'package:test/test.dart';
import 'package:mp_sdk/mp_sdk.dart';

void main() {
  group('FFI Timestamp Precision Tests', () {
    test('FFI timestamp conversion should preserve millisecond precision', () {
      // Test the FFI timestamp conversion with millisecond precision
      // The fix ensures Dart uses milliseconds to match Rust FFI expectations
      
      // Create a timestamp with millisecond precision (no microseconds)
      final originalTimestamp = DateTime.fromMillisecondsSinceEpoch(1706544123456);
      
      print('Original timestamp: $originalTimestamp');
      print('Original microseconds since epoch: ${originalTimestamp.microsecondsSinceEpoch}');
      print('Original milliseconds since epoch: ${originalTimestamp.millisecondsSinceEpoch}');
      
      // Test Message serialization (this should now use milliseconds)
      final message = Message(
        id: 'test_msg',
        content: 'Test message',
        sender: 'sender',
        recipient: 'recipient',
        timestamp: originalTimestamp,
      );
      
      // Convert to map (this now uses millisecondsSinceEpoch)
      final map = message.toMap();
      print('Serialized timestamp: ${map['timestamp']}');
      
      // Convert back from map
      final restoredMessage = Message.fromMap(map);
      print('Restored timestamp: ${restoredMessage.timestamp}');
      print('Restored microseconds since epoch: ${restoredMessage.timestamp.microsecondsSinceEpoch}');
      
      // This should now pass - millisecond precision is preserved
      expect(restoredMessage.timestamp, equals(originalTimestamp));
      expect(restoredMessage.timestamp.millisecondsSinceEpoch, equals(originalTimestamp.millisecondsSinceEpoch));
      
      // Verify that we're using milliseconds, not microseconds
      expect(map['timestamp'], equals(originalTimestamp.millisecondsSinceEpoch));
      expect(map['timestamp'], isNot(equals(originalTimestamp.microsecondsSinceEpoch)));
    });
    
    test('Demonstrate the FFI precision fix', () {
      // This test demonstrates that the precision issue has been fixed
      
      // Create timestamps with different precision levels
      final testCases = [
        DateTime.fromMillisecondsSinceEpoch(1706544123000), // No milliseconds
        DateTime.fromMillisecondsSinceEpoch(1706544123456), // Millisecond precision
        DateTime.fromMicrosecondsSinceEpoch(1706544123456789), // Full microsecond precision (will be truncated)
      ];
      
      for (int i = 0; i < testCases.length; i++) {
        final original = testCases[i];
        print('\nTest case ${i + 1}:');
        print('Original: $original (${original.microsecondsSinceEpoch} μs)');
        
        // Create a message with this timestamp
        final message = Message(
          id: 'test',
          content: 'test',
          sender: 'test',
          recipient: 'test',
          timestamp: original,
        );
        
        // Serialize and deserialize
        final map = message.toMap();
        final restored = Message.fromMap(map);
        
        print('Serialized: ${map['timestamp']} ms');
        print('Restored: ${restored.timestamp} (${restored.timestamp.microsecondsSinceEpoch} μs)');
        
        // Verify millisecond precision is preserved
        expect(restored.timestamp.millisecondsSinceEpoch, equals(original.millisecondsSinceEpoch));
        
        // Calculate precision loss (should be less than 1 millisecond)
        final precisionLoss = original.microsecondsSinceEpoch - restored.timestamp.microsecondsSinceEpoch;
        print('Precision loss: $precisionLoss μs (${precisionLoss / 1000} ms)');
        
        // The precision loss should be less than 1000 microseconds (1 millisecond)
        expect(precisionLoss.abs(), lessThan(1000));
      }
    });
    
    test('FFI compatibility verification', () {
      // Verify that our timestamps are now compatible with the FFI layer
      final now = DateTime.now();
      
      final message = Message(
        id: 'test',
        content: 'test',
        sender: 'test',
        recipient: 'test',
        timestamp: now,
      );
      
      final map = message.toMap();
      final timestampValue = map['timestamp'] as int;
      
      // The timestamp should be in milliseconds (reasonable range)
      expect(timestampValue, greaterThan(1000000000000)); // After year 2001
      expect(timestampValue, lessThan(4000000000000)); // Before year 2096
      
      // It should match the milliseconds since epoch
      expect(timestampValue, equals(now.millisecondsSinceEpoch));
      
      // It should NOT be microseconds (which would be much larger)
      expect(timestampValue, isNot(equals(now.microsecondsSinceEpoch)));
      
      // Verify round-trip conversion works
      final restored = Message.fromMap(map);
      expect(restored.timestamp.millisecondsSinceEpoch, equals(now.millisecondsSinceEpoch));
    });
  });
}