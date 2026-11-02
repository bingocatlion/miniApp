import 'dart:io';

import 'package:test/test.dart';
import 'package:mp_sdk/src/library_loader.dart';

void main() {
  test('loads native SDK library from MP_SDK_FFI_LIB_PATH', () {
    final libraryPath = const String.fromEnvironment(
          'MP_SDK_FFI_LIB_PATH',
        ).isNotEmpty
        ? const String.fromEnvironment('MP_SDK_FFI_LIB_PATH')
        : Platform.environment['MP_SDK_FFI_LIB_PATH'];
    if (libraryPath == null || libraryPath.isEmpty) {
      markTestSkipped('MP_SDK_FFI_LIB_PATH is not set');
      return;
    }

    expect(File(libraryPath).existsSync(), isTrue);
    expect(LibraryLoader.isLibraryLoaded(), isTrue);
    expect(LibraryLoader.getSdkVersion(), isNot('0.1.0-mock'));
  });
}
