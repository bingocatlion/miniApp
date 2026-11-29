// Hand-maintained Dart FFI surface for the SDK C ABI.
//
// The checked-in generated file had drifted to a stub and no longer exposed
// the functions used by the Dart SDK. Keep this facade small and aligned with
// `mp_sdk_ffi.h`; it can be regenerated later when the toolchain is stable.
// ignore_for_file: type=lint

import 'dart:ffi' as ffi;

final class SdkConfig extends ffi.Struct {
  @ffi.Int64()
  external int app_id;

  external ffi.Pointer<ffi.Char> api_endpoint;

  external ffi.Pointer<ffi.Char> storage_path;

  @ffi.Int32()
  external int preferred_storage_backend;

  @ffi.Uint64()
  external int cache_size_limit;

  @ffi.Uint32()
  external int chunk_size;

  @ffi.Bool()
  external bool enable_auto_retry;

  @ffi.Uint32()
  external int file_transfer_max_connections_per_device;

  @ffi.Uint64()
  external int file_transfer_idle_timeout_ms;

  @ffi.Uint64()
  external int file_transfer_request_timeout_ms;
}

final class Message extends ffi.Struct {
  external ffi.Pointer<ffi.Char> id;
  external ffi.Pointer<ffi.Char> content;
  external ffi.Pointer<ffi.Char> sender;
  external ffi.Pointer<ffi.Char> recipient;

  @ffi.Uint64()
  external int timestamp;
}

final class SdkClient extends ffi.Opaque {}

final class AuthManager extends ffi.Opaque {}

final class FileManager extends ffi.Opaque {}

final class MessagingClient extends ffi.Opaque {}

final class ImClient extends ffi.Opaque {}

final class DartPlatformImSigner extends ffi.Opaque {}

typedef ImPlatformProofCallbackNative = ffi.Void Function(ffi.Uint64, ffi.Size);
typedef ImPlatformProofCallbackPointer
    = ffi.Pointer<ffi.NativeFunction<ImPlatformProofCallbackNative>>;

typedef ImPlatformOpenCallbackNative = ffi.Void Function(
    ffi.Int32, ffi.Pointer<ImClient>, ffi.Pointer<ffi.Char>);
typedef ImPlatformOpenCallbackPointer
    = ffi.Pointer<ffi.NativeFunction<ImPlatformOpenCallbackNative>>;

typedef StringResultCallbackNative = ffi.Void Function(
    ffi.Int32, ffi.Pointer<ffi.Char>);
typedef StringResultCallbackPointer
    = ffi.Pointer<ffi.NativeFunction<StringResultCallbackNative>>;

typedef BytesResultCallbackNative = ffi.Void Function(
    ffi.Int32, ffi.Pointer<ffi.Uint8>, ffi.Size, ffi.Pointer<ffi.Char>);
typedef BytesResultCallbackPointer
    = ffi.Pointer<ffi.NativeFunction<BytesResultCallbackNative>>;

typedef HandleResultCallbackNative = ffi.Void Function(
    ffi.Int32, ffi.Pointer<ffi.Void>, ffi.Pointer<ffi.Char>);
typedef HandleResultCallbackPointer
    = ffi.Pointer<ffi.NativeFunction<HandleResultCallbackNative>>;

final class FileClient extends ffi.Opaque {}

typedef DartUpdateCallbackNative = ffi.Void Function(
  ffi.Pointer<ffi.Void>,
  ffi.Pointer<ffi.Char>,
  ffi.Pointer<ffi.Char>,
);

typedef DartUpdateCallbackDart = void Function(
  ffi.Pointer<ffi.Void>,
  ffi.Pointer<ffi.Char>,
  ffi.Pointer<ffi.Char>,
);

abstract class SdkError {
  static const int SDK_ERROR_NONE = 0;
  static const int SDK_ERROR_NETWORK = 1;
  static const int SDK_ERROR_AUTHENTICATION = 2;
  static const int SDK_ERROR_FILE_OPERATION = 3;
  static const int SDK_ERROR_INVALID_INPUT = 4;
  static const int SDK_ERROR_OPERATION_CANCELLED = 5;
  static const int SDK_ERROR_STORAGE = 6;
  static const int SDK_ERROR_UNKNOWN = 7;
  static const int SDK_ERROR_FEATURE_NOT_SUPPORTED = 8;
  static const int SDK_ERROR_API = 9;
}

abstract class ConnectionState {
  static const int CONNECTION_STATE_CONNECTED = 0;
  static const int CONNECTION_STATE_DISCONNECTED = 1;
  static const int CONNECTION_STATE_CONNECTING = 2;
  static const int CONNECTION_STATE_RECONNECTING = 3;
}

class MpSdkBindings {
  MpSdkBindings(this._library);

  final ffi.DynamicLibrary _library;

  late final mp_sdk_ffi_im_client_new_async = _library.lookupFunction<
      ffi.Int32 Function(ffi.Int64, ffi.Pointer<ffi.Char>,
          ffi.Pointer<ffi.Char>, ImPlatformOpenCallbackPointer),
      int Function(int, ffi.Pointer<ffi.Char>, ffi.Pointer<ffi.Char>,
          ImPlatformOpenCallbackPointer)>('mp_sdk_ffi_im_client_new_async');

  late final mp_sdk_ffi_im_platform_signer_new = _library.lookupFunction<
      ffi.Pointer<DartPlatformImSigner> Function(ImPlatformProofCallbackPointer),
      ffi.Pointer<DartPlatformImSigner> Function(ImPlatformProofCallbackPointer)>(
    'mp_sdk_ffi_im_platform_signer_new',
  );

  late final mp_sdk_ffi_im_platform_signer_close = _library.lookupFunction<
      ffi.Void Function(ffi.Pointer<DartPlatformImSigner>),
      void Function(ffi.Pointer<DartPlatformImSigner>)>(
    'mp_sdk_ffi_im_platform_signer_close',
  );

  late final mp_sdk_ffi_im_platform_signer_read = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<DartPlatformImSigner>, ffi.Uint64,
          ffi.Pointer<ffi.Uint8>, ffi.Size),
      int Function(ffi.Pointer<DartPlatformImSigner>, int, ffi.Pointer<ffi.Uint8>,
          int)>('mp_sdk_ffi_im_platform_signer_read');

  late final mp_sdk_ffi_im_platform_signer_complete = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<DartPlatformImSigner>, ffi.Uint64,
          ffi.Pointer<ffi.Uint8>, ffi.Size),
      int Function(ffi.Pointer<DartPlatformImSigner>, int, ffi.Pointer<ffi.Uint8>,
          int)>('mp_sdk_ffi_im_platform_signer_complete');

  late final mp_sdk_ffi_im_client_from_platform = _library.lookupFunction<
      ffi.Int32 Function(
          ffi.Pointer<ffi.Char>, ffi.Pointer<ffi.Char>, ffi.Pointer<ffi.Char>,
          ffi.Pointer<ffi.Char>, ffi.Pointer<ffi.Uint8>, ffi.Size,
          ffi.Pointer<DartPlatformImSigner>, ImPlatformOpenCallbackPointer),
      int Function(
          ffi.Pointer<ffi.Char>, ffi.Pointer<ffi.Char>, ffi.Pointer<ffi.Char>,
          ffi.Pointer<ffi.Char>, ffi.Pointer<ffi.Uint8>, int,
          ffi.Pointer<DartPlatformImSigner>,
          ImPlatformOpenCallbackPointer)>('mp_sdk_ffi_im_client_from_platform');

  late final mp_sdk_ffi_im_client_free = _library.lookupFunction<
      ffi.Void Function(ffi.Pointer<ImClient>),
      void Function(ffi.Pointer<ImClient>)>('mp_sdk_ffi_im_client_free');

  late final mp_sdk_ffi_im_client_register_push_token_async =
      _library.lookupFunction<
          ffi.Int32 Function(ffi.Pointer<ImClient>, ffi.Int32,
              ffi.Pointer<ffi.Char>, StringResultCallbackPointer),
          int Function(ffi.Pointer<ImClient>, int, ffi.Pointer<ffi.Char>,
              StringResultCallbackPointer)>(
    'mp_sdk_ffi_im_client_register_push_token_async',
  );

  late final mp_sdk_ffi_im_client_on_host_logout_async =
      _library.lookupFunction<
          ffi.Int32 Function(ffi.Pointer<ImClient>, StringResultCallbackPointer),
          int Function(ffi.Pointer<ImClient>, StringResultCallbackPointer)>(
    'mp_sdk_ffi_im_client_on_host_logout_async',
  );

  late final mp_sdk_ffi_im_client_configure_outbox = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<ImClient>, ffi.Pointer<ffi.Char>,
          StringResultCallbackPointer),
      int Function(ffi.Pointer<ImClient>, ffi.Pointer<ffi.Char>,
          StringResultCallbackPointer)>('mp_sdk_ffi_im_client_configure_outbox');

  late final mp_sdk_ffi_im_client_send = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<ImClient>, ffi.Pointer<ffi.Char>,
          ffi.Pointer<ffi.Char>, ffi.Pointer<ffi.Char>, StringResultCallbackPointer),
      int Function(ffi.Pointer<ImClient>, ffi.Pointer<ffi.Char>,
          ffi.Pointer<ffi.Char>, ffi.Pointer<ffi.Char>,
          StringResultCallbackPointer)>('mp_sdk_ffi_im_client_send');

  late final mp_sdk_ffi_im_client_send_status = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<ImClient>, ffi.Pointer<ffi.Char>,
          StringResultCallbackPointer),
      int Function(ffi.Pointer<ImClient>, ffi.Pointer<ffi.Char>,
          StringResultCallbackPointer)>('mp_sdk_ffi_im_client_send_status');

  late final mp_sdk_ffi_im_client_disconnect = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<ImClient>, StringResultCallbackPointer),
      int Function(ffi.Pointer<ImClient>,
          StringResultCallbackPointer)>('mp_sdk_ffi_im_client_disconnect');

  late final mp_sdk_ffi_create_client = _library.lookupFunction<
      ffi.Pointer<SdkClient> Function(SdkConfig),
      ffi.Pointer<SdkClient> Function(
          SdkConfig)>('mp_sdk_ffi_create_client');

  late final mp_sdk_ffi_client_free = _library.lookupFunction<
      ffi.Void Function(ffi.Pointer<SdkClient>),
      void Function(ffi.Pointer<SdkClient>)>('mp_sdk_ffi_client_free');

  late final mp_sdk_ffi_client_is_ready = _library.lookupFunction<
      ffi.Bool Function(ffi.Pointer<SdkClient>),
      bool Function(ffi.Pointer<SdkClient>)>('mp_sdk_ffi_client_is_ready');

  late final mp_sdk_ffi_client_initialize_async = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<SdkClient>, StringResultCallbackPointer),
      int Function(ffi.Pointer<SdkClient>, StringResultCallbackPointer)>(
    'mp_sdk_ffi_client_initialize_async',
  );

  late final mp_sdk_ffi_client_shutdown_async = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<SdkClient>, StringResultCallbackPointer),
      int Function(ffi.Pointer<SdkClient>, StringResultCallbackPointer)>(
    'mp_sdk_ffi_client_shutdown_async',
  );

  late final mp_sdk_ffi_client_on_app_background_async = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<SdkClient>, StringResultCallbackPointer),
      int Function(ffi.Pointer<SdkClient>, StringResultCallbackPointer)>(
    'mp_sdk_ffi_client_on_app_background_async',
  );

  late final mp_sdk_ffi_client_on_app_foreground_async = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<SdkClient>, StringResultCallbackPointer),
      int Function(ffi.Pointer<SdkClient>, StringResultCallbackPointer)>(
    'mp_sdk_ffi_client_on_app_foreground_async',
  );

  late final mp_sdk_ffi_client_get_lifecycle_state_async = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<SdkClient>, StringResultCallbackPointer),
      int Function(ffi.Pointer<SdkClient>, StringResultCallbackPointer)>(
    'mp_sdk_ffi_client_get_lifecycle_state_async',
  );

  late final mp_sdk_ffi_client_kv_set_async = _library.lookupFunction<
      ffi.Int32 Function(
        ffi.Pointer<SdkClient>,
        ffi.Pointer<ffi.Char>,
        ffi.Pointer<ffi.Uint8>,
        ffi.Size,
        StringResultCallbackPointer,
      ),
      int Function(
        ffi.Pointer<SdkClient>,
        ffi.Pointer<ffi.Char>,
        ffi.Pointer<ffi.Uint8>,
        int,
        StringResultCallbackPointer,
      )>('mp_sdk_ffi_client_kv_set_async');

  late final mp_sdk_ffi_client_kv_get_async = _library.lookupFunction<
      ffi.Int32 Function(
        ffi.Pointer<SdkClient>,
        ffi.Pointer<ffi.Char>,
        BytesResultCallbackPointer,
      ),
      int Function(
        ffi.Pointer<SdkClient>,
        ffi.Pointer<ffi.Char>,
        BytesResultCallbackPointer,
      )>('mp_sdk_ffi_client_kv_get_async');

  late final mp_sdk_ffi_client_kv_delete_async = _library.lookupFunction<
      ffi.Int32 Function(
        ffi.Pointer<SdkClient>,
        ffi.Pointer<ffi.Char>,
        StringResultCallbackPointer,
      ),
      int Function(
        ffi.Pointer<SdkClient>,
        ffi.Pointer<ffi.Char>,
        StringResultCallbackPointer,
      )>('mp_sdk_ffi_client_kv_delete_async');

  late final mp_sdk_ffi_client_pending_request_count_async = _library.lookupFunction<
      ffi.Int32 Function(
        ffi.Pointer<SdkClient>,
        StringResultCallbackPointer,
      ),
      int Function(
        ffi.Pointer<SdkClient>,
        StringResultCallbackPointer,
      )>('mp_sdk_ffi_client_pending_request_count_async');

  late final mp_sdk_ffi_client_get_pending_requests_json_async = _library.lookupFunction<
      ffi.Int32 Function(
        ffi.Pointer<SdkClient>,
        StringResultCallbackPointer,
      ),
      int Function(
        ffi.Pointer<SdkClient>,
        StringResultCallbackPointer,
      )>('mp_sdk_ffi_client_get_pending_requests_json_async');

  late final mp_sdk_ffi_client_sync_p2p_mailbox_once_json_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            ffi.Int64,
            ffi.Int64,
            ffi.Int32,
            ffi.Uint64,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            int,
            int,
            int,
            int,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_client_sync_p2p_mailbox_once_json_async');

  late final mp_sdk_ffi_record_p2p_call_media_commands_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_record_p2p_call_media_commands_json');

  late final mp_sdk_ffi_client_trigger_updates_sync_once_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_client_trigger_updates_sync_once_async');

  late final mp_sdk_ffi_client_get_e2ee_metrics_snapshot_json_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_client_get_e2ee_metrics_snapshot_json_async');

  late final mp_sdk_ffi_client_configure_protocol_runtime_with_storage_and_app_id_async =
      _library.lookupFunction<
              ffi.Int32 Function(
                ffi.Pointer<SdkClient>,
                ffi.Pointer<ffi.Char>,
                ffi.Pointer<ffi.Char>,
                ffi.Pointer<ffi.Char>,
                ffi.Int32,
                ffi.Pointer<ffi.Char>,
                ffi.Int64,
                StringResultCallbackPointer,
              ),
              int Function(
                ffi.Pointer<SdkClient>,
                ffi.Pointer<ffi.Char>,
                ffi.Pointer<ffi.Char>,
                ffi.Pointer<ffi.Char>,
                int,
                ffi.Pointer<ffi.Char>,
                int,
                StringResultCallbackPointer,
              )>(
          'mp_sdk_ffi_client_configure_protocol_runtime_with_storage_and_app_id_async');

  late final mp_sdk_ffi_client_retry_all_failed_requests_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_client_retry_all_failed_requests_async');

  late final mp_sdk_ffi_client_set_update_listener_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            ffi.Pointer<ffi.Void>,
            ffi.Pointer<ffi.NativeFunction<DartUpdateCallbackNative>>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            ffi.Pointer<ffi.Void>,
            ffi.Pointer<ffi.NativeFunction<DartUpdateCallbackNative>>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_client_set_update_listener_async');

  late final mp_sdk_ffi_client_drain_file_runtime_diagnostics_json_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_client_drain_file_runtime_diagnostics_json_async');

  late final mp_sdk_ffi_messaging_client_set_update_listener =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Void>,
            ffi.Pointer<ffi.NativeFunction<DartUpdateCallbackNative>>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Void>,
            ffi.Pointer<ffi.NativeFunction<DartUpdateCallbackNative>>,
          )>('mp_sdk_ffi_messaging_client_set_update_listener');

  late final mp_sdk_ffi_messaging_client_clear_update_listener =
      _library.lookupFunction<ffi.Int32 Function(ffi.Pointer<MessagingClient>),
          int Function(ffi.Pointer<MessagingClient>)>(
    'mp_sdk_ffi_messaging_client_clear_update_listener',
  );

  late final mp_sdk_ffi_client_e2ee_runtime_capabilities_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_client_e2ee_runtime_capabilities_json');

  late final mp_sdk_ffi_client_e2ee_init_private_runtime =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            ffi.Int64,
            ffi.Pointer<ffi.Char>,
            ffi.Int32,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            int,
            ffi.Pointer<ffi.Char>,
            int,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
          )>('mp_sdk_ffi_client_e2ee_init_private_runtime');

  late final mp_sdk_ffi_client_e2ee_attach_private_runtime_to_updates =
      _library.lookupFunction<ffi.Int32 Function(ffi.Pointer<SdkClient>),
          int Function(ffi.Pointer<SdkClient>)>(
    'mp_sdk_ffi_client_e2ee_attach_private_runtime_to_updates',
  );

  late final mp_sdk_ffi_client_e2ee_set_chat_peer_mapping =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            ffi.Int64,
            ffi.Int64,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            int,
            int,
          )>('mp_sdk_ffi_client_e2ee_set_chat_peer_mapping');

  late final mp_sdk_ffi_client_e2ee_set_chat_peer_candidates =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            ffi.Int64,
            ffi.Pointer<ffi.Int64>,
            ffi.Size,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            int,
            ffi.Pointer<ffi.Int64>,
            int,
          )>('mp_sdk_ffi_client_e2ee_set_chat_peer_candidates');

  late final mp_sdk_ffi_client_e2ee_encrypt_private_with_auto_session =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Int64,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Pointer<ffi.Pointer<ffi.Uint8>>,
            ffi.Pointer<ffi.Size>,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            ffi.Pointer<ffi.Char>,
            int,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Uint8>,
            int,
            ffi.Pointer<ffi.Pointer<ffi.Uint8>>,
            ffi.Pointer<ffi.Size>,
          )>('mp_sdk_ffi_client_e2ee_encrypt_private_with_auto_session');

  late final mp_sdk_ffi_client_e2ee_decrypt_private =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<SdkClient>,
            ffi.Int64,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Pointer<ffi.Pointer<ffi.Uint8>>,
            ffi.Pointer<ffi.Size>,
          ),
          int Function(
            ffi.Pointer<SdkClient>,
            int,
            ffi.Pointer<ffi.Uint8>,
            int,
            ffi.Pointer<ffi.Pointer<ffi.Uint8>>,
            ffi.Pointer<ffi.Size>,
          )>('mp_sdk_ffi_client_e2ee_decrypt_private');

  late final mp_sdk_ffi_file_client_new = _library.lookupFunction<
      ffi.Pointer<FileClient> Function(
        ffi.Pointer<ffi.Char>,
        ffi.Pointer<AuthManager>,
      ),
      ffi.Pointer<FileClient> Function(
        ffi.Pointer<ffi.Char>,
        ffi.Pointer<AuthManager>,
      )>('mp_sdk_ffi_file_client_new');

  late final mp_sdk_ffi_file_client_free = _library.lookupFunction<
      ffi.Void Function(ffi.Pointer<FileClient>),
      void Function(
          ffi.Pointer<FileClient>)>('mp_sdk_ffi_file_client_free');

  late final mp_sdk_ffi_file_client_set_app_id = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<FileClient>, ffi.Int64),
      int Function(ffi.Pointer<FileClient>, int)>(
    'mp_sdk_ffi_file_client_set_app_id',
  );

  late final mp_sdk_ffi_file_client_get_app_id = _library.lookupFunction<
      ffi.Int64 Function(ffi.Pointer<FileClient>),
      int Function(ffi.Pointer<FileClient>)>(
    'mp_sdk_ffi_file_client_get_app_id',
  );

  late final mp_sdk_ffi_file_client_upload_with_progress_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileClient>,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<FileClient>,
            ffi.Pointer<ffi.Uint8>,
            int,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_file_client_upload_with_progress_async');

  late final mp_sdk_ffi_file_client_download_with_progress_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileClient>,
            ffi.Pointer<ffi.Char>,
            BytesResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<FileClient>,
            ffi.Pointer<ffi.Char>,
            BytesResultCallbackPointer,
          )>('mp_sdk_ffi_file_client_download_with_progress_async');

  late final mp_sdk_ffi_file_client_cancel_operation_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileClient>,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<FileClient>,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_file_client_cancel_operation_async');

  late final mp_sdk_ffi_file_client_drain_file_runtime_diagnostics_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileClient>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileClient>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_client_drain_file_runtime_diagnostics_json');

  late final mp_sdk_ffi_file_manager_new_async = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<FileClient>, HandleResultCallbackPointer),
      int Function(ffi.Pointer<FileClient>, HandleResultCallbackPointer)>(
    'mp_sdk_ffi_file_manager_new_async',
  );

  late final mp_sdk_ffi_file_manager_free = _library.lookupFunction<
      ffi.Void Function(ffi.Pointer<FileManager>),
      void Function(ffi.Pointer<FileManager>)>(
    'mp_sdk_ffi_file_manager_free',
  );

  late final mp_sdk_ffi_file_manager_upload_large_file_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Uint8>,
            int,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_file_manager_upload_large_file_async');

  late final mp_sdk_ffi_file_manager_download_file_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            BytesResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            BytesResultCallbackPointer,
          )>('mp_sdk_ffi_file_manager_download_file_async');

  late final mp_sdk_ffi_file_manager_enqueue_upload_file_json_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Uint8>,
            int,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_file_manager_enqueue_upload_file_json_async');

  late final mp_sdk_ffi_file_manager_enqueue_download_file_json_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_file_manager_enqueue_download_file_json_async');

  late final mp_sdk_ffi_file_manager_enqueue_download_file_to_path_json_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_file_manager_enqueue_download_file_to_path_json_async');

  late final mp_sdk_ffi_file_manager_prepare_local_file_from_bytes_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Uint8>,
            int,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_prepare_local_file_from_bytes_json');

  late final mp_sdk_ffi_file_manager_upload_cached_file_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_upload_cached_file_json');

  late final mp_sdk_ffi_file_manager_prepare_and_upload_file_from_bytes_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Uint8>,
            int,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>(
    'mp_sdk_ffi_file_manager_prepare_and_upload_file_from_bytes_json',
  );

  late final mp_sdk_ffi_file_manager_pause_transfer_async =
      _fileManagerStringArgumentAsync('mp_sdk_ffi_file_manager_pause_transfer_async');
  late final mp_sdk_ffi_file_manager_resume_transfer_async =
      _fileManagerStringArgumentAsync('mp_sdk_ffi_file_manager_resume_transfer_async');
  late final mp_sdk_ffi_file_manager_cancel_transfer_async =
      _fileManagerStringArgumentAsync('mp_sdk_ffi_file_manager_cancel_transfer_async');
  late final mp_sdk_ffi_file_manager_retry_transfer_async =
      _fileManagerStringArgumentAsync('mp_sdk_ffi_file_manager_retry_transfer_async');
  late final mp_sdk_ffi_file_manager_remove_transfer_async =
      _fileManagerStringArgumentAsync('mp_sdk_ffi_file_manager_remove_transfer_async');
  late final mp_sdk_ffi_file_manager_get_transfer_task_json_async =
      _fileManagerStringArgumentAsync('mp_sdk_ffi_file_manager_get_transfer_task_json_async');
  late final mp_sdk_ffi_file_manager_pause_all_uploads_async =
      _fileManagerNoArgAsync('mp_sdk_ffi_file_manager_pause_all_uploads_async');
  late final mp_sdk_ffi_file_manager_pause_all_downloads_async =
      _fileManagerNoArgAsync('mp_sdk_ffi_file_manager_pause_all_downloads_async');
  late final mp_sdk_ffi_file_manager_resume_all_uploads_async =
      _fileManagerNoArgAsync('mp_sdk_ffi_file_manager_resume_all_uploads_async');
  late final mp_sdk_ffi_file_manager_resume_all_downloads_async =
      _fileManagerNoArgAsync('mp_sdk_ffi_file_manager_resume_all_downloads_async');

  late final mp_sdk_ffi_file_manager_list_transfer_tasks_json_async =
      _library.lookupFunction<
          ffi.Int32 Function(ffi.Pointer<FileManager>, ffi.Int32, ffi.Int32,
              StringResultCallbackPointer),
          int Function(ffi.Pointer<FileManager>, int, int,
              StringResultCallbackPointer)>(
    'mp_sdk_ffi_file_manager_list_transfer_tasks_json_async',
  );

  late final mp_sdk_ffi_file_manager_record_file_send_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_record_file_send_json');

  late final mp_sdk_ffi_file_manager_list_file_send_records_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_list_file_send_records_json');

  late final mp_sdk_ffi_file_manager_remove_file_send_record =
      _fileManagerTaskFn(
    'mp_sdk_ffi_file_manager_remove_file_send_record',
  );

  late final mp_sdk_ffi_file_manager_remove_file_send_records_for_file =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Uint64>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Uint64>,
          )>('mp_sdk_ffi_file_manager_remove_file_send_records_for_file');

  late final mp_sdk_ffi_file_manager_ffmpeg_probe_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_ffmpeg_probe_json');

  late final mp_sdk_ffi_file_manager_media_composition_capabilities_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>(
    'mp_sdk_ffi_file_manager_media_composition_capabilities_json',
  );

  late final mp_sdk_ffi_file_manager_probe_cached_media_json =
      _fileManagerStringResultFn(
    'mp_sdk_ffi_file_manager_probe_cached_media_json',
  );

  late final mp_sdk_ffi_file_manager_probe_cached_file_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_probe_cached_file_json');

  late final mp_sdk_ffi_file_manager_get_or_download_cached_file_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_get_or_download_cached_file_json');

  late final mp_sdk_ffi_file_manager_get_or_download_cached_variant_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_get_or_download_cached_variant_json');

  late final mp_sdk_ffi_file_manager_get_or_prepare_file_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_get_or_prepare_file_json');

  late final mp_sdk_ffi_file_manager_get_or_prepare_media_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_get_or_prepare_media_json');

  late final mp_sdk_ffi_file_manager_release_usable_file =
      _fileManagerTaskFn(
    'mp_sdk_ffi_file_manager_release_usable_file',
  );

  late final mp_sdk_ffi_file_manager_prepare_and_upload_video_with_cover_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>(
    'mp_sdk_ffi_file_manager_prepare_and_upload_video_with_cover_json',
  );

  late final mp_sdk_ffi_file_manager_prepare_and_upload_video_extracting_cover_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>(
    'mp_sdk_ffi_file_manager_prepare_and_upload_video_extracting_cover_json',
  );

  late final mp_sdk_ffi_file_manager_remove_cached_variant_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
          )>('mp_sdk_ffi_file_manager_remove_cached_variant_json');

  late final mp_sdk_ffi_file_manager_remove_cached_file_family =
      _fileManagerTaskFn(
    'mp_sdk_ffi_file_manager_remove_cached_file_family',
  );

  late final mp_sdk_ffi_file_manager_reconcile_cache_index_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_reconcile_cache_index_json');

  late final mp_sdk_ffi_file_manager_decode_cached_webm_first_frame_png =
      _fileManagerStringResultFn(
    'mp_sdk_ffi_file_manager_decode_cached_webm_first_frame_png',
  );

  late final mp_sdk_ffi_file_manager_decode_cached_webm_frame_sequence_json =
      _library.lookupFunction<
              ffi.Int32 Function(
                ffi.Pointer<FileManager>,
                ffi.Pointer<ffi.Char>,
                ffi.Uint32,
                ffi.Uint32,
                ffi.Pointer<ffi.Pointer<ffi.Char>>,
              ),
              int Function(
                ffi.Pointer<FileManager>,
                ffi.Pointer<ffi.Char>,
                int,
                int,
                ffi.Pointer<ffi.Pointer<ffi.Char>>,
              )>(
          'mp_sdk_ffi_file_manager_decode_cached_webm_frame_sequence_json');

  late final mp_sdk_ffi_file_manager_enqueue_media_task_json =
      _fileManagerStringResultFn(
    'mp_sdk_ffi_file_manager_enqueue_media_task_json',
  );

  late final mp_sdk_ffi_file_manager_enqueue_media_composition_json =
      _fileManagerStringResultFn(
    'mp_sdk_ffi_file_manager_enqueue_media_composition_json',
  );

  late final mp_sdk_ffi_file_manager_get_media_task_json =
      _fileManagerStringResultFn(
    'mp_sdk_ffi_file_manager_get_media_task_json',
  );

  late final mp_sdk_ffi_file_manager_list_media_tasks_json =
      _fileManagerStringResultFnNullable(
    'mp_sdk_ffi_file_manager_list_media_tasks_json',
  );

  late final mp_sdk_ffi_file_manager_cancel_media_task = _fileManagerTaskFn(
    'mp_sdk_ffi_file_manager_cancel_media_task',
  );

  late final mp_sdk_ffi_file_manager_set_upload_concurrency_async =
      _library.lookupFunction<
          ffi.Int32 Function(ffi.Pointer<FileManager>, ffi.Uint32, StringResultCallbackPointer),
          int Function(ffi.Pointer<FileManager>, int, StringResultCallbackPointer)>(
    'mp_sdk_ffi_file_manager_set_upload_concurrency_async',
  );

  late final mp_sdk_ffi_file_manager_set_download_concurrency_async =
      _library.lookupFunction<
          ffi.Int32 Function(ffi.Pointer<FileManager>, ffi.Uint32, StringResultCallbackPointer),
          int Function(ffi.Pointer<FileManager>, int, StringResultCallbackPointer)>(
    'mp_sdk_ffi_file_manager_set_download_concurrency_async',
  );

  late final mp_sdk_ffi_file_manager_clear_cache_async =
      _fileManagerNoArgAsync('mp_sdk_ffi_file_manager_clear_cache_async');

  late final mp_sdk_ffi_file_manager_get_cache_size_async =
      _fileManagerNoArgAsync('mp_sdk_ffi_file_manager_get_cache_size_async');

  late final mp_sdk_ffi_file_manager_drain_file_runtime_diagnostics_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<FileManager>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_file_manager_drain_file_runtime_diagnostics_json');

  late final mp_sdk_ffi_free_string = _library.lookupFunction<
      ffi.Void Function(ffi.Pointer<ffi.Char>),
      void Function(ffi.Pointer<ffi.Char>)>('mp_sdk_ffi_free_string');

  late final mp_sdk_ffi_last_error_message = _library.lookupFunction<
      ffi.Pointer<ffi.Char> Function(),
      ffi.Pointer<ffi.Char> Function()>('mp_sdk_ffi_last_error_message');

  late final mp_sdk_ffi_free_bytes = _library.lookupFunction<
      ffi.Void Function(ffi.Pointer<ffi.Uint8>),
      void Function(ffi.Pointer<ffi.Uint8>)>('mp_sdk_ffi_free_bytes');

  late final mp_sdk_ffi_auth_manager_new = _library.lookupFunction<
      ffi.Pointer<AuthManager> Function(ffi.Pointer<ffi.Char>),
      ffi.Pointer<AuthManager> Function(
        ffi.Pointer<ffi.Char>,
      )>('mp_sdk_ffi_auth_manager_new');

  late final mp_sdk_ffi_auth_manager_free = _library.lookupFunction<
      ffi.Void Function(ffi.Pointer<AuthManager>),
      void Function(ffi.Pointer<AuthManager>)>(
    'mp_sdk_ffi_auth_manager_free',
  );

  late final mp_sdk_ffi_auth_manager_login_async = _library.lookupFunction<
      ffi.Int32 Function(
        ffi.Pointer<AuthManager>,
        ffi.Pointer<ffi.Char>,
        ffi.Pointer<ffi.Char>,
        StringResultCallbackPointer,
      ),
      int Function(
        ffi.Pointer<AuthManager>,
        ffi.Pointer<ffi.Char>,
        ffi.Pointer<ffi.Char>,
        StringResultCallbackPointer,
      )>('mp_sdk_ffi_auth_manager_login_async');

  late final mp_sdk_ffi_auth_manager_login_with_token_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<AuthManager>,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<AuthManager>,
            ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_auth_manager_login_with_token_async');

  late final mp_sdk_ffi_auth_manager_logout_async = _library.lookupFunction<
      ffi.Int32 Function(
        ffi.Pointer<AuthManager>,
        StringResultCallbackPointer,
      ),
      int Function(
        ffi.Pointer<AuthManager>,
        StringResultCallbackPointer,
      )>('mp_sdk_ffi_auth_manager_logout_async');

  late final mp_sdk_ffi_auth_manager_get_token_async = _library.lookupFunction<
      ffi.Int32 Function(
        ffi.Pointer<AuthManager>,
        StringResultCallbackPointer,
      ),
      int Function(
        ffi.Pointer<AuthManager>,
        StringResultCallbackPointer,
      )>('mp_sdk_ffi_auth_manager_get_token_async');

  late final mp_sdk_ffi_auth_manager_is_authenticated_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<AuthManager>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<AuthManager>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_auth_manager_is_authenticated_async');

  late final mp_sdk_ffi_auth_manager_refresh_token_async =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<AuthManager>,
            StringResultCallbackPointer,
          ),
          int Function(
            ffi.Pointer<AuthManager>,
            StringResultCallbackPointer,
          )>('mp_sdk_ffi_auth_manager_refresh_token_async');

  late final mp_sdk_ffi_messaging_client_new = _library.lookupFunction<
      ffi.Pointer<MessagingClient> Function(
        ffi.Pointer<ffi.Char>,
        ffi.Pointer<AuthManager>,
      ),
      ffi.Pointer<MessagingClient> Function(
        ffi.Pointer<ffi.Char>,
        ffi.Pointer<AuthManager>,
      )>('mp_sdk_ffi_messaging_client_new');

  late final mp_sdk_ffi_messaging_client_new_with_storage_config =
      _library.lookupFunction<
          ffi.Pointer<MessagingClient> Function(
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<AuthManager>,
            ffi.Int32,
            ffi.Pointer<ffi.Char>,
          ),
          ffi.Pointer<MessagingClient> Function(
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<AuthManager>,
            int,
            ffi.Pointer<ffi.Char>,
          )>('mp_sdk_ffi_messaging_client_new_with_storage_config');

  late final mp_sdk_ffi_messaging_client_free = _library.lookupFunction<
      ffi.Void Function(ffi.Pointer<MessagingClient>),
      void Function(ffi.Pointer<MessagingClient>)>(
    'mp_sdk_ffi_messaging_client_free',
  );

  late final mp_sdk_ffi_messaging_client_send_message =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
          )>('mp_sdk_ffi_messaging_client_send_message');

  late final mp_sdk_ffi_messaging_client_account_set_authorization_ttl_raw =
      _library.lookupFunction<
              ffi.Int32 Function(
                ffi.Pointer<MessagingClient>,
                ffi.Pointer<ffi.Uint8>,
                ffi.Size,
                ffi.Pointer<ffi.Pointer<ffi.Uint8>>,
                ffi.Pointer<ffi.Size>,
              ),
              int Function(
                ffi.Pointer<MessagingClient>,
                ffi.Pointer<ffi.Uint8>,
                int,
                ffi.Pointer<ffi.Pointer<ffi.Uint8>>,
                ffi.Pointer<ffi.Size>,
              )>(
          'mp_sdk_ffi_messaging_client_account_set_authorization_ttl_raw');

  late final mp_sdk_ffi_messaging_client_init_connection_raw =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Pointer<ffi.Pointer<ffi.Uint8>>,
            ffi.Pointer<ffi.Size>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Uint8>,
            int,
            ffi.Pointer<ffi.Pointer<ffi.Uint8>>,
            ffi.Pointer<ffi.Size>,
          )>('mp_sdk_ffi_messaging_client_init_connection_raw');

  late final mp_sdk_ffi_messaging_client_messages_get_dh_config_raw =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Pointer<ffi.Pointer<ffi.Uint8>>,
            ffi.Pointer<ffi.Size>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Uint8>,
            int,
            ffi.Pointer<ffi.Pointer<ffi.Uint8>>,
            ffi.Pointer<ffi.Size>,
          )>('mp_sdk_ffi_messaging_client_messages_get_dh_config_raw');

  late final mp_sdk_ffi_messaging_client_report_channel_spam =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Int64,
            ffi.Int64,
            ffi.Int64,
            ffi.Pointer<ffi.Int64>,
            ffi.Size,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            int,
            int,
            int,
            ffi.Pointer<ffi.Int64>,
            int,
          )>('mp_sdk_ffi_messaging_client_report_channel_spam');

  late final mp_sdk_ffi_messaging_client_report_channel_antispam_false_positive =
      _library.lookupFunction<
              ffi.Int32 Function(
                ffi.Pointer<MessagingClient>,
                ffi.Int64,
                ffi.Int64,
                ffi.Int64,
              ),
              int Function(
                ffi.Pointer<MessagingClient>,
                int,
                int,
                int,
              )>(
          'mp_sdk_ffi_messaging_client_report_channel_antispam_false_positive');

  late final mp_sdk_ffi_messaging_client_connect = _library.lookupFunction<
      ffi.Int32 Function(ffi.Pointer<MessagingClient>),
      int Function(
        ffi.Pointer<MessagingClient>,
      )>('mp_sdk_ffi_messaging_client_connect');

  late final mp_sdk_ffi_messaging_client_configure_protocol_runtime =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
          )>('mp_sdk_ffi_messaging_client_configure_protocol_runtime');

  late final mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Int32,
            ffi.Pointer<ffi.Char>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            int,
            ffi.Pointer<ffi.Char>,
          )>(
    'mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage',
  );

  late final mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage_and_app_id =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Int32,
            ffi.Pointer<ffi.Char>,
            ffi.Int64,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            int,
            ffi.Pointer<ffi.Char>,
            int,
          )>(
    'mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage_and_app_id',
  );

  late final mp_sdk_ffi_messaging_client_get_updates_storage_backend_name =
      _library.lookupFunction<
          ffi.Pointer<ffi.Char> Function(ffi.Pointer<MessagingClient>),
          ffi.Pointer<ffi.Char> Function(ffi.Pointer<MessagingClient>)>(
    'mp_sdk_ffi_messaging_client_get_updates_storage_backend_name',
  );

  late final mp_sdk_ffi_messaging_client_get_hole_metrics_snapshot_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>(
    'mp_sdk_ffi_messaging_client_get_hole_metrics_snapshot_json',
  );

  late final mp_sdk_ffi_messaging_client_get_e2ee_metrics_snapshot_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>(
    'mp_sdk_ffi_messaging_client_get_e2ee_metrics_snapshot_json',
  );

  late final mp_sdk_ffi_messaging_client_disconnect =
      _library.lookupFunction<ffi.Void Function(ffi.Pointer<MessagingClient>),
          void Function(ffi.Pointer<MessagingClient>)>(
    'mp_sdk_ffi_messaging_client_disconnect',
  );

  late final mp_sdk_ffi_messaging_client_get_message_history_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Uint32,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            int,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_messaging_client_get_message_history_json');

  late final mp_sdk_ffi_messaging_client_get_message_history_with_cursor_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Uint32,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            int,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>(
    'mp_sdk_ffi_messaging_client_get_message_history_with_cursor_json',
  );

  late final mp_sdk_ffi_messaging_client_get_dialogs_page_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Int32,
            ffi.Uint32,
            ffi.Uint32,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            int,
            int,
            int,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_messaging_client_get_dialogs_page_json');

  late final mp_sdk_ffi_messaging_client_get_dialog_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Int32,
            ffi.Int64,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            int,
            int,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_messaging_client_get_dialog_json');

  late final mp_sdk_ffi_messaging_client_get_dialog_by_id_json =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_messaging_client_get_dialog_by_id_json');

  late final mp_sdk_ffi_messaging_client_trigger_updates_sync_once =
      _library.lookupFunction<ffi.Int32 Function(ffi.Pointer<MessagingClient>),
          int Function(ffi.Pointer<MessagingClient>)>(
    'mp_sdk_ffi_messaging_client_trigger_updates_sync_once',
  );

  late final mp_sdk_ffi_messaging_client_mark_as_read =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Int32,
            ffi.Int64,
            ffi.Int64,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            int,
            int,
            int,
          )>('mp_sdk_ffi_messaging_client_mark_as_read');

  late final mp_sdk_ffi_messaging_client_delete_messages =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Int32,
            ffi.Int64,
            ffi.Pointer<ffi.Int64>,
            ffi.Size,
            ffi.Bool,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            int,
            int,
            ffi.Pointer<ffi.Int64>,
            int,
            bool,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>('mp_sdk_ffi_messaging_client_delete_messages');

  late final mp_sdk_ffi_messaging_client_send_feed_media_to_channel =
      _library.lookupFunction<
          ffi.Int32 Function(
            ffi.Pointer<MessagingClient>,
            ffi.Int64,
            ffi.Int64,
            ffi.Pointer<ffi.Char>,
            ffi.Int32,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Int64,
            ffi.Int64,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          ),
          int Function(
            ffi.Pointer<MessagingClient>,
            int,
            int,
            ffi.Pointer<ffi.Char>,
            int,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Char>,
            ffi.Pointer<ffi.Uint8>,
            int,
            int,
            int,
            ffi.Pointer<ffi.Pointer<ffi.Char>>,
          )>(
    'mp_sdk_ffi_messaging_client_send_feed_media_to_channel',
  );

  int Function(ffi.Pointer<FileManager>, ffi.Pointer<ffi.Char>)
      _fileManagerTaskFn(String name) {
    return _library.lookupFunction<
        ffi.Int32 Function(ffi.Pointer<FileManager>, ffi.Pointer<ffi.Char>),
        int Function(ffi.Pointer<FileManager>, ffi.Pointer<ffi.Char>)>(name);
  }

  int Function(
    ffi.Pointer<FileManager>,
    ffi.Pointer<ffi.Char>,
    ffi.Pointer<ffi.Pointer<ffi.Char>>,
  ) _fileManagerStringResultFn(String name) {
    return _library.lookupFunction<
        ffi.Int32 Function(
          ffi.Pointer<FileManager>,
          ffi.Pointer<ffi.Char>,
          ffi.Pointer<ffi.Pointer<ffi.Char>>,
        ),
        int Function(
          ffi.Pointer<FileManager>,
          ffi.Pointer<ffi.Char>,
          ffi.Pointer<ffi.Pointer<ffi.Char>>,
        )>(name);
  }

  int Function(
    ffi.Pointer<FileManager>,
    ffi.Pointer<ffi.Char>,
    ffi.Pointer<ffi.Pointer<ffi.Char>>,
  ) _fileManagerStringResultFnNullable(String name) {
    return _library.lookupFunction<
        ffi.Int32 Function(
          ffi.Pointer<FileManager>,
          ffi.Pointer<ffi.Char>,
          ffi.Pointer<ffi.Pointer<ffi.Char>>,
        ),
        int Function(
          ffi.Pointer<FileManager>,
          ffi.Pointer<ffi.Char>,
          ffi.Pointer<ffi.Pointer<ffi.Char>>,
        )>(name);
  }

  int Function(ffi.Pointer<FileManager>, StringResultCallbackPointer)
      _fileManagerNoArgAsync(String name) {
    return _library.lookupFunction<
        ffi.Int32 Function(ffi.Pointer<FileManager>, StringResultCallbackPointer),
        int Function(ffi.Pointer<FileManager>, StringResultCallbackPointer)>(name);
  }

  int Function(ffi.Pointer<FileManager>, ffi.Pointer<ffi.Char>,
          StringResultCallbackPointer)
      _fileManagerStringArgumentAsync(String name) {
    return _library.lookupFunction<
        ffi.Int32 Function(ffi.Pointer<FileManager>, ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer),
        int Function(ffi.Pointer<FileManager>, ffi.Pointer<ffi.Char>,
            StringResultCallbackPointer)>(name);
  }
}
