/// Flutter plugin integration for Owl SDK
/// 
/// This file provides conditional imports to support both Flutter
/// and pure Dart environments.

// Conditional imports for Flutter
import 'flutter_plugin_stub.dart'
  if (dart.library.flutter) 'flutter_plugin_impl.dart';

// Export the MpSdkPlugin class from the appropriate implementation
export 'flutter_plugin_stub.dart'
  if (dart.library.flutter) 'flutter_plugin_impl.dart';