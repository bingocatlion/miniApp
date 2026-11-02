/// Deprecated guard for the removed mock file manager.
///
/// This library is not exported by `package:mp_sdk/mp_sdk.dart`.
/// Production and integration tests must use the FFI-backed file transfer API.
library mp_sdk.file_manager_mock;

import 'dart:typed_data';

import 'types.dart';

const String _removedMockMessage =
    'file_manager_mock.dart was removed from the production SDK package. '
    'Use package:mp_sdk/mp_sdk.dart with the FFI-backed FileManager, '
    'or place test doubles under test/support in the consuming application.';

UnsupportedError _removedMockError() => UnsupportedError(_removedMockMessage);

@Deprecated('Use the FFI-backed FileManager from package:mp_sdk/mp_sdk.dart.')
class FileManager {
  FileManager(SdkConfig config) {
    throw _removedMockError();
  }

  Future<void> initialize() async => throw _removedMockError();

  Future<String> uploadFile(
    Uint8List fileData,
    String filename, {
    ProgressCallback? onProgress,
  }) async =>
      throw _removedMockError();

  Future<String> uploadLargeFile(
    Uint8List fileData,
    String filename, {
    ProgressCallback? onProgress,
  }) async =>
      throw _removedMockError();

  Future<Uint8List> downloadFile(
    String fileId, {
    ProgressCallback? onProgress,
  }) async =>
      throw _removedMockError();

  Future<void> resumeUpload(
    String uploadId, {
    ProgressCallback? onProgress,
  }) async =>
      throw _removedMockError();

  Future<void> cancelOperation(String operationId) async =>
      throw _removedMockError();

  Future<Object> getFileInfo(String fileId) async => throw _removedMockError();

  Future<void> deleteFile(String fileId) async => throw _removedMockError();

  Future<void> clearCache() async => throw _removedMockError();

  int get cacheSize => throw _removedMockError();

  void dispose() {}
}
