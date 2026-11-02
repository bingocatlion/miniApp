/// Exception classes for Owl SDK
library mp_sdk.exceptions;

/// Base exception class for SDK errors
abstract class SdkException implements Exception {
  final String message;
  final String? details;
  final String? code;
  final int? statusCode;
  
  const SdkException(this.message, [this.details, this.code, this.statusCode]);
  
  @override
  String toString() {
    if (details != null) {
      return 'SdkException: $message\nDetails: $details';
    }
    return 'SdkException: $message';
  }
}

/// Network-related errors
class NetworkException extends SdkException {
  const NetworkException(
    super.message, [
    super.details,
    super.code,
    super.statusCode,
  ]);

  bool get isTimeout =>
      code == 'TIMEOUT' || statusCode == 408 || message.toLowerCase().contains('timeout');
}

/// Authentication-related errors
class AuthenticationException extends SdkException {
  const AuthenticationException(
    super.message, [
    super.details,
    super.code,
    super.statusCode,
  ]);

  factory AuthenticationException.invalidCredentials() {
    return const AuthenticationException(
      'Invalid username or password',
      null,
      'INVALID_CREDENTIALS',
      401,
    );
  }
}

/// File operation errors
class FileOperationException extends SdkException {
  final String? fileId;

  const FileOperationException(
    super.message, [
    super.details,
    super.code,
    super.statusCode,
    this.fileId,
  ]);

  factory FileOperationException.fileNotFound(String fileId) {
    return FileOperationException(
      'File not found',
      null,
      'FILE_NOT_FOUND',
      404,
      fileId,
    );
  }
}

/// Invalid input errors
class InvalidInputException extends SdkException {
  const InvalidInputException(
    super.message, [
    super.details,
    super.code,
    super.statusCode,
  ]);
}

/// Operation cancelled errors
class OperationCancelledException extends SdkException {
  const OperationCancelledException(
    super.message, [
    super.details,
    super.code,
    super.statusCode,
  ]);
}

/// Storage-related errors
class StorageException extends SdkException {
  const StorageException(
    super.message, [
    super.details,
    super.code,
    super.statusCode,
  ]);
}

/// Unknown errors
class UnknownException extends SdkException {
  const UnknownException(
    super.message, [
    super.details,
    super.code,
    super.statusCode,
  ]);
}

SdkException createExceptionFromCode(
  String code,
  String message, [
  String? details,
]) {
  final normalizedCode = code.toUpperCase();
  if (normalizedCode.contains('NETWORK') || normalizedCode == 'TIMEOUT') {
    return NetworkException(message, details, code);
  }
  if (normalizedCode.contains('AUTH') ||
      normalizedCode == 'INVALID_CREDENTIALS') {
    return AuthenticationException(message, details, code);
  }
  if (normalizedCode.contains('FILE')) {
    return FileOperationException(message, details, code);
  }
  if (normalizedCode.contains('INPUT')) {
    return InvalidInputException(message, details, code);
  }
  if (normalizedCode.contains('CANCEL')) {
    return OperationCancelledException(message, details, code);
  }
  if (normalizedCode.contains('STORAGE')) {
    return StorageException(message, details, code);
  }
  return UnknownException(message, details, code);
}
