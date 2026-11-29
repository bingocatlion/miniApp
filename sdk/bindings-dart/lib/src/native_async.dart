import 'dart:async';
import 'dart:ffi' as ffi;

import 'package:ffi/ffi.dart';

import 'bindings.dart' as bindings;

/// Owns the callback and its transferred string until one native result arrives.
Future<String?> awaitNativeString(
  bindings.MpSdkBindings sdk,
  int Function(bindings.StringResultCallbackPointer) submit,
  void Function(int, String?) checkError,
) async {
  final result = Completer<String?>();
  final callback =
      ffi.NativeCallable<bindings.StringResultCallbackNative>.listener(
    (int code, ffi.Pointer<ffi.Char> ptr) {
      try {
        final payload =
            ptr == ffi.nullptr ? null : ptr.cast<Utf8>().toDartString();
        checkError(code, payload);
        result.complete(payload);
      } catch (error, trace) {
        result.completeError(error, trace);
      } finally {
        if (ptr != ffi.nullptr) sdk.mp_sdk_ffi_free_string(ptr);
      }
    },
  );
  try {
    checkError(submit(callback.nativeFunction), null);
    return await result.future;
  } finally {
    callback.close();
  }
}
