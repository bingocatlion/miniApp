/// Library loading utilities for the Owl SDK Flutter plugin
library mp_sdk_flutter.library_loader;

import 'dart:ffi';
import 'dart:io';
import 'package:path/path.dart' as path;
import 'exceptions.dart';

/// Manages loading of the native Owl SDK library
class LibraryLoader {
  static DynamicLibrary? _library;
  static bool _isLoaded = false;
  static bool _hasSdkSymbols = false;
  static const String _libraryPathEnvKey = 'MP_SDK_FFI_LIB_PATH';

  /// Check if the library is currently loaded
  static bool get isLoaded => _isLoaded;

  /// Check whether the loaded handle exports the SDK C ABI.
  static bool get hasSdkSymbols => _hasSdkSymbols;

  /// Check whether a real SDK native library is available without caching it.
  static bool isNativeLibraryAvailable() {
    try {
      final loaded = _loadPlatformLibrary();
      return _hasRequiredSdkSymbols(loaded);
    } catch (_) {
      return false;
    }
  }

  /// Get the loaded library instance
  static DynamicLibrary get library {
    if (!_isLoaded || _library == null) {
      throw const LibraryLoadException(
          'Native library not loaded. Call loadLibrary() first.');
    }
    return _library!;
  }

  /// Load the native library for the current platform
  static Future<void> loadLibrary() async {
    if (_isLoaded) {
      return; // Already loaded
    }

    try {
      final loaded = _loadPlatformLibrary();
      _hasSdkSymbols = _hasRequiredSdkSymbols(loaded);
      _library = loaded;
      _isLoaded = true;
    } catch (e) {
      throw LibraryLoadException('Failed to load native library: $e', cause: e);
    }
  }

  /// Load the library for the current platform
  static DynamicLibrary _loadPlatformLibrary() {
    if (Platform.isAndroid) {
      return _loadAndroidLibrary();
    } else if (Platform.isIOS) {
      return _loadIOSLibrary();
    } else if (Platform.isMacOS) {
      return _loadMacOSLibrary();
    } else if (Platform.isWindows) {
      return _loadWindowsLibrary();
    } else if (Platform.isLinux) {
      return _loadLinuxLibrary();
    } else {
      throw LibraryLoadException(
          'Unsupported platform: ${Platform.operatingSystem}');
    }
  }

  static bool _hasRequiredSdkSymbols(DynamicLibrary library) {
    try {
      library.lookup<NativeFunction<Pointer<Char> Function()>>(
        'mp_sdk_ffi_version',
      );
      return true;
    } catch (e) {
      return false;
    }
  }

  /// Load library on Android
  static DynamicLibrary _loadAndroidLibrary() {
    try {
      // Try loading from the standard Android library path
      return DynamicLibrary.open('libmp_sdk_ffi.so');
    } catch (e) {
      throw LibraryLoadException('Failed to load Android library: $e',
          cause: e);
    }
  }

  /// Load library on iOS
  static DynamicLibrary _loadIOSLibrary() {
    try {
      // On iOS, the library is statically linked into the app
      return DynamicLibrary.process();
    } catch (e) {
      throw LibraryLoadException('Failed to load iOS library: $e', cause: e);
    }
  }

  /// Load library on macOS
  static DynamicLibrary _loadMacOSLibrary() {
    final envPath = Platform.environment[_libraryPathEnvKey];
    if (envPath != null && envPath.trim().isNotEmpty) {
      try {
        return DynamicLibrary.open(envPath.trim());
      } catch (e) {
        throw LibraryLoadException(
          'Failed to load macOS library from $_libraryPathEnvKey=$envPath: $e',
          cause: e,
        );
      }
    }

    try {
      // Try multiple possible locations for macOS
      final possiblePaths = [
        'libmp_sdk_ffi.dylib',
        './libmp_sdk_ffi.dylib',
        '../Frameworks/libmp_sdk_ffi.dylib',
        path.join(Platform.resolvedExecutable,
            '../Frameworks/libmp_sdk_ffi.dylib'),
        path.join(Directory.current.path, 'libmp_sdk_ffi.dylib'),
        path.join(Directory.current.path, 'build', 'macos', 'Build', 'Products',
            'Debug', 'libmp_sdk_ffi.dylib'),
      ];

      for (final libPath in possiblePaths) {
        try {
          return DynamicLibrary.open(libPath);
        } catch (_) {
          // Continue to next path
        }
      }

      // Fallback for app-bundled/static linked scenarios.
      try {
        return DynamicLibrary.process();
      } catch (_) {
        throw const LibraryLoadException(
            'macOS library not found in any expected location');
      }
    } catch (e) {
      throw LibraryLoadException('Failed to load macOS library: $e', cause: e);
    }
  }

  /// Load library on Windows
  static DynamicLibrary _loadWindowsLibrary() {
    try {
      // Try multiple possible locations for Windows
      final possiblePaths = [
        'mp_sdk_ffi.dll',
        './mp_sdk_ffi.dll',
        path.join(Directory.current.path, 'mp_sdk_ffi.dll'),
      ];

      for (final libPath in possiblePaths) {
        try {
          return DynamicLibrary.open(libPath);
        } catch (_) {
          // Continue to next path
        }
      }

      throw LibraryLoadException(
          'Windows library not found in any expected location');
    } catch (e) {
      throw LibraryLoadException('Failed to load Windows library: $e',
          cause: e);
    }
  }

  /// Load library on Linux
  static DynamicLibrary _loadLinuxLibrary() {
    try {
      // Try multiple possible locations for Linux
      final possiblePaths = [
        'libmp_sdk_ffi.so',
        './libmp_sdk_ffi.so',
        '/usr/lib/libmp_sdk_ffi.so',
        '/usr/local/lib/libmp_sdk_ffi.so',
        path.join(Directory.current.path, 'libmp_sdk_ffi.so'),
      ];

      for (final libPath in possiblePaths) {
        try {
          return DynamicLibrary.open(libPath);
        } catch (_) {
          // Continue to next path
        }
      }

      throw LibraryLoadException(
          'Linux library not found in any expected location');
    } catch (e) {
      throw LibraryLoadException('Failed to load Linux library: $e', cause: e);
    }
  }

  /// Get platform-specific library information
  static Map<String, String> getPlatformInfo() {
    return {
      'platform': Platform.operatingSystem,
      'architecture': _getArchitecture(),
      'isLoaded': _isLoaded.toString(),
      'libraryPath': _getLibraryPath(),
    };
  }

  /// Get the current architecture
  static String _getArchitecture() {
    if (Platform.isAndroid || Platform.isIOS) {
      // For mobile platforms, we can't easily determine architecture at runtime
      return 'mobile';
    }

    // For desktop platforms, try to determine architecture
    final env = Platform.environment;
    if (env.containsKey('PROCESSOR_ARCHITECTURE')) {
      return env['PROCESSOR_ARCHITECTURE'] ?? 'unknown';
    }
    if (env.containsKey('HOSTTYPE')) {
      return env['HOSTTYPE'] ?? 'unknown';
    }

    return 'unknown';
  }

  /// Get the expected library path for the current platform
  static String _getLibraryPath() {
    if (Platform.isAndroid) {
      return 'libmp_sdk_ffi.so';
    } else if (Platform.isIOS) {
      return 'process (statically linked)';
    } else if (Platform.isMacOS) {
      return 'libmp_sdk_ffi.dylib';
    } else if (Platform.isWindows) {
      return 'mp_sdk_ffi.dll';
    } else if (Platform.isLinux) {
      return 'libmp_sdk_ffi.so';
    } else {
      return 'unknown';
    }
  }

  /// Unload the library (for testing purposes)
  static void unload() {
    _library = null;
    _isLoaded = false;
    _hasSdkSymbols = false;
  }
}
