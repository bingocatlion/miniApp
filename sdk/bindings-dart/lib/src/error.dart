/// Base class for all SDK errors
abstract class SdkError implements Exception {
  /// Error message
  final String message;

  /// Error category
  final String category;

  const SdkError(this.message, this.category);

  @override
  String toString() => '$category: $message';
}

/// Network-related errors
class NetworkError extends SdkError {
  const NetworkError(String message) : super(message, 'network');
}

/// Authentication-related errors
class AuthenticationError extends SdkError {
  const AuthenticationError(String message) : super(message, 'auth');
}

/// File operation errors
class FileOperationError extends SdkError {
  const FileOperationError(String message) : super(message, 'file');
}

/// Invalid input errors
class InvalidInputError extends SdkError {
  const InvalidInputError(String message) : super(message, 'input');
}

/// Operation cancelled errors
class OperationCancelledError extends SdkError {
  OperationCancelledError([String? detail])
      : super(
          detail == null || detail.isEmpty
              ? 'Operation cancelled'
              : 'Operation cancelled: $detail',
          'cancelled',
        );
}

/// Storage-related errors
class StorageError extends SdkError {
  const StorageError(String message) : super(message, 'storage');
}

/// SDK not initialized errors
class NotInitializedError extends SdkError {
  const NotInitializedError() : super('SDK not initialized', 'initialization');
}

/// Configuration errors
class ConfigurationError extends SdkError {
  const ConfigurationError(String message) : super(message, 'config');
}

/// Serialization errors
class SerializationError extends SdkError {
  const SerializationError(String message) : super(message, 'serialization');
}

/// Timeout errors
class TimeoutError extends SdkError {
  const TimeoutError() : super('Operation timed out', 'timeout');
}

/// Permission denied errors
class PermissionDeniedError extends SdkError {
  const PermissionDeniedError(String message) : super(message, 'permission');
}

/// Resource not found errors
class NotFoundError extends SdkError {
  const NotFoundError(String message) : super(message, 'not_found');
}

/// Resource already exists errors
class AlreadyExistsError extends SdkError {
  const AlreadyExistsError(String message) : super(message, 'already_exists');
}

/// Internal errors
class InternalError extends SdkError {
  const InternalError(String message) : super(message, 'internal');
}

/// Unknown errors
class UnknownError extends SdkError {
  const UnknownError(String message) : super(message, 'unknown');
}

/// Backend protocol error with the server-provided API code and detail.
class ApiError extends SdkError {
  final int code;

  const ApiError(this.code, String message) : super(message, 'api');
}

/// Extract the HTTP status preserved in a native Backend API error detail.
int parseBackendApiErrorCode(String detail) {
  final statusMatch =
      RegExp(r'(?:status|API error)\s*:?\s*(\d+)').firstMatch(detail);
  return int.tryParse(statusMatch?.group(1) ?? '') ?? 0;
}

/// Return whether an SDK exception preserves the expected Backend HTTP code.
bool isBackendApiErrorWithCode(Object error, int expectedCode) =>
    error is ApiError && error.code == expectedCode;
