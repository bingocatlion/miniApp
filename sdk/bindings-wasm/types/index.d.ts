import type {
  Wire2BasicGroupIdentity, Wire2BasicGroupRoster, Wire2ForwardRequest, Wire2GroupCreationResult,
  Wire2GroupInfoField, Wire2GroupMembershipAction, Wire2GroupMembershipResult, Wire2HistoryPage,
  Wire2HistoryQuery, Wire2MessageSearchPage, Wire2MessageTarget, Wire2ReadReceipt, Wire2TextEditTarget,
} from "./wire2-history.js";
export type {
  Wire2BasicGroupIdentity, Wire2BasicGroupRoster, Wire2ForwardRequest, Wire2GroupCreationResult,
  Wire2GroupInfoField, Wire2GroupMembershipAction, Wire2GroupMembershipResult, Wire2HistoryMessage,
  Wire2HistoryPage, Wire2HistoryQuery, Wire2MessageRef, Wire2MessageSearchPage, Wire2MessageTarget,
  Wire2ReadReceipt, Wire2TextEditTarget,
} from "./wire2-history.js";
import type { Wire2AttachmentMultipartOptions, Wire2AttachmentPutGrant, Wire2OutboxStatus, Wire2UploadedAttachment } from "./wire2-outbox.js";
export type { Wire2AttachmentMultipartCheckpoint, Wire2AttachmentMultipartOptions, Wire2AttachmentMultipartPutGrant, Wire2AttachmentPutGrant, Wire2OutboxStatus, Wire2UploadedAttachment } from "./wire2-outbox.js";
import type { Wire2P2pMailboxBatch } from "./wire2-p2p-mailbox.js";
export type { Wire2P2pMailboxBatch, Wire2P2pMailboxItem, Wire2P2pMailboxReceipt } from "./wire2-p2p-mailbox.js";
import type { Wire2P2pCallEvents } from "./wire2-p2p-call-events.js";
export type { Wire2P2pCallEvent, Wire2P2pCallEvents, Wire2P2pOnlineSignal, Wire2P2pTerminalNotice } from "./wire2-p2p-call-events.js";
import type { Wire2CallDeviceKey, Wire2CallKeyPublication, Wire2CallKeyReceipt, Wire2RegisteredCallDevice, Wire2RelayCallEndpoint } from "./wire2-p2p-call-directory.js";
export type { Wire2CallDeviceKey, Wire2CallKeyPublication, Wire2CallKeyReceipt, Wire2RegisteredCallDevice, Wire2RelayCallEndpoint } from "./wire2-p2p-call-directory.js";
import type { Wire2P2pCall } from "./wire2-p2p-call.js";
export type { Wire2P2pCall, Wire2P2pCallDelivery } from "./wire2-p2p-call.js";

export interface ImTurnGrant {
  turnUrls: readonly string[];
  turnUsername: string;
  turnCredential: string;
  expiresAt: number;
}

/**
 * Owl SDK WebAssembly TypeScript Definitions
 * 
 * Comprehensive TypeScript type definitions for the Owl SDK WASM bindings.
 * This file provides full type safety when using the SDK from TypeScript applications.
 * 
 * @version 0.1.0
 * @author Mp Team
 * @license MIT
 */

// ============================================================================
// Core Configuration and Error Types
// ============================================================================

/**
 * SDK Configuration interface
 */
export interface SdkConfig {
  /** API endpoint URL */
  api_endpoint: string;
  /**
   * Optional storage namespace. Natively `storage_path` is a storage directory; in the browser it
   * is the IndexedDB database name prefix `P` (stores `P`, `P_updates`, `P_file_tasks`).
   */
  storage_path?: string;
  /** Cache size limit in bytes */
  cache_size_limit: number;
  /** Chunk size for file operations */
  chunk_size: number;
  /** Enable automatic retry on failures */
  enable_auto_retry: boolean;
}

/**
 * SDK Error interface
 */
export interface SdkError {
  /** Error type/kind */
  kind: string;
  /** Error message */
  message: string;
  /** Convert error to string representation */
  toString(): string;
}

/**
 * Message interface for messaging operations
 */
export interface Message {
  /** Unique message identifier */
  id: string;
  /** Message content */
  content: string;
  /** Message sender */
  sender: string;
  /** Message recipient */
  recipient: string;
  /** Message timestamp */
  timestamp: number;
}

/**
 * Connection state enumeration
 */
export type ConnectionState = 
  | "Connected"
  | "Disconnected" 
  | "Connecting"
  | "Reconnecting";

export enum PeerType {
  User = 0,
  Chat = 1,
  Channel = 2,
}

export declare class PeerId {
  constructor(peer_type: PeerType, id: number | bigint, access_hash: number | bigint);
  readonly peer_type: PeerType;
  readonly id: bigint;
  readonly access_hash: bigint;
}

export enum DialogPeerType {
  User = 0,
  Chat = 1,
  Channel = 2,
  SecretChat = 3,
}

export declare class DialogId {
  constructor(app_id: number | bigint, peer_type: DialogPeerType, peer_id: number | bigint);
  static fromKey(key: string): DialogId;
  toKey(): string;
  readonly app_id: bigint;
  readonly peer_type: DialogPeerType;
  readonly peer_id: bigint;
}

export interface SdkDialogId {
  app_id: bigint;
  peer_type: 'user' | 'chat' | 'channel' | 'secret_chat' | string;
  peer_id: bigint;
  key: string;
}

export interface SdkDialogSummary {
  dialog_id: SdkDialogId;
  app_id: bigint;
  peer_type: number;
  peer_type_name: 'user' | 'chat' | 'channel' | 'secret_chat' | string;
  peer_id: bigint;
  top_message: bigint;
  read_inbox_max: bigint;
  read_outbox_max: bigint;
  unread_count: number;
  unread_mentions: number;
  unread_reactions: number;
  pts: number;
  folder_id: number;
  ttl_period?: number | null;
  has_draft: boolean;
  pinned_order: number;
  is_pinned: boolean;
  is_unread_mark: boolean;
  notify_mute_until?: bigint | null;
  updated_at: bigint;
}

export interface SdkDialogPage {
  dialogs: SdkDialogSummary[];
  folder_id: number;
  limit: number;
  offset: number;
  next_offset?: number | null;
}

export interface RawMessagesSummary {
  kind: string;
  count: number;
  message_count: number;
  chat_count: number;
  user_count: number;
  topic_count: number;
}

export interface MessageViewsSummary {
  count: number;
  views: number[];
}

export interface UnreadMentionsSummary {
  count: number;
  message_count: number;
  chat_count: number;
  user_count: number;
}

export interface DialogUnreadMarksSummary {
  count: number;
  dialog_count: number;
}

export interface ReactionSummary {
  count?: number;
  results?: unknown[];
}

// ============================================================================
// Callback Types
// ============================================================================

/**
 * Progress callback for file operations
 */
export type ProgressCallback = (current: number, total: number) => void;

/**
 * Message callback for real-time messaging
 */
export type MessageCallback = (message: Message) => void;

/**
 * Connection state callback for connection monitoring
 */
export type ConnectionStateCallback = (state: ConnectionState) => void;

export type SdkUpdateKind =
  | 'new_message'
  | 'message_edited'
  | 'messages_deleted'
  | 'dialog_updated'
  | 'contact_updated'
  | 'chat_updated'
  | 'user_status_changed'
  | 'user_typing'
  | 'read_history_updated'
  | 'persistent_request_success'
  | 'persistent_request_failed'
  | 'message_sent_success'
  | 'message_sent_failed'
  | 'database_rebuilt'
  | 'history_invalidated'
  | 'encrypted_session_gap'
  | 'sync_completed'
  | 'sync_progress'
  | 'sync_error'
  | 'connection_state_changed'
  | 'sdk_ready';

/**
 * Raw SDK update object delivered by the WASM update listener.
 */
export interface SdkUpdateEvent<K extends string = SdkUpdateKind | string> {
  kind: K;
  payloadJson: string;
  payload_json?: string;
}

/** Parsed payloadJson for a Wire2 sync guard error. */
export type SdkSyncErrorPayload =
  | { kind: 'sync_error'; reason: 'ack_beyond_delivered'; fatal: false }
  | { kind: 'sync_error'; reason: 'position_ahead'; queue: 'qts'; fatal: true };

/**
 * Local dialog snapshot serialized in a `dialog_updated` update payload.
 */
export interface SdkDialogUpdatedSnapshot {
  app_id: number;
  peer_type: number;
  peer_id: number;
  top_message: number;
  read_inbox_max: number;
  read_outbox_max: number;
  unread_count: number;
  unread_mentions: number;
  unread_reactions: number;
  pts: number;
  folder_id: number;
  ttl_period?: number | null;
  has_draft: boolean;
  pinned_order: number;
  is_pinned: boolean;
  is_unread_mark: boolean;
  notify_mute_until?: number | null;
  updated_at: number;
}

/**
 * Parsed JSON payload for a `dialog_updated` update.
 */
export interface SdkDialogUpdatedPayload {
  kind: 'dialog_updated';
  dialog: SdkDialogUpdatedSnapshot;
  /** Decimal positions supplied by the Web SDK without JavaScript Number rounding. */
  positions?: {
    top_message: string;
    read_inbox_max: string;
    read_outbox_max: string;
  };
}

export type SdkDialogUpdatedEvent = SdkUpdateEvent<'dialog_updated'>;
export type SdkUpdateListener = (event: SdkUpdateEvent) => void;

/**
 * Queued WASM file transfer task snapshot
 */
export interface WasmTransferTask {
  task_id: string;
  kind: 'upload' | 'download';
  status: 'pending' | 'running' | 'paused' | 'cancelled' | 'completed' | 'failed' | string;
  file_id?: string | null;
  filename?: string | null;
  local_path?: string | null;
}

export interface CachedFileHandle {
  file_id: string;
  source_file_id: string;
  variant_key: string;
  local_path: string;
  mime_type?: string | null;
  size: number;
  cache_hit: boolean;
  cache_state: string;
  from_negative_cache: boolean;
}

export type MediaEngine =
  | ((request_json: string) => string | object | Promise<string | object>)
  | {
      composeMedia?: (request_json: string) => string | object | Promise<string | object>;
      processMedia?: (request_json: string) => string | object | Promise<string | object>;
    };

export interface MediaTask {
  task_id: string;
  op: string;
  status: 'pending' | 'running' | 'cancelled' | 'completed' | 'failed' | string;
  progress: number;
  input_file_id?: string | null;
  output_file_id?: string | null;
  output_local_path?: string | null;
  result_json?: string | null;
  error?: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface CustomEmojiFrameSequenceManifest {
  file_id: string;
  source_file_id: string;
  frame_duration_ms: number;
  frames: string[];
}

export interface MediaFrameStore {
  putFrame(sourceFileId: string, frameName: string, bytes: Uint8Array | ArrayBuffer): Promise<string> | string;
  revokeFrame?(sourceFileId: string, frameName: string): void;
  revokeAll?(): void;
  listFrames?(): string[];
}

export interface MediaOutputStore {
  putOutput(
    outputId: string,
    bytes: Uint8Array | ArrayBuffer,
    metadata?: { mimeType?: string },
  ): Promise<string> | string;
  getOutput?(uri: string): Uint8Array | null;
  getOutputBytes?(uri: string): Promise<Uint8Array | null> | Uint8Array | null;
  listOutputs?(): string[];
  clear?(): Promise<void> | void;
}

export interface OpfsMediaOutputStoreOptions {
  directoryName?: string;
  rootDirectory?: {
    getDirectoryHandle?(
      name: string,
      options?: { create?: boolean },
    ): Promise<OpfsMediaOutputStoreOptions['rootDirectory']> | OpfsMediaOutputStoreOptions['rootDirectory'];
    getFileHandle?(
      name: string,
      options?: { create?: boolean },
    ): Promise<{
      createWritable?(): Promise<{ write(data: Uint8Array): Promise<void> | void; close(): Promise<void> | void }>;
      getFile?(): Promise<{ arrayBuffer(): Promise<ArrayBuffer> } | Uint8Array | ArrayBuffer>;
    }>;
    removeEntry?(name: string): Promise<void> | void;
  };
}

export interface FfmpegWasmLike {
  writeFile(path: string, data: Uint8Array): Promise<void> | void;
  exec(args: string[]): Promise<void> | void;
  readFile(path: string): Promise<Uint8Array | ArrayBuffer> | Uint8Array | ArrayBuffer;
}

export interface FfmpegWasmFrameSequenceDecoderOptions {
  ffmpeg: FfmpegWasmLike;
  getInputBytes(fileId: string): Promise<Uint8Array | ArrayBuffer> | Uint8Array | ArrayBuffer;
  frameStore?: MediaFrameStore;
  frameFileNames?: string[];
  workDir?: string;
}

export interface ObjectUrlMediaFrameStoreOptions {
  mimeType?: string;
  createObjectURL?(blob: Blob): string;
  revokeObjectURL?(url: string): void;
}

export interface FfmpegWasmVideoEditorOptions {
  ffmpeg: FfmpegWasmLike;
  getInputBytes(fileId: string): Promise<Uint8Array | ArrayBuffer> | Uint8Array | ArrayBuffer;
  outputStore?: MediaOutputStore;
  workDir?: string;
}

export interface WebMediaEngineCapabilityReport {
  generated_at_ms: number;
  browser: {
    name: string;
    version: string;
    user_agent?: string;
    cross_origin_isolated: boolean;
    web_codecs: {
      VideoDecoder: boolean;
      VideoEncoder: boolean;
      ImageDecoder: boolean;
      decoder_codecs: string[];
      encoder_codecs: string[];
    };
  };
  ffmpeg_wasm: {
    loaded: boolean;
    core_version?: string | null;
    codecs: string[];
    decoder_codecs: string[];
    encoder_codecs: string[];
    containers: string[];
  };
}

export interface WebMediaEngineCapabilityRequirements {
  requiredDecoders?: string[];
  required_decoders?: string[];
  requiredEncoders?: string[];
  required_encoders?: string[];
  requiredContainers?: string[];
  required_containers?: string[];
  requireWebCodecsDecoder?: boolean;
  requireWebCodecsEncoder?: boolean;
  requireFfmpegWasm?: boolean;
}

export interface WebMediaEngineRunMetrics {
  op: string;
  engine: string;
  requested_time_ms?: number;
  actual_time_ms?: number;
  elapsed_ms?: number;
  output_bytes?: number;
  peak_heap_bytes?: number;
}

export interface WebMediaEngineRunMetricLimits {
  maxElapsedMs?: number;
  max_elapsed_ms?: number;
  maxPeakHeapBytes?: number;
  max_peak_heap_bytes?: number;
  maxOutputBytes?: number;
  max_output_bytes?: number;
  timeToleranceMs?: number;
  time_tolerance_ms?: number;
}

export function createWebMediaEngineCapabilityReport(input?: unknown): WebMediaEngineCapabilityReport;
export function validateWebMediaEngineCapabilityReport(
  report: WebMediaEngineCapabilityReport,
  requirements?: WebMediaEngineCapabilityRequirements,
): WebMediaEngineCapabilityReport;
export function createWebMediaEngineRunMetrics(input: unknown): WebMediaEngineRunMetrics;
export function assertWebMediaEngineRunMetrics(
  metrics: WebMediaEngineRunMetrics,
  limits?: WebMediaEngineRunMetricLimits,
): WebMediaEngineRunMetrics;

// ============================================================================
// Core SDK Classes
// ============================================================================

/**
 * Authentication Manager
 * Handles user authentication, token management, and session persistence
 */
export declare class AuthManager {
  /**
   * Create a new authentication manager
   * @param api_endpoint - API endpoint URL
   */
  constructor(api_endpoint: string);

  /**
   * Login with username and password
   * @param username - User's username
   * @param password - User's password
   */
  login(username: string, password: string): Promise<void>;

  /**
   * Logout the current user
   */
  logout(): Promise<void>;

  /**
   * Get the current authentication token
   * @returns Authentication token or null if not authenticated
   */
  get_token(): Promise<string | null>;

  /**
   * Check if the user is authenticated
   * @returns True if authenticated, false otherwise
   */
  is_authenticated(): Promise<boolean>;

  /**
   * Refresh the authentication token
   */
  refresh_token(): Promise<void>;
}

/**
 * File Client
 * Handles basic file upload and download operations
 */
export declare class FileClient {
  /**
   * Create a new file client
   * @param api_endpoint - API endpoint URL
   * @param auth_manager - Authentication manager instance
   */
  constructor(api_endpoint: string, auth_manager: AuthManager);
  /** Configure protocol runtime for authenticated requests. */
  configure_protocol_runtime(user_id: string, access_token: string, server_url?: string | null): Promise<any>;
  /** Configure protocol runtime with explicit backend app_id for multi-tenant deployments. */
  configure_protocol_runtime_with_app_id(user_id: string, access_token: string, server_url: string | null | undefined, app_id: bigint): Promise<any>;

  /**
   * Set the tenant/app scope propagated through file requests.
   * @param app_id - Positive tenant application ID, or 0 to clear explicit scope
   */
  set_app_id(app_id: number): void;

  /**
   * Return the current tenant/app scope used by file requests.
   */
  app_id(): number;

  /**
   * Generate a Native-compatible 48-byte Base64URL file ID.
   */
  generate_file_id(
    app_id: number,
    user_id: number,
    encrypt_type: number,
    content_type: number,
    bucket: string
  ): string;

  /**
   * Upload a file with progress tracking
   * @param file_data - File data as Uint8Array
   * @param filename - Name of the file
   * @param progress_callback - Optional progress callback
   * @returns Promise resolving to file ID
   */
  upload_with_progress(
    file_data: Uint8Array,
    filename: string,
    progress_callback?: ProgressCallback
  ): Promise<string>;

  /**
   * Download a file with progress tracking
   * @param file_id - ID of the file to download
   * @param progress_callback - Optional progress callback
   * @returns Promise resolving to file data
   */
  download_with_progress(
    file_id: string,
    progress_callback?: ProgressCallback
  ): Promise<Uint8Array>;

  /**
   * Cancel an ongoing operation
   * @param operation_id - ID of the operation to cancel
   */
  cancel_operation(operation_id: string): Promise<void>;
}

/**
 * File Manager
 * Advanced file management with chunking, caching, and resumable transfers
 */
export declare class FileManager {
  /**
   * Create a new file manager
   * @param file_client - File client instance
   */
  constructor(file_client: FileClient);

  /**
   * Register a JavaScript media engine for Web/WASM media tasks.
   * A function engine receives request JSON directly. An object engine may expose
   * composeMedia(request_json) for composition tasks and processMedia(request_json)
   * as a generic fallback.
   */
  static register_media_engine(engine: MediaEngine): void;

  /**
   * Upload a large file with chunking and progress tracking
   * @param file_data - File data as Uint8Array
   * @param filename - Name of the file
   * @param progress_callback - Optional progress callback
   * @returns Promise resolving to file ID
   */
  upload_large_file(
    file_data: Uint8Array,
    filename: string,
    progress_callback?: ProgressCallback
  ): Promise<string>;

  /**
   * Download a file with caching
   * @param file_id - ID of the file to download
   * @param progress_callback - Optional progress callback
   * @returns Promise resolving to file data
   */
  download_file(
    file_id: string,
    progress_callback?: ProgressCallback
  ): Promise<Uint8Array>;

  /**
   * Probe a cached original or derived variant without network access.
   * @param file_id - Source file ID
   * @param variant_json - Optional variant JSON, e.g. {"kind":"center_crop","width":120,"height":120,"format":"png"}
   */
  probe_cached_file_json(file_id: string, variant_json?: string | null): Promise<CachedFileHandle | null>;

  /**
   * Return a cached original handle, downloading the file on cache miss.
   * @param file_id - Source file ID
   * @param options_json - Optional lookup options JSON, e.g. {"force_refresh":false}
   * @param progress_callback - Optional progress callback for the download path
   */
  get_or_download_cached_file_json(
    file_id: string,
    options_json?: string | null,
    progress_callback?: ProgressCallback
  ): Promise<CachedFileHandle>;

  /**
   * Return a cached derived variant handle, creating it from the original on cache miss.
   * Web/WASM currently supports center_crop variants.
   */
  get_or_download_cached_variant_json(
    file_id: string,
    variant_json: string,
    options_json?: string | null,
    progress_callback?: ProgressCallback
  ): Promise<CachedFileHandle>;

  /** Remove a single cached variant. */
  remove_cached_variant_json(file_id: string, variant_json: string): Promise<void>;

  /** Remove the original and all cached variants for a source file. */
  remove_cached_file_family(file_id: string): Promise<void>;

  /**
   * Enqueue an upload task and return the task ID immediately
   * @param file_data - File data as Uint8Array
   * @param filename - Name of the file
   */
  enqueue_upload_file(file_data: Uint8Array, filename: string): Promise<string>;

  /**
   * Enqueue a download task and return the task ID immediately
   * @param file_id - ID of the file to download
   */
  enqueue_download_file(file_id: string): Promise<string>;

  /**
   * Pause a transfer task and interrupt the active request
   * @param task_id - ID of the queued transfer task
   */
  pause_transfer(task_id: string): Promise<void>;

  /**
   * Resume a paused transfer task and requeue it for dispatch
   * @param task_id - ID of the queued transfer task
   */
  resume_transfer(task_id: string): Promise<void>;

  /**
   * Cancel a transfer task and interrupt the active request
   * @param task_id - ID of the queued transfer task
   */
  cancel_transfer(task_id: string): Promise<void>;

  /**
   * Retry a failed or cancelled transfer task
   * @param task_id - ID of the queued transfer task
   */
  retry_transfer(task_id: string): Promise<void>;

  /**
   * Remove a non-running transfer task and release retained request snapshots
   * @param task_id - ID of the queued transfer task
   */
  remove_transfer(task_id: string): Promise<void>;

  /** Pause all queued/running upload tasks and block future upload dispatch. */
  pause_all_uploads(): Promise<void>;

  /** Resume upload dispatch for paused and pending tasks. */
  resume_all_uploads(): Promise<void>;

  /** Pause all queued/running download tasks and block future download dispatch. */
  pause_all_downloads(): Promise<void>;

  /** Resume download dispatch for paused and pending tasks. */
  resume_all_downloads(): Promise<void>;

  /**
   * Return the current status string for a queued transfer task
   * @param task_id - ID of the queued transfer task
   */
  get_transfer_task_status(task_id: string): string;

  /**
   * Return the queued transfer task snapshot, or null when not found
   * @param task_id - ID of the queued transfer task
   */
  get_transfer_task(task_id: string): WasmTransferTask | null;

  /**
   * Return true when a transfer still has a persisted request snapshot and can be requeued.
   * @param task_id - ID of the queued transfer task
   */
  is_transfer_resumable(task_id: string): boolean;

  /**
   * List queued transfer task snapshots with optional kind/status filters
   * @param kind - Optional task kind filter: upload or download
   * @param status - Optional task status filter
   */
  list_transfer_tasks(kind?: 'upload' | 'download' | string | null, status?: string | null): WasmTransferTask[];

  /**
   * Attach an initialized StorageManager and restore persisted transfer snapshots.
   * Non-terminal restored tasks are marked paused until the app explicitly resumes them.
   * @param storage - Initialized SDK StorageManager
   * @returns Number of restored task snapshots
   */
  attach_transfer_storage(storage: StorageManager): Promise<number>;

  /**
   * Set max concurrently running upload files. Values below 1 are clamped to 1.
   */
  set_upload_concurrency(limit: number): Promise<void>;

  /**
   * Set max concurrently running download files. Values below 1 are clamped to 1.
   */
  set_download_concurrency(limit: number): Promise<void>;

  /**
   * Create a browser object URL for a cached file payload
   * @param file_id - Cached file ID
   * @param mime_type - Optional MIME type for the Blob
   */
  create_cached_file_object_url(file_id: string, mime_type?: string | null): string;

  /**
   * Create a browser object URL from a wasm://cache/{file_id} path
   * @param cache_path - Cache path from a transfer task local_path
   * @param mime_type - Optional MIME type for the Blob
   */
  create_cached_file_object_url_from_path(cache_path: string, mime_type?: string | null): string;

  /**
   * Save a cached file using the browser File System Access picker
   * @param file_id - Cached file ID
   * @param suggested_name - Optional suggested filename
   * @param mime_type - Optional MIME type for picker metadata
   */
  save_cached_file_with_picker(file_id: string, suggested_name?: string | null, mime_type?: string | null): Promise<void>;

  /**
   * Revoke a browser object URL created by create_cached_file_object_url
   * @param object_url - Blob object URL
   */
  revoke_object_url(object_url: string): void;

  /**
   * Resume an interrupted upload
   * @param upload_id - ID of the upload to resume
   * @param progress_callback - Optional progress callback
   */
  resume_upload(
    upload_id: string,
    progress_callback?: ProgressCallback
  ): Promise<void>;

  /**
   * Clear the file cache
   */
  clear_cache(): Promise<void>;

  /**
   * Get the current cache size
   * @returns Cache size in bytes
   */
  get_cache_size(): Promise<number>;

  /**
   * Return Web/WASM media engine capability information as JSON.
   */
  ffmpeg_probe_json(): string;

  /**
   * Return Web/WASM media composition capability information as JSON.
   */
  media_composition_capabilities_json(): string;

  /**
   * Enqueue a media task using the shared JSON task protocol.
   * @param request_json - Media task request JSON
   */
  enqueue_media_task_json(request_json: string): Promise<MediaTask>;

  /**
   * Enqueue a media composition task using the shared JSON task protocol.
   * @param request_json - Media composition request JSON
   */
  enqueue_media_composition_json(request_json: string): Promise<MediaTask>;

  /**
   * Return a persisted media task snapshot as JSON.
   * @param task_id - Media task ID
   */
  get_media_task_json(task_id: string): Promise<string>;

  /**
   * List media task snapshots as JSON.
   * @param status - Optional status filter
   */
  list_media_tasks_json(status?: string | null): Promise<string>;

  /**
   * Cancel a media task snapshot.
   * @param task_id - Media task ID
   */
  cancel_media_task(task_id: string): Promise<void>;

  /**
   * Decode a cached WebM Custom Emoji first frame through the registered media engine.
   * @param file_id - Cached WebM file ID
   */
  decode_cached_webm_first_frame_png(file_id: string): Promise<MediaTask>;

  /**
   * Decode a cached WebM Custom Emoji frame sequence through the registered media engine.
   * @param file_id - Cached WebM file ID
   * @param max_frames - Maximum frames to derive
   * @param fallback_frame_interval_ms - Frame duration fallback
   */
  decode_cached_webm_frame_sequence_json(
    file_id: string,
    max_frames: number,
    fallback_frame_interval_ms: number
  ): Promise<MediaTask>;

  /**
   * Compress a cached PNG/JPEG image and return the derived file ID
   * @param file_id - Source cached file ID
   * @param quality - JPEG quality in range 1..=100; ignored for PNG
   */
  compress_cached_image(file_id: string, quality: number): Promise<string>;
}

/**
 * Notification token providers accepted by the authenticated IM host.
 */
export enum ImPushTokenProvider {
  Apns = 0,
  ApnsSandbox = 1,
  Fcm = 2,
  Harmony = 3,
}

/** Encryption mode supported by the authenticated browser IM runtime. */
export enum ImEncryption {
  Plain = 0,
  E2ee = 1,
}

/** A scoped profile observation. Only online observations carry an epoch-millisecond expiry. */
export type ImPublicPresence = { state: 'online'; expiresAt: number } | { state: 'offline' };

/** Public IM directory projection with exact decimal protocol identity. */
export interface ImPublicUser {
  userId: string;
  username: string | null;
  displayName: string;
  presence?: ImPublicPresence;
}

/** Server-confirmed identity of one connected client instance. */
export interface ConfirmedImScope {
  appId: string;
  userId: string;
  deviceRef: string;
}

/** Messaging client with WebSocket connectivity and account-scoped operations. */
export declare class MessagingClient {
  /** Searches users visible to this client's confirmed IM application. */
  searchImUsers(query: string, limit: number): Promise<ImPublicUser[]>;
  /** Reads a public profile, including presence when confirmed, with a full-width protocol ID. */
  getImUserProfile(userId: string): Promise<ImPublicUser>;

  /** Reads only this instance's server-confirmed scope; null before connection or after disconnect. */
  getConfirmedImScope(): Promise<ConfirmedImScope | null>;
  /**
   * Create a new messaging client
   * @param api_endpoint - API endpoint URL
   * @param auth_manager - Authentication manager instance
   */
  constructor(api_endpoint: string, auth_manager: AuthManager);
  /** Configure protocol runtime for authenticated requests. */
  configure_protocol_runtime(user_id: string, access_token: string, server_url?: string | null): Promise<any>;
  /** Configure protocol runtime with explicit backend app_id for multi-tenant deployments. */
  configure_protocol_runtime_with_app_id(user_id: string, access_token: string, server_url: string | null | undefined, app_id: bigint): Promise<any>;
  /** Configure the browser IM runtime from a platform device session and its Ed25519 signer. */
  configureProtocolRuntimeFromPlatform(
    auth_origin: string,
    wire_app_ref: string,
    device_session: string,
    app_access_token: string | null | undefined,
    noise_private_key: Uint8Array,
    sign_device_proof: (input: Uint8Array) => Uint8Array | Promise<Uint8Array>,
    encryption: ImEncryption,
  ): Promise<void>;
  /** Stages and confirms the file on the authenticated file connection. */
  uploadWire2Attachment(
    authOrigin: string, wireAppRef: string, deviceSession: string, noisePrivateKey: Uint8Array,
    signDeviceProof: (input: Uint8Array) => Uint8Array | Promise<Uint8Array>,
    conversation: string, clientMessageId: string, fileName: string, bytes: Uint8Array,
    signal: AbortSignal, onProgress: (uploadedBytes: number) => void,
    put?: ((grant: Wire2AttachmentPutGrant) => Promise<string | null>) | null,
    multipart?: Wire2AttachmentMultipartOptions | null,
  ): Promise<Wire2UploadedAttachment>;
  /** Cancels a previously staged direct attachment owned by this device session. */
  abortWire2MultipartAttachment(
    authOrigin: string, wireAppRef: string, deviceSession: string, noisePrivateKey: Uint8Array,
    signDeviceProof: (input: Uint8Array) => Uint8Array | Promise<Uint8Array>, fileId: string, uploadId: string,
  ): Promise<void>;
  /** Commits the confirmed reference under the same UUIDv7 as the upload. */
  queueWire2Attachment(conversation: string, clientMessageId: string, fileId: string,
    kind: Wire2UploadedAttachment['kind'], caption: string): Promise<void>;
  /** Reads a private message attachment through the connected platform device, with cancellation. */
  downloadWire2Attachment(
    authOrigin: string,
    wireAppRef: string,
    deviceSession: string,
    noisePrivateKey: Uint8Array,
    signDeviceProof: (input: Uint8Array) => Uint8Array | Promise<Uint8Array>,
    fileId: string,
    sizeBytes: string,
    mimeType: string,
    signal: AbortSignal,
  ): Promise<Uint8Array>;
  /** Reads inclusive decimal byte positions from an authorized message attachment. */
  downloadWire2AttachmentRange(
    authOrigin: string, wireAppRef: string, deviceSession: string, noisePrivateKey: Uint8Array,
    signDeviceProof: (input: Uint8Array) => Uint8Array | Promise<Uint8Array>,
    fileId: string, sizeBytes: string, mimeType: string, startByte: string, endByte: string, signal: AbortSignal,
  ): Promise<Uint8Array>;
  /** Configure an authenticated runtime with an explicit encryption mode. */
  configureProtocolRuntimeWithEncryption(
    user_id: string,
    access_token: string,
    server_url: string | null | undefined,
    encryption: ImEncryption,
    app_id?: bigint | null,
  ): Promise<any>;
  /** Register or replace the host's token using this client's authenticated Wire2 session. */
  registerPushToken(provider: ImPushTokenProvider, token: string): Promise<void>;
  /** Remove this account's device binding and revoke its authorization. */
  onHostLogout(): Promise<void>;
  /** Persists PLAIN text. Reuse the UUIDv7 for retries after reconnecting. */
  queueWire2Text(conversation: string, clientMessageId: string, text: string): Promise<void>;
  /** Queues a reply to an exact decimal history sequence, when available in this runtime. */
  queueWire2TextReply?(conversation: string, clientMessageId: string, targetSequence: string, text: string): Promise<void>;
  /** Queues an edit to a previously committed text message, when available in this runtime. */
  queueWire2TextEdit?(conversation: string, clientMessageId: string, target: Wire2TextEditTarget, text: string): Promise<void>;
  /** Queues a retraction to a previously committed message, when available in this runtime. */
  queueWire2Retract?(conversation: string, clientMessageId: string, target: Wire2MessageTarget): Promise<void>;
  /** Queues adding or removing a reaction, when available in this runtime. */
  queueWire2Reaction?(conversation: string, clientMessageId: string, target: Wire2MessageTarget, emoji: string, remove: boolean): Promise<void>;
  /** Reads this account's local delivery status without requiring a socket. */
  getWire2OutboxStatus(clientMessageId: string): Promise<Wire2OutboxStatus | null>;

  /**
   * Set message listener callback
   * @param callback - Message callback function
   */
  set_message_listener(callback?: MessageCallback): void;

  /**
   * Explicitly enable or disable the diagnostic raw messages.getHistory helper.
   * Disabled by default; App history loading should use get_message_history.
   */
  set_raw_history_diagnostic_enabled(enabled: boolean): void;

  /**
   * Set connection state listener callback
   * @param callback - Connection state callback function
   */
  set_connection_state_listener(callback?: ConnectionStateCallback): void;

  /**
   * Set SDK update listener callback.
   *
   * The callback receives raw update events. For `dialog_updated`, parse
   * `event.payloadJson` as `SdkDialogUpdatedPayload`.
   */
  set_update_listener(callback?: SdkUpdateListener | null): void;

  /**
   * Send a message
   * @param content - Message content
   * @param recipient - Message recipient
   */
  send_message(content: string, recipient: string): Promise<void>;

  /**
   * Get scoped private message history through the core hole-aware API.
   * @param limit - Maximum number of messages to retrieve
   * @param peer_user_id - Target private peer user ID as string
   * @returns Array of messages
   */
  get_message_history(limit: number, peer_user_id: string): Promise<Message[]>;
  /** Reads canonical Wire2 private history once the authenticated runtime is ready. */
  getHistory(conversation: string, query: Wire2HistoryQuery): Promise<Wire2HistoryPage>;
  /** Marks a PLAIN private dialog read through a positive decimal conversation position. */
  markRead(conversation: string, maxConvSeq: string): Promise<Wire2ReadReceipt>;
  /** Publishes short-lived typing for an authenticated private or basic-group conversation. */
  setWire2Typing(conversation: string, active: boolean): Promise<void>;
  /** Reads the authorized current basic group, when available in this runtime. */
  getCurrentBasicGroup?(groupId: string): Promise<Wire2BasicGroupIdentity>;
  /** Creates a basic group using a stable operation ID, when available in this runtime. */
  createWire2BasicGroup?(operationId: string, title: string, memberIds: string[]): Promise<Wire2GroupCreationResult>;
  /** Applies a stable member operation, when available in this runtime. */
  changeWire2BasicGroupMembership?(operationId: string, groupId: string, userId: string, action: Wire2GroupMembershipAction): Promise<Wire2GroupMembershipResult>;
  getWire2BasicGroupRoster(groupId: string): Promise<Wire2BasicGroupRoster>;
  editWire2BasicGroupInfo(groupId: string, field: Wire2GroupInfoField, value: string): Promise<void>;
  /** Requests a relay grant on the confirmed link. Available with the p2p feature. */
  getWire2TurnGrant?(): Promise<ImTurnGrant>;
  /** Pulls the current device's offline envelopes. Available with the p2p feature. */
  pullWire2P2pMailbox?(limit: number): Promise<Wire2P2pMailboxBatch>;
  /** Subscribes to future online call events. Available with the p2p feature. */
  subscribeWire2P2pCalls?(): Promise<Wire2P2pCallEvents>;
  /** Opens signaling for the given call and same-app device. Available with the p2p feature. */
  openWire2P2pCall?(callId: string, peerAccountId: string, peerDeviceId: string): Promise<Wire2P2pCall>;
  /** Registers the authenticated browser using the enrolled platform device signer. */
  registerWire2RelayCallEndpoint?(authOrigin: string, deviceSession: string,
    appAccessToken: string | null | undefined, noisePrivateKey: Uint8Array,
    signDeviceProof: (input: Uint8Array) => Uint8Array | Promise<Uint8Array>): Promise<Wire2RelayCallEndpoint>;
  /** Lists registered call devices for the specified account. Available with the p2p feature. */
  listWire2CallDevices?(accountId: string): Promise<Wire2RegisteredCallDevice[]>;
  publishWire2CallDeviceKey?(authOrigin: string, deviceSession: string, appAccessToken: string | undefined, noisePrivateKey: Uint8Array,
    publication: Wire2CallKeyPublication, signDeviceProof: (input: Uint8Array) => Uint8Array | Promise<Uint8Array>): Promise<Wire2CallKeyReceipt>;
  getWire2CallDeviceKey?(accountId: string, deviceId: string, revision?: string): Promise<Wire2CallDeviceKey | null>;
  /** Reads the current device's last publication as a decimal string, even after its proof expires. */
  getWire2OwnCallKeyRevision?(): Promise<string>;
  /** Sets the account's pin for a confirmed Wire2 private dialog or basic group. */
  setWire2DialogPinned(conversation: string, pinned: boolean): Promise<void>;
  setWire2DialogUnread(conversation: string, unread: boolean): Promise<void>;
  searchWire2Messages(conversation: string, query: string, before: string | undefined, limit: number): Promise<Wire2MessageSearchPage>;
  queueWire2Forward(conversation: string, clientMessageId: string, source: Wire2ForwardRequest): Promise<void>;

  /**
   * Search text messages in one private peer history.
   * @param query - Case-insensitive text query
   * @param limit - Maximum number of matched messages to return
   * @param peer_user_id - Target private peer user ID as string
   */
  search_messages(
    query: string,
    limit: number,
    peer_user_id?: string | null
  ): Promise<Message[]>;

  /**
   * Mark chat/channel history as read up to max_id.
   */
  read_peer_history(peer: PeerId, max_id: number | bigint): Promise<void>;

  /**
   * Mark chat/channel message contents as read.
   */
  read_peer_message_contents(
    peer: PeerId,
    message_ids: Array<number | bigint>
  ): Promise<void>;

  /**
   * Acknowledge received messages in chat/channel peer.
   */
  received_peer_messages(peer: PeerId, max_id: number | bigint): Promise<void>;

  /**
   * Query message view summary in chat/channel peer.
   */
  get_peer_message_views_summary(
    peer: PeerId,
    message_ids: Array<number | bigint>,
    increment: boolean
  ): Promise<MessageViewsSummary>;

  /**
   * Query unread mentions summary in chat/channel peer.
   */
  get_peer_unread_mentions_summary(
    peer: PeerId,
    limit: number,
    offset_id: number,
    top_msg_id?: number | null
  ): Promise<UnreadMentionsSummary>;

  /**
   * Query dialog unread marks summary.
   */
  get_dialog_unread_marks_summary(): Promise<DialogUnreadMarksSummary>;

  /**
   * Query dialog unread marks summary in chat/channel peer.
   */
  get_peer_dialog_unread_marks_summary(
    peer: PeerId
  ): Promise<DialogUnreadMarksSummary>;

  /**
   * Mark/unmark a chat/channel dialog unread.
   */
  mark_peer_dialog_unread(peer: PeerId, unread: boolean): Promise<boolean>;

  /**
   * Query local SDK dialog summaries through the high-level Core dialog API.
   */
  get_local_dialogs_page(folder_id: number, limit: number, offset: number): Promise<SdkDialogPage>;

  /**
   * Query one local SDK dialog summary by peer.
   */
  get_local_dialog(peer: PeerId): Promise<SdkDialogSummary | null>;

  /**
   * Query one local SDK dialog summary by composite dialog id.
   */
  get_local_dialog_by_id(dialog_id: DialogId): Promise<SdkDialogSummary | null>;

  /**
   * Diagnostic raw query helper for messages.getHistory. Disabled by default; enable only with set_raw_history_diagnostic_enabled(true).
   */
  get_history(
    peer: PeerId,
    limit: number,
    offset_id: number
  ): Promise<RawMessagesSummary>;

  /**
   * Raw query helper for messages.getMessages.
   */
  get_messages(message_ids: number[]): Promise<RawMessagesSummary>;

  /**
   * Query top reactions summary.
   */
  get_top_reactions_summary(
    limit: number,
    hash: number | bigint
  ): Promise<ReactionSummary>;

  /**
   * Query recent reactions summary.
   */
  get_recent_reactions_summary(
    limit: number,
    hash: number | bigint
  ): Promise<ReactionSummary>;

  /**
   * Query default tag reactions summary.
   */
  get_default_tag_reactions_summary(
    hash: number | bigint
  ): Promise<ReactionSummary>;

  /**
   * Connect to the messaging service
   */
  connect(): Promise<void>;

  /**
   * Disconnect from the messaging service
   */
  disconnect(): Promise<void>;
}

/**
 * Storage Manager
 * IndexedDB-based storage for persistent data
 */
export declare class StorageManager {
  /**
   * Create a new storage manager
   * @param db_name - Database name
   */
  constructor(db_name: string);

  /**
   * Initialize the storage database
   * @returns Initialization result
   */
  initialize(): Promise<string>;

  /**
   * Store data in the database
   * @param store_name - Store name
   * @param key - Data key
   * @param value - Data value
   * @returns Storage result
   */
  store(store_name: string, key: string, value: any): Promise<string>;

  /**
   * Retrieve data from the database
   * @param store_name - Store name
   * @param key - Data key
   * @returns Retrieved data
   */
  retrieve(store_name: string, key: string): Promise<any>;

  /**
   * Delete data from the database
   * @param store_name - Store name
   * @param key - Data key
   * @returns Deletion result
   */
  delete(store_name: string, key: string): Promise<string>;

  /**
   * Clear all data from a store
   * @param store_name - Store name
   * @returns Clear result
   */
  clear_store(store_name: string): Promise<string>;

  /**
   * Get storage size statistics
   * @returns Storage size in bytes
   */
  get_storage_size(): Promise<number>;

  /**
   * Get all keys from a store
   * @param store_name - Store name
   * @returns Array of keys
   */
  get_all_keys(store_name: string): Promise<string[]>;

  /**
   * Get storage statistics
   * @returns Storage statistics object
   */
  get_storage_stats(): Promise<any>;

  /**
   * Check if the database is initialized
   * @returns True if initialized
   */
  is_initialized(): boolean;

  /**
   * Perform database migration
   * @param new_version - New database version
   */
  migrate(new_version: number): Promise<any>;

  /**
   * Create a storage manager with custom configuration
   * @param config_js - Configuration object
   * @returns Storage manager instance
   */
  static with_config(config_js: any): StorageManager;
}

/**
 * Cache Manager
 * High-performance caching with TTL and size limits
 */
export declare class CacheManager {
  /**
   * Create a new cache manager
   * @param max_size - Maximum cache size in bytes
   */
  constructor(max_size: number);

  /**
   * Initialize the cache
   * @returns Initialization result
   */
  initialize(): Promise<string>;

  /**
   * Cache data without expiry
   * @param key - Cache key
   * @param data - Data to cache
   * @returns Cache result
   */
  cache(key: string, data: any): Promise<string>;

  /**
   * Cache data with optional expiry
   * @param key - Cache key
   * @param data - Data to cache
   * @param ttl_seconds - Time to live in seconds
   * @returns Cache result
   */
  cache_with_expiry(key: string, data: any, ttl_seconds?: number): Promise<string>;

  /**
   * Get cached data
   * @param key - Cache key
   * @returns Cached data or null
   */
  get(key: string): Promise<any>;

  /**
   * Remove cached data
   * @param key - Cache key
   * @returns Removal result
   */
  remove(key: string): Promise<string>;

  /**
   * Clear all cached data
   * @returns Clear result
   */
  clear(): Promise<string>;

  /**
   * Get cache statistics
   * @returns Cache statistics
   */
  get_stats(): Promise<any>;

  /**
   * Clean up expired entries
   * @returns Cleanup result
   */
  cleanup_expired(): Promise<any>;

  /**
   * Enforce cache size limits
   * @returns Enforcement result
   */
  enforce_size_limit(): Promise<any>;
}

/**
 * Batch Operations
 * Efficient bulk operations for storage
 */
export declare class BatchOperations {
  /**
   * Create a new batch operations instance
   * @param storage - Storage manager instance
   */
  constructor(storage: StorageManager);

  /**
   * Store multiple key-value pairs in a single transaction
   * @param store_name - Store name
   * @param items - Items to store
   * @returns Batch store result
   */
  batch_store(store_name: string, items: any): Promise<any>;

  /**
   * Retrieve multiple values by keys
   * @param store_name - Store name
   * @param keys - Keys to retrieve
   * @returns Retrieved values
   */
  batch_retrieve(store_name: string, keys: any): Promise<any>;

  /**
   * Delete multiple keys
   * @param store_name - Store name
   * @param keys - Keys to delete
   * @returns Deletion result
   */
  batch_delete(store_name: string, keys: any): Promise<any>;
}

/**
 * Performance Timer
 * High-resolution performance measurement
 */
export declare class PerformanceTimer {
  /**
   * Create a new performance timer
   * @param label - Timer label for identification
   */
  constructor(label: string);

  /**
   * End the timer and return elapsed time
   * @returns Elapsed time in milliseconds
   */
  end(): number;
}

/**
 * Main SDK Client
 * Central entry point for all SDK functionality
 */
export declare class SdkClient {
  /**
   * Create a new SDK client
   * @param config - SDK configuration
   */
  constructor(config: SdkConfig);

  /**
   * Initialize the SDK client
   * @returns Initialization result
   */
  initialize(): Promise<string>;

  /**
   * Get the authentication manager
   * @returns Authentication manager instance
   */
  get_auth_manager(): AuthManager;

  /**
   * Get the file manager
   * @returns File manager instance
   */
  get_file_manager(): FileManager;

  /**
   * Get the messaging client
   * @returns Messaging client instance
   */
  get_messaging_client(): MessagingClient;

  /**
   * Get the storage manager
   * @returns Storage manager instance
   */
  get_storage_manager(): StorageManager;

  /**
   * Check if the SDK is ready
   * @returns True if ready
   */
  is_ready(): boolean;

  /**
   * Shutdown the SDK
   * @returns Shutdown result
   */
  shutdown(): Promise<string>;

  /**
   * Get SDK configuration
   * @returns SDK configuration
   */
  get_config(): SdkConfig;
}

/**
 * P2P transport capability available to Web/WASM callers.
 */
export declare class WasmP2pTransportCapability {
  /** Whether direct P2P connectivity is supported. */
  readonly directP2pSupported: boolean;
  /** Whether relay transport is supported. */
  readonly relaySupported: boolean;
  /** Whether LAN discovery is supported. */
  readonly lanDiscoverySupported: boolean;
  /** Whether background listening is supported. */
  readonly backgroundListenSupported: boolean;
  /** Whether Web/WASM is limited to relay-only transport. */
  readonly webRelayOnly: boolean;
}

/**
 * Encrypted P2P transport envelope DTO for Web/WASM callers.
 */
export declare class WasmP2pTransportEnvelope {
  constructor(
    version: number,
    app_id: number | bigint,
    trace_id: string,
    sender_account_id: number | bigint,
    sender_device_id: number | bigint,
    target_account_id: number | bigint,
    target_device_id: number | bigint,
    payload_type: number,
    route: number,
    encrypted_payload: Uint8Array,
    encrypted_file_refs: string[],
    created_at: number | bigint,
    ttl_seconds: number | bigint,
  );
  /** Envelope trace id. */
  readonly traceId: string;
}

// ============================================================================
// Utility Functions
// ============================================================================

/**
 * Get the SDK version
 * @returns SDK version string
 */
export declare function sdk_version(): string;

/**
 * Get build information
 * @returns Build information object
 */
export declare function build_info(): any;

/**
 * Convert bytes to a JavaScript Uint8Array
 * @param data - Input data
 * @returns Uint8Array
 */
export declare function bytes_to_uint8_array(data: Uint8Array): Uint8Array;

/**
 * Convert a JavaScript Uint8Array to bytes
 * @param array - Input array
 * @returns Converted bytes
 */
export declare function uint8_array_to_bytes(array: Uint8Array): Uint8Array;

/**
 * Get current timestamp in milliseconds
 * @returns Current timestamp
 */
export declare function current_timestamp(): number;

/**
 * Generate a UUID v4
 * @returns UUID string
 */
export declare function generate_uuid(): string;

/**
 * Format file size in human readable format
 * @param size - Size in bytes
 * @returns Formatted size string
 */
export declare function format_file_size(size: number): string;

/**
 * Check if running in a web worker
 * @returns True if in web worker
 */
export declare function is_web_worker(): boolean;

/**
 * Check if running in Node.js
 * @returns True if in Node.js
 */
export declare function is_node_js(): boolean;

/**
 * Get user agent string
 * @returns User agent string or undefined
 */
export declare function get_user_agent(): string | undefined;

/**
 * Check if IndexedDB is supported
 * @returns True if IndexedDB is supported
 */
export declare function is_indexeddb_supported(): boolean;

/**
 * Check if Web Workers are supported
 * @returns True if Web Workers are supported
 */
export declare function is_web_workers_supported(): boolean;

/**
 * Log a message to the console with timestamp
 * @param level - Log level
 * @param message - Log message
 */
export declare function log_with_timestamp(level: string, message: string): void;

/**
 * Return P2P transport capability for Web/WASM.
 * Web currently exposes relay-only capability and does not promise direct UDP P2P.
 */
export declare function getP2pTransportCapability(): WasmP2pTransportCapability;

/**
 * Initialize the WASM module
 * This must be called before using any other SDK functionality
 */
export declare function init(): void;

// ============================================================================
// Module Initialization Types
// ============================================================================

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
  readonly memory: WebAssembly.Memory;
  // Additional WASM exports are available but not exposed in TypeScript
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Synchronously instantiate the WASM module
 * @param module - WASM module input
 * @returns Init output
 */
export declare function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * Asynchronously instantiate the WASM module
 * @param module_or_path - Module or path to module
 * @returns Promise resolving to init output
 */
export default function __wbg_init(
  module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>
): Promise<InitOutput>;

// ============================================================================
// Convenience Default Export
// ============================================================================

/**
 * Default Owl SDK class for convenient usage
 */
export declare class MpSdk {
  /**
   * Create a new SDK client with configuration
   * @param config - SDK configuration
   * @returns SDK client instance
   */
  static create(config: SdkConfig): SdkClient;

  /**
   * Get SDK version
   * @returns Version string
   */
  static version(): string;

  /**
   * Check if the SDK is supported in the current environment
   * @returns True if supported
   */
  static isSupported(): boolean;

  /**
   * Initialize the SDK with default configuration
   * @returns Promise resolving when initialized
   */
  static init(): Promise<void>;
}

// ============================================================================
// Module Augmentation for Global Usage
// ============================================================================

declare global {
  interface Window {
    MpSdk?: typeof MpSdk;
  }
}

export function verifyPluginPackageJson(inputJson: string): string;
export function canonicalizePluginManifestJson(manifestJson: string): string;
export function hashPluginPackageFilesJson(inputJson: string): string;
