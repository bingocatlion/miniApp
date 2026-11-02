/// Exception classes for the Owl SDK Flutter plugin
library mp_sdk_flutter.exceptions;

/// Base exception class for all SDK errors
abstract class SdkException implements Exception {
  /// Error message
  final String message;

  /// Optional error code
  final String? code;

  /// Optional underlying cause
  final Object? cause;

  const SdkException(this.message, {this.code, this.cause});

  @override
  String toString() {
    final buffer = StringBuffer('$runtimeType: $message');
    if (code != null) {
      buffer.write(' (code: $code)');
    }
    if (cause != null) {
      buffer.write(' (cause: $cause)');
    }
    return buffer.toString();
  }
}

/// Network-related errors
class NetworkException extends SdkException {
  const NetworkException(super.message, {super.code, super.cause});
}

/// Authentication-related errors
class AuthenticationException extends SdkException {
  const AuthenticationException(super.message, {super.code, super.cause});
}

/// File operation errors
class FileOperationException extends SdkException {
  const FileOperationException(super.message, {super.code, super.cause});
}

/// Invalid input errors
class InvalidInputException extends SdkException {
  const InvalidInputException(super.message, {super.code, super.cause});
}

/// Operation cancelled errors
class OperationCancelledException extends SdkException {
  const OperationCancelledException(super.message, {super.code, super.cause});
}

/// Storage-related errors
class StorageException extends SdkException {
  const StorageException(super.message, {super.code, super.cause});
}

/// Unknown or unexpected errors
class UnknownException extends SdkException {
  const UnknownException(super.message, {super.code, super.cause});
}

/// Backend protocol error with an explicit server API status.
class ApiError extends SdkException {
  final int apiCode;

  const ApiError(this.apiCode, super.message, {super.cause})
      : super(code: 'api');
}

/// Library loading errors
class LibraryLoadException extends SdkException {
  const LibraryLoadException(super.message, {super.code, super.cause});
}

/// SDK initialization errors
class InitializationException extends SdkException {
  const InitializationException(super.message, {super.code, super.cause});
}

/// Platform-specific errors
class PlatformException extends SdkException {
  const PlatformException(super.message, {super.code, super.cause});
}

/// Utility class for creating exceptions from error codes
class ExceptionFactory {
  /// Create an appropriate exception from an error code and message
  static SdkException fromError(String errorType, String message,
      {String? code, Object? cause}) {
    switch (errorType.toLowerCase()) {
      case 'networkerror':
      case 'network':
        return NetworkException(message, code: code, cause: cause);
      case 'authenticationerror':
      case 'authentication':
        return AuthenticationException(message, code: code, cause: cause);
      case 'fileoperationerror':
      case 'fileoperation':
        return FileOperationException(message, code: code, cause: cause);
      case 'invalidinput':
      case 'invalid':
        return InvalidInputException(message, code: code, cause: cause);
      case 'operationcancelled':
      case 'cancelled':
        return OperationCancelledException(message, code: code, cause: cause);
      case 'storageerror':
      case 'storage':
        return StorageException(message, code: code, cause: cause);
      case 'libraryload':
        return LibraryLoadException(message, code: code, cause: cause);
      case 'initialization':
        return InitializationException(message, code: code, cause: cause);
      case 'platform':
        return PlatformException(message, code: code, cause: cause);
      case 'unknown':
      default:
        return UnknownException(message, code: code, cause: cause);
    }
  }
}
