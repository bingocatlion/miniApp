import 'dart:ffi' as ffi;
import 'dart:io' as io;
import 'dart:isolate';

import 'package:path/path.dart' as path;

typedef PlatformPortNotice = ffi.Void Function(ffi.Uint64);
typedef PlatformResultNotice = ffi.Void Function(
    ffi.Uint64, ffi.Int32, ffi.Pointer<ffi.Char>);
typedef _Host = ffi.Pointer<ffi.Void>;
typedef _String = ffi.Pointer<ffi.Char>;
typedef _Port = ffi.Pointer<ffi.NativeFunction<PlatformPortNotice>>;
typedef _Result = ffi.Pointer<ffi.NativeFunction<PlatformResultNotice>>;

/// Dart-specific listener transport. The native library embeds the shared C ABI.
class PlatformHostBindings {
  final ffi.DynamicLibrary _library;

  PlatformHostBindings._(this._library);

  /// Loads the platform host library from the package or a local build.
  static Future<PlatformHostBindings> load() async {
    const configured = String.fromEnvironment('MP_SDK_PLATFORM_LIB_PATH');
    final override = configured.isNotEmpty
        ? configured
        : io.Platform.environment['MP_SDK_PLATFORM_LIB_PATH'];
    if (override != null && override.isNotEmpty) {
      return PlatformHostBindings._(
        ffi.DynamicLibrary.open(io.File(override).absolute.path),
      );
    }
    if (io.Platform.isIOS) {
      return PlatformHostBindings._(ffi.DynamicLibrary.process());
    }
    final name = io.Platform.isMacOS
        ? 'libmp_sdk_dart_platform.dylib'
        : io.Platform.isWindows
            ? 'mp_sdk_dart_platform.dll'
            : 'libmp_sdk_dart_platform.so';
    final bundled = await _bundledLibrary(name);
    if (bundled != null) {
      return PlatformHostBindings._(ffi.DynamicLibrary.open(bundled));
    }
    return PlatformHostBindings._(ffi.DynamicLibrary.open(name));
  }

  /// Locates an embedded desktop library or the artifact in the Dart package.
  static Future<String?> _bundledLibrary(String name) async {
    final platform = switch (ffi.Abi.current()) {
      ffi.Abi.linuxX64 => 'linux-x64',
      ffi.Abi.linuxArm64 => 'linux-arm64',
      ffi.Abi.macosX64 => 'macos-x64',
      ffi.Abi.macosArm64 => 'macos-arm64',
      ffi.Abi.windowsX64 => 'windows-x64',
      _ => null,
    };
    if (platform == null) return null;

    final executableDir = path.dirname(io.Platform.resolvedExecutable);
    final executableLibrary = switch (io.Platform.operatingSystem) {
      'macos' => path.join(executableDir, '..', 'Frameworks', name),
      'linux' => path.join(executableDir, 'lib', name),
      _ => path.join(executableDir, name),
    };
    if (io.File(executableLibrary).existsSync()) {
      return path.normalize(executableLibrary);
    }

    final uri = await Isolate.resolvePackageUri(
      Uri.parse('package:mp_sdk/native/$platform/$name'),
    );
    if (uri == null || uri.scheme != 'file') return null;
    final artifact = io.File.fromUri(uri);
    return artifact.existsSync() ? artifact.path : null;
  }

  late final create = _library.lookupFunction<
      _Host Function(_String, _Port, ffi.Pointer<_String>),
      _Host Function(_String, _Port, ffi.Pointer<_String>)>(
    'mp_sdk_ffi_dart_create',
  );
  late final free =
      _library.lookupFunction<ffi.Void Function(_Host), void Function(_Host)>(
    'mp_sdk_ffi_dart_free',
  );
  late final freeString = _library
      .lookupFunction<ffi.Void Function(_String), void Function(_String)>(
    'mp_sdk_ffi_free_string',
  );
  late final invoke = _library.lookupFunction<
      ffi.Void Function(_Host, ffi.Uint64, _String, _String, _String, _Result),
      void Function(_Host, int, _String, _String, _String, _Result)>(
    'mp_sdk_ffi_dart_invoke',
  );
  late final portRequest = _library.lookupFunction<
      _String Function(_Host, ffi.Uint64),
      _String Function(_Host, int)>('mp_sdk_ffi_dart_port_request');
  late final portComplete = _library.lookupFunction<
      ffi.Int32 Function(_Host, ffi.Uint64, ffi.Int32, _String),
      int Function(_Host, int, int, _String)>('mp_sdk_ffi_dart_port_complete');
}
