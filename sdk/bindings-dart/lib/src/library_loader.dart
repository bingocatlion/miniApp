import 'dart:ffi' as ffi;
import 'dart:io' as io;
import 'package:path/path.dart' as path;
import 'package:ffi/ffi.dart';

/// Library loader for Owl SDK native libraries
/// 
/// This class handles platform-specific loading of the native Owl SDK
/// dynamic libraries across different platforms (Android, iOS, macOS, Windows, Linux).
class LibraryLoader {
  static ffi.DynamicLibrary? _library;
  static const String _libraryPathEnvKey = 'MP_SDK_FFI_LIB_PATH';
  static const String _libraryPathDefine =
      String.fromEnvironment(_libraryPathEnvKey);
  static const String fallbackSdkVersion = '0.1.0';
  
  /// Get the loaded library instance
  static ffi.DynamicLibrary get library {
    _library ??= _loadLibrary();
    return _library!;
  }

  static bool get hasExplicitLibraryPath => _libraryPathOverride() != null;
  
  /// Load the appropriate native library for the current platform
  static ffi.DynamicLibrary _loadLibrary() {
    final overridePath = _libraryPathOverride();
    if (overridePath != null) {
      return ffi.DynamicLibrary.open(overridePath);
    }

    if (io.Platform.isAndroid) {
      return _loadAndroidLibrary();
    } else if (io.Platform.isIOS) {
      return _loadIOSLibrary();
    } else if (io.Platform.isMacOS) {
      return _loadMacOSLibrary();
    } else if (io.Platform.isWindows) {
      return _loadWindowsLibrary();
    } else if (io.Platform.isLinux) {
      return _loadLinuxLibrary();
    } else {
      throw UnsupportedError('Platform ${io.Platform.operatingSystem} is not supported');
    }
  }

  static String? _libraryPathOverride() {
    final definePath = _libraryPathDefine.trim();
    if (definePath.isNotEmpty) {
      return definePath;
    }

    final envPath = io.Platform.environment[_libraryPathEnvKey]?.trim();
    if (envPath != null && envPath.isNotEmpty) {
      return envPath;
    }

    return null;
  }
  
  /// Load library on Android
  static ffi.DynamicLibrary _loadAndroidLibrary() {
    try {
      // Try to load the library from the APK
      return ffi.DynamicLibrary.open('libmp_sdk_ffi.so');
    } catch (e) {
      // Fallback: try alternative names
      try {
        return ffi.DynamicLibrary.open('mp_sdk_ffi.so');
      } catch (e2) {
        throw Exception('Failed to load Android library: $e, $e2');
      }
    }
  }
  
  /// Load library on iOS
  static ffi.DynamicLibrary _loadIOSLibrary() {
    try {
      // On iOS, the library is statically linked into the app
      return ffi.DynamicLibrary.process();
    } catch (e) {
      // Fallback: try to load as dynamic library
      try {
        return ffi.DynamicLibrary.open('libmp_sdk_ffi.dylib');
      } catch (e2) {
        throw Exception('Failed to load iOS library: $e, $e2');
      }
    }
  }
  
  /// Load library on macOS
  static ffi.DynamicLibrary _loadMacOSLibrary() {
    try {
      // First try to load from the bundled library
      final bundledPath = _getBundledLibraryPath('libmp_sdk_ffi.dylib');
      if (bundledPath != null && io.File(bundledPath).existsSync()) {
        return ffi.DynamicLibrary.open(bundledPath);
      }
      
      // Fallback: try system library
      return ffi.DynamicLibrary.open('libmp_sdk_ffi.dylib');
    } catch (e) {
      throw Exception('Failed to load macOS library: $e');
    }
  }
  
  /// Load library on Windows
  static ffi.DynamicLibrary _loadWindowsLibrary() {
    try {
      // First try to load from the bundled library
      final bundledPath = _getBundledLibraryPath('mp_sdk_ffi.dll');
      if (bundledPath != null && io.File(bundledPath).existsSync()) {
        return ffi.DynamicLibrary.open(bundledPath);
      }
      
      // Fallback: try system library
      return ffi.DynamicLibrary.open('mp_sdk_ffi.dll');
    } catch (e) {
      throw Exception('Failed to load Windows library: $e');
    }
  }
  
  /// Load library on Linux
  static ffi.DynamicLibrary _loadLinuxLibrary() {
    try {
      // First try to load from the bundled library
      final bundledPath = _getBundledLibraryPath('libmp_sdk_ffi.so');
      if (bundledPath != null && io.File(bundledPath).existsSync()) {
        return ffi.DynamicLibrary.open(bundledPath);
      }
      
      // Fallback: try system library
      return ffi.DynamicLibrary.open('libmp_sdk_ffi.so');
    } catch (e) {
      throw Exception('Failed to load Linux library: $e');
    }
  }
  
  /// Get the path to a bundled library file
  static String? _getBundledLibraryPath(String libraryName) {
    try {
      // Get the directory where the Dart executable is located
      final executableDir = path.dirname(io.Platform.resolvedExecutable);
      
      // Check common bundled library locations
      final possiblePaths = [
        // For development/testing - relative to the current package
        path.join('lib', 'native', _getPlatformDir(), libraryName),
        path.join(
          path.dirname(path.dirname(io.Platform.script.toFilePath())),
          'lib',
          'native',
          _getPlatformDir(),
          libraryName,
        ),
        path.join(executableDir, 'lib', libraryName),
        path.join(executableDir, libraryName),
        path.join(executableDir, '..', 'lib', libraryName),
        // For Flutter apps
        path.join(executableDir, 'data', 'flutter_assets', 'packages', 'mp_sdk', 'lib', 'native', _getPlatformDir(), libraryName),
      ];
      
      for (final libPath in possiblePaths) {
        final absolutePath = path.absolute(libPath);
        if (io.File(absolutePath).existsSync()) {
          return absolutePath;
        }
      }
      
      return null;
    } catch (e) {
      return null;
    }
  }
  
  /// Get the platform-specific directory name for bundled libraries
  static String _getPlatformDir() {
    if (io.Platform.isMacOS) {
      if (io.Platform.version.contains('arm64')) {
        return 'macos-arm64';
      } else {
        return 'macos-x64';
      }
    } else if (io.Platform.isWindows) {
      return 'windows-x64';
    } else if (io.Platform.isLinux) {
      return 'linux-x64';
    }
    return 'unknown';
  }
  
  /// Check if the library is loaded and functional
  static bool isLibraryLoaded() {
    if (!hasExplicitLibraryPath) {
      return false;
    }
    try {
      final lib = library;
      // Try to call a simple function to verify the library works
      final versionPtr = lib.lookup<ffi.NativeFunction<ffi.Pointer<ffi.Char> Function()>>('mp_sdk_ffi_version');
      final version = versionPtr.asFunction<ffi.Pointer<ffi.Char> Function()>();
      final versionStr = version();
      return versionStr != ffi.nullptr;
    } catch (e) {
      print('Library loading error: $e');
      return false;
    }
  }
  
  /// Get the SDK version from the native library
  static String? getSdkVersion() {
    if (!hasExplicitLibraryPath) {
      return fallbackSdkVersion;
    }
    try {
      final lib = library;
      final versionPtr = lib.lookup<ffi.NativeFunction<ffi.Pointer<ffi.Char> Function()>>('mp_sdk_ffi_version');
      final version = versionPtr.asFunction<ffi.Pointer<ffi.Char> Function()>();
      final versionStrPtr = version();
      
      if (versionStrPtr == ffi.nullptr) {
        return null;
      }
      
      return versionStrPtr.cast<Utf8>().toDartString();
    } catch (e) {
      return null;
    }
  }
}
