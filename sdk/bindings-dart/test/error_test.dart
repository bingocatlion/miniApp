import 'package:test/test.dart';
import 'package:mp_sdk/src/error.dart';

void main() {
  group('parseBackendApiErrorCode', () {
    test('should_returnStatusCode_when_ffiDetailContainsBackendApiError', () {
      expect(
        parseBackendApiErrorCode('Logout failed with status 503: unavailable'),
        equals(503),
      );
      expect(
        parseBackendApiErrorCode(
            'Backend API error: API error: 501 - unavailable'),
        equals(501),
      );
    });

    test('should_returnZero_when_ffiDetailDoesNotContainStatusCode', () {
      expect(parseBackendApiErrorCode('native failure'), equals(0));
    });

    test('should_matchOnlyExpectedBackendStatus_when_validatingApiError', () {
      expect(isBackendApiErrorWithCode(const ApiError(503, 'unavailable'), 503),
          isTrue);
      expect(isBackendApiErrorWithCode(const ApiError(501, 'unsupported'), 503),
          isFalse);
      expect(isBackendApiErrorWithCode(const NetworkError('offline'), 503),
          isFalse);
    });
  });
}
