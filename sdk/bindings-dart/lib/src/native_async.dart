import 'dart:async';
import 'dart:ffi' as ffi;
import 'dart:typed_data';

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

/// Copies native bytes to Dart memory and releases the transferred allocation.
Future<Uint8List?> awaitNativeBytes(
  bindings.MpSdkBindings sdk,
  int Function(bindings.BytesResultCallbackPointer) submit,
  void Function(int, String?) checkError,
) async {
  final result = Completer<Uint8List?>();
  final callback =
      ffi.NativeCallable<bindings.BytesResultCallbackNative>.listener(
    (int code, ffi.Pointer<ffi.Uint8> data, int len,
        ffi.Pointer<ffi.Char> err) {
      try {
        final detail =
            err == ffi.nullptr ? null : err.cast<Utf8>().toDartString();
        checkError(code, detail);
        result.complete(data == ffi.nullptr || len == 0
            ? null
            : Uint8List.fromList(data.asTypedList(len)));
      } catch (error, trace) {
        result.completeError(error, trace);
      } finally {
        if (data != ffi.nullptr) sdk.mp_sdk_ffi_free_bytes(data);
        if (err != ffi.nullptr) sdk.mp_sdk_ffi_free_string(err);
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

/// Awaits native initialization and takes ownership of the returned handle.
Future<ffi.Pointer<ffi.Void>> awaitNativeHandle(
  bindings.MpSdkBindings sdk,
  int Function(bindings.HandleResultCallbackPointer) submit,
  void Function(int, String?) checkError,
) async {
  final result = Completer<ffi.Pointer<ffi.Void>>();
  final callback =
      ffi.NativeCallable<bindings.HandleResultCallbackNative>.listener(
    (int code, ffi.Pointer<ffi.Void> handle, ffi.Pointer<ffi.Char> err) {
      try {
        final detail =
            err == ffi.nullptr ? null : err.cast<Utf8>().toDartString();
        checkError(code, detail);
        result.complete(handle);
      } catch (error, trace) {
        result.completeError(error, trace);
      } finally {
        if (err != ffi.nullptr) sdk.mp_sdk_ffi_free_string(err);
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

/// Erases a temporary UTF-8 credential after the native bridge copies it.
void freeNativeSecret(ffi.Pointer<Utf8> value) {
  if (value == ffi.nullptr) return;
  final length = value.length;
  value.cast<ffi.Uint8>().asTypedList(length).fillRange(0, length, 0);
  malloc.free(value);
}
