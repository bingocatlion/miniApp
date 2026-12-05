import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:mp_sdk/platform_host.dart';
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

  test('starts and closes a Dart host through the shared native library',
      () async {
    const configured = String.fromEnvironment('MP_SDK_PLATFORM_LIB_PATH');
    final libraryPath = configured.isNotEmpty
        ? configured
        : Platform.environment['MP_SDK_PLATFORM_LIB_PATH'];
    final usePackage =
        Platform.environment['MP_SDK_TEST_PLATFORM_PACKAGE'] == '1';
    if (!usePackage && (libraryPath == null || libraryPath.isEmpty)) {
      markTestSkipped('No shared Dart platform library fixture is configured');
      return;
    }
    final directory = await Directory.systemTemp.createTemp('mp-dart-host-');
    addTearDown(() => directory.delete(recursive: true));
    final secret = base64Url.encode(List.filled(32, 31)).split('=').first;
    final sdk = await MpSdk.create(
      hostKey: 'hk_${List.filled(24, 'A').join()}',
      hostSecret: secret,
      baseUrl: Uri.parse('http://127.0.0.1:1'),
      storageRoot: directory.path,
      deviceId: 'dart-platform-artifact-fixture',
      platform: 'android',
      devicePublicKey: Uint8List.fromList(List.filled(32, 13)),
      signDevice: (_) async => throw StateError('unexpected device challenge'),
    );
    try {
      await sdk.onHostLogout();
    } finally {
      final closing = sdk.shutdown();
      expect(identical(closing, sdk.shutdown()), isTrue);
      await closing;
    }
  });
}
