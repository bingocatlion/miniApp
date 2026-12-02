import 'dart:ffi';
import 'dart:io';

/// Checks the real library's isolate-safe entry point before live auth.
void main(List<String> args) {
  final library = DynamicLibrary.open(File(args.single).absolute.path);
  if (!library.providesSymbol('mp_sdk_ffi_dart_create')) {
    stderr.writeln(
        'Dart cannot start the platform SDK with asynchronous host ports');
    exitCode = 1;
  }
}
