#ifndef MP_SDK_FFI_H
#define MP_SDK_FFI_H

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

// Forward declarations
typedef struct SdkClient SdkClient;
typedef struct AuthManager AuthManager;
typedef struct FileManager FileManager;
typedef struct MessagingClient MessagingClient;
typedef struct ImClient ImClient;
typedef struct FileClient FileClient;

// Configuration structure
typedef struct {
    int64_t app_id;
    const char* api_endpoint;
    const char* storage_path; // storage directory, not a database file (NULL = defaults)
    int32_t preferred_storage_backend;
    uint64_t cache_size_limit;
    uint32_t chunk_size;
    bool enable_auto_retry;
    uint32_t file_transfer_max_connections_per_device;
    uint64_t file_transfer_idle_timeout_ms;
    uint64_t file_transfer_request_timeout_ms;
} SdkConfig;

// Error codes
typedef enum {
    SDK_ERROR_NONE = 0,
    SDK_ERROR_NETWORK = 1,
    SDK_ERROR_AUTHENTICATION = 2,
    SDK_ERROR_FILE_OPERATION = 3,
    SDK_ERROR_INVALID_INPUT = 4,
    SDK_ERROR_OPERATION_CANCELLED = 5,
    SDK_ERROR_STORAGE = 6,
    SDK_ERROR_UNKNOWN = 7,
    SDK_ERROR_FEATURE_NOT_SUPPORTED = 8,
    SDK_ERROR_API = 9,
} SdkError;

// Message structure
typedef struct {
    const char* id;
    const char* content;
    const char* sender;
    const char* recipient;
    uint64_t timestamp;
} Message;

// Connection state
typedef enum {
    CONNECTION_STATE_CONNECTED = 0,
    CONNECTION_STATE_DISCONNECTED = 1,
    CONNECTION_STATE_CONNECTING = 2,
    CONNECTION_STATE_RECONNECTING = 3,
} ConnectionState;

// A successful submission invokes completion once. Free a non-null payload
// with mp_sdk_ffi_free_string. Error completions carry diagnostic text.
typedef void (*MpSdkStringResultCallback)(int32_t code, char* payload);
// Free non-null bytes with mp_sdk_ffi_free_bytes and detail with mp_sdk_ffi_free_string.
typedef void (*MpSdkBytesResultCallback)(int32_t code, uint8_t* data, size_t data_len, char* detail);
// A successful completion owns the new handle and uses its typed free function.
typedef void (*MpSdkHandleResultCallback)(int32_t code, void* handle, char* detail);

// Function declarations
SdkClient* mp_sdk_ffi_create_client(SdkConfig config);
void mp_sdk_ffi_client_free(SdkClient* client);
SdkError mp_sdk_ffi_client_initialize_async(SdkClient* client, MpSdkStringResultCallback callback);
bool mp_sdk_ffi_client_is_ready(SdkClient* client);
SdkError mp_sdk_ffi_client_shutdown_async(SdkClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_on_app_background_async(SdkClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_on_app_foreground_async(SdkClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_get_lifecycle_state_async(SdkClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_kv_set_async(SdkClient* client, const char* key, const uint8_t* value, size_t value_len, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_kv_get_async(SdkClient* client, const char* key, MpSdkBytesResultCallback callback);
SdkError mp_sdk_ffi_client_kv_delete_async(SdkClient* client, const char* key, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_pending_request_count_async(SdkClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_get_pending_requests_json_async(SdkClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_record_p2p_call_media_commands_json(const char* input_json, char** result);
SdkError mp_sdk_ffi_client_retry_all_failed_requests_async(SdkClient* client, MpSdkStringResultCallback callback);
// Passing NULL as callback detaches the current listener before completion.
SdkError mp_sdk_ffi_client_set_update_listener_async(SdkClient* client, void* context, void (*callback)(void* context, char* kind, char* payload_json), MpSdkStringResultCallback completion);
SdkError mp_sdk_ffi_client_trigger_updates_sync_once_async(SdkClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_get_e2ee_metrics_snapshot_json_async(SdkClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_configure_protocol_runtime_with_storage_and_app_id_async(SdkClient* client, const char* user_id, const char* access_token, const char* server_url, int32_t backend, const char* storage_path, int64_t app_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_drain_file_runtime_diagnostics_json_async(SdkClient* client, MpSdkStringResultCallback callback);
// Available when the native SDK is built with the p2p feature.
SdkError mp_sdk_ffi_client_sync_p2p_mailbox_once_json_async(SdkClient* client, int64_t account_id, int64_t device_id, int32_t limit, uint64_t now_ms, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_client_e2ee_runtime_capabilities_json(SdkClient* client, char** result);
SdkError mp_sdk_ffi_client_e2ee_init_private_runtime(SdkClient* client, int64_t user_id, const char* device_id, int32_t store_backend, const char* store_path, const char* storage_key_hex);
SdkError mp_sdk_ffi_client_e2ee_attach_private_runtime_to_updates(SdkClient* client);
SdkError mp_sdk_ffi_client_e2ee_set_chat_peer_mapping(SdkClient* client, int64_t chat_id, int64_t peer_user_id);
SdkError mp_sdk_ffi_client_e2ee_set_chat_peer_candidates(SdkClient* client, int64_t chat_id, const int64_t* peer_user_ids, size_t peer_user_ids_len);
SdkError mp_sdk_ffi_client_e2ee_encrypt_private_with_auto_session(SdkClient* client, const char* local_device_id, int64_t peer_user_id, const char* peer_device_id, const uint8_t* plaintext, size_t plaintext_len, uint8_t** result, size_t* result_len);
SdkError mp_sdk_ffi_client_e2ee_decrypt_private(SdkClient* client, int64_t peer_user_id, const uint8_t* ciphertext, size_t ciphertext_len, uint8_t** result, size_t* result_len);

AuthManager* mp_sdk_ffi_client_get_auth_manager(SdkClient* client);
FileManager* mp_sdk_ffi_client_get_file_manager(SdkClient* client);

// Auth Manager functions
AuthManager* mp_sdk_ffi_auth_manager_new(const char* api_endpoint);
void mp_sdk_ffi_auth_manager_free(AuthManager* auth);
// Successful get_token carries the token, and is_authenticated a JSON boolean.
SdkError mp_sdk_ffi_auth_manager_login_async(AuthManager* auth, const char* username, const char* password, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_auth_manager_login_with_token_async(AuthManager* auth, const char* token, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_auth_manager_logout_async(AuthManager* auth, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_auth_manager_get_token_async(AuthManager* auth, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_auth_manager_is_authenticated_async(AuthManager* auth, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_auth_manager_refresh_token_async(AuthManager* auth, MpSdkStringResultCallback callback);

// File Manager functions
SdkError mp_sdk_ffi_file_manager_new_async(FileClient* file_client, MpSdkHandleResultCallback callback);
void mp_sdk_ffi_file_manager_free(FileManager* manager);
SdkError mp_sdk_ffi_file_manager_upload_large_file_async(FileManager* manager, const uint8_t* file_data, size_t data_len, const char* filename, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_download_file_async(FileManager* manager, const char* file_id, MpSdkBytesResultCallback callback);
SdkError mp_sdk_ffi_file_manager_drain_file_runtime_diagnostics_json(FileManager* manager, char** result);
SdkError mp_sdk_ffi_file_manager_enqueue_upload_file_json_async(FileManager* manager, const uint8_t* file_data, size_t data_len, const char* filename, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_enqueue_download_file_json_async(FileManager* manager, const char* file_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_enqueue_download_file_to_path_json_async(FileManager* manager, const char* file_id, const char* local_path, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_pause_transfer_async(FileManager* manager, const char* task_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_resume_transfer_async(FileManager* manager, const char* task_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_cancel_transfer_async(FileManager* manager, const char* task_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_retry_transfer_async(FileManager* manager, const char* task_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_remove_transfer_async(FileManager* manager, const char* task_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_pause_all_uploads_async(FileManager* manager, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_resume_all_uploads_async(FileManager* manager, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_pause_all_downloads_async(FileManager* manager, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_resume_all_downloads_async(FileManager* manager, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_get_transfer_task_json_async(FileManager* manager, const char* task_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_list_transfer_tasks_json_async(FileManager* manager, int32_t kind_filter, int32_t status_filter, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_record_file_send_json_async(FileManager* manager, const char* file_id, const char* recipient, const char* caption, const char* message_id, const char* transfer_task_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_list_file_send_records_json_async(FileManager* manager, const char* file_id, const char* status, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_remove_file_send_record_async(FileManager* manager, const char* record_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_remove_file_send_records_for_file_async(FileManager* manager, const char* file_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_prepare_and_upload_file_from_bytes_json_async(FileManager* manager, const uint8_t* file_data, size_t data_len, const char* filename, const char* mime_type, const char* upload_options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_enqueue_prepare_and_upload_file_from_bytes_json_async(FileManager* manager, const uint8_t* file_data, size_t data_len, const char* filename, const char* mime_type, const char* upload_options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_enqueue_prepare_and_upload_file_from_path_json_async(FileManager* manager, const char* local_path, const char* mime_type, const char* upload_options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_prepare_and_upload_video_with_cover_json_async(FileManager* manager, const char* video_local_file_id, const char* cover_local_file_id, const char* options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_enqueue_prepare_and_upload_video_with_cover_json_async(FileManager* manager, const char* video_local_file_id, const char* cover_local_file_id, const char* options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_prepare_and_upload_video_extracting_cover_json_async(FileManager* manager, const char* video_local_file_id, const char* options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_enqueue_prepare_and_upload_video_extracting_cover_json_async(FileManager* manager, const char* video_local_file_id, const char* options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_ffmpeg_probe_json(FileManager* manager, char** result);
SdkError mp_sdk_ffi_file_manager_media_composition_capabilities_json(FileManager* manager, char** result);
SdkError mp_sdk_ffi_file_manager_prepare_local_file_from_bytes_json_async(FileManager* manager, const uint8_t* file_data, size_t data_len, const char* filename, const char* mime_type, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_upload_cached_file_json_async(FileManager* manager, const char* local_file_id, const char* options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_get_or_prepare_file_json_async(FileManager* manager, const char* file_id, const char* options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_get_or_prepare_media_json_async(FileManager* manager, const char* file_id, const char* options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_enqueue_get_or_prepare_media_json_async(FileManager* manager, const char* file_id, const char* options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_release_usable_file_async(FileManager* manager, const char* handle_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_probe_cached_media_json_async(FileManager* manager, const char* file_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_probe_cached_file_json_async(FileManager* manager, const char* file_id, const char* variant_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_get_or_download_cached_file_json_async(FileManager* manager, const char* file_id, const char* options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_get_or_download_cached_variant_json_async(FileManager* manager, const char* file_id, const char* variant_json, const char* options_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_remove_cached_variant_json_async(FileManager* manager, const char* file_id, const char* variant_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_remove_cached_file_family_async(FileManager* manager, const char* file_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_reconcile_cache_index_json_async(FileManager* manager, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_decode_cached_webm_first_frame_png_async(FileManager* manager, const char* file_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_decode_cached_webm_frame_sequence_json_async(FileManager* manager, const char* file_id, uint32_t max_frames, uint32_t fallback_frame_interval_ms, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_enqueue_media_task_json_async(FileManager* manager, const char* request_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_enqueue_media_composition_json_async(FileManager* manager, const char* request_json, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_get_media_task_json_async(FileManager* manager, const char* task_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_list_media_tasks_json_async(FileManager* manager, const char* status, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_cancel_media_task_async(FileManager* manager, const char* task_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_set_upload_concurrency_async(FileManager* manager, uint32_t max_uploads, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_set_download_concurrency_async(FileManager* manager, uint32_t max_downloads, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_clear_cache_async(FileManager* manager, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_manager_get_cache_size_async(FileManager* manager, MpSdkStringResultCallback callback);

// File Client functions
FileClient* mp_sdk_ffi_file_client_new(const char* api_endpoint, AuthManager* auth_manager);
void mp_sdk_ffi_file_client_free(FileClient* client);
SdkError mp_sdk_ffi_file_client_set_app_id(FileClient* client, int64_t app_id);
int64_t mp_sdk_ffi_file_client_get_app_id(FileClient* client);
SdkError mp_sdk_ffi_file_client_upload_with_progress_async(FileClient* client, const uint8_t* file_data, size_t data_len, const char* filename, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_client_download_with_progress_async(FileClient* client, const char* file_id, MpSdkBytesResultCallback callback);
SdkError mp_sdk_ffi_file_client_cancel_operation_async(FileClient* client, const char* operation_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_file_client_drain_file_runtime_diagnostics_json(FileClient* client, char** result);

// Host-owned Wire2 IM session
typedef enum {
    IM_PUSH_PROVIDER_APNS = 1,
    IM_PUSH_PROVIDER_APNS_SANDBOX = 2,
    IM_PUSH_PROVIDER_FCM = 3,
    IM_PUSH_PROVIDER_HARMONY = 4,
} ImPushTokenProvider;

typedef struct DartPlatformImSigner DartPlatformImSigner;
/* The listener enqueues a notice and returns immediately. Read the proof from the isolate. */
typedef void (*ImPlatformProofCallback)(uint64_t request_id, size_t proof_size);
/* An accepted open invokes this once. Release error with mp_sdk_ffi_free_string. */
typedef void (*ImPlatformOpenCallback)(int32_t code, ImClient* client, char* error);
SdkError mp_sdk_ffi_im_client_new_async(
    int64_t app_id, const char* server_url, const char* credentials_json,
    ImPlatformOpenCallback callback);
DartPlatformImSigner* mp_sdk_ffi_im_platform_signer_new(ImPlatformProofCallback callback);
void mp_sdk_ffi_im_platform_signer_close(DartPlatformImSigner* signer);
SdkError mp_sdk_ffi_im_platform_signer_read(const DartPlatformImSigner* signer, uint64_t id, uint8_t* output, size_t length);
SdkError mp_sdk_ffi_im_platform_signer_complete(const DartPlatformImSigner* signer, uint64_t id, const uint8_t* signature, size_t length);
SdkError mp_sdk_ffi_im_client_from_platform(
    const char* auth_origin, const char* app_ref, const char* device_session,
    const char* app_access_token, const uint8_t* noise_key, size_t noise_key_length,
    const DartPlatformImSigner* signer, ImPlatformOpenCallback callback);
void mp_sdk_ffi_im_client_free(ImClient* client);
/* An accepted request invokes its callback once. Release a non-null payload with mp_sdk_ffi_free_string. */
typedef void (*ImOutboxCallback)(int32_t code, char* payload);
SdkError mp_sdk_ffi_im_client_register_push_token_async(
    const ImClient* client, int32_t provider, const char* token, ImOutboxCallback callback);
SdkError mp_sdk_ffi_im_client_on_host_logout_async(const ImClient* client, ImOutboxCallback callback);
SdkError mp_sdk_ffi_im_client_configure_outbox(const ImClient* client, const char* storage_root, ImOutboxCallback callback);
SdkError mp_sdk_ffi_im_client_send(const ImClient* client, const char* conversation, const char* client_message_id, const char* text, ImOutboxCallback callback);
SdkError mp_sdk_ffi_im_client_send_status(const ImClient* client, const char* client_message_id, ImOutboxCallback callback);
SdkError mp_sdk_ffi_im_client_disconnect(const ImClient* client, ImOutboxCallback callback);

// Messaging Client functions
SdkError mp_sdk_ffi_messaging_client_new_async(const char* api_endpoint, AuthManager* auth_manager, MpSdkHandleResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_new_with_storage_config_async(const char* api_endpoint, AuthManager* auth_manager, int32_t preferred_storage_backend, const char* storage_path, MpSdkHandleResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_get_updates_storage_backend_name_async(MessagingClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_get_hole_metrics_snapshot_json_async(MessagingClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_get_e2ee_metrics_snapshot_json_async(MessagingClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_set_update_listener_async(MessagingClient* client, void* context, void (*callback)(void* context, char* kind, char* payload_json), MpSdkStringResultCallback completion);
void mp_sdk_ffi_messaging_client_free(MessagingClient* client);
SdkError mp_sdk_ffi_messaging_client_send_message_async(MessagingClient* client, const char* content, const char* recipient, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_account_set_authorization_ttl_raw_async(MessagingClient* client, const uint8_t* request, size_t request_len, MpSdkBytesResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_init_connection_raw_async(MessagingClient* client, const uint8_t* request, size_t request_len, MpSdkBytesResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_messages_get_dh_config_raw_async(MessagingClient* client, const uint8_t* request, size_t request_len, MpSdkBytesResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_report_channel_spam_async(MessagingClient* client, int64_t channel_id, int64_t channel_access_hash, int64_t target_user_id, const int64_t* message_ids, size_t message_ids_len, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_report_channel_antispam_false_positive_async(MessagingClient* client, int64_t channel_id, int64_t channel_access_hash, int64_t message_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_mark_as_read_async(MessagingClient* client, int32_t peer_type, int64_t peer_id, int64_t max_message_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_delete_messages_async(MessagingClient* client, int32_t peer_type, int64_t peer_id, const int64_t* message_ids, size_t message_ids_len, bool revoke, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_connect_async(MessagingClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_disconnect_async(MessagingClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_trigger_updates_sync_once_async(MessagingClient* client, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_configure_protocol_runtime_async(MessagingClient* client, const char* user_id, const char* access_token, const char* server_url, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage_async(MessagingClient* client, const char* user_id, const char* access_token, const char* server_url, int32_t backend, const char* storage_path, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage_and_app_id_async(MessagingClient* client, const char* user_id, const char* access_token, const char* server_url, int32_t backend, const char* storage_path, int64_t app_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_get_message_history_json_async(MessagingClient* client, uint32_t limit, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_get_message_history_with_cursor_json_async(MessagingClient* client, uint32_t limit, const char* cursor, const char* conversation_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_get_dialogs_page_json_async(MessagingClient* client, int32_t folder_id, uint32_t limit, uint32_t offset, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_get_dialog_json_async(MessagingClient* client, int32_t peer_type, int64_t peer_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_get_dialog_by_id_json_async(MessagingClient* client, const char* dialog_id, MpSdkStringResultCallback callback);
SdkError mp_sdk_ffi_messaging_client_send_feed_media_to_channel_async(MessagingClient* client, int64_t channel_id, int64_t channel_access_hash, const char* feed_id, int32_t content_kind, const char* title, const char* summary, const char* caption, const uint8_t* payload, size_t payload_len, int64_t source_channel_id, int64_t source_message_id, MpSdkStringResultCallback callback);

// Utility functions
const char* mp_sdk_ffi_version(void);
const char* mp_sdk_ffi_git_sha(void);

// Memory management
void mp_sdk_ffi_free_string(char* str);
void mp_sdk_ffi_free_bytes(uint8_t* bytes);

#ifdef __cplusplus
}
#endif

#endif // MP_SDK_FFI_H
