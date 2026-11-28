import type { Wire2HistoryPage, Wire2HistoryQuery, Wire2ReadReceipt } from "../types/wire2-history.js";
export type { Wire2HistoryMessage, Wire2HistoryPage, Wire2HistoryQuery, Wire2MessageRef, Wire2ReadReceipt } from "../types/wire2-history.js";
import type { Wire2OutboxStatus } from "../types/wire2-outbox.js";
export type { Wire2OutboxStatus } from "../types/wire2-outbox.js";

/**
 * Owl SDK WebAssembly TypeScript Definitions
 * 
 * This file provides TypeScript type definitions for the Owl SDK WASM bindings.
 * It enables full type safety when using the SDK from TypeScript applications.
 */

export interface SdkConfig {
  api_endpoint: string;
  /** IndexedDB database name prefix (the browser form of the native storage directory). */
  storage_path?: string;
  cache_size_limit: number;
  chunk_size: number;
  enable_auto_retry: boolean;
}

export interface SdkError {
  kind: string;
  message: string;
  toString(): string;
}

export interface Message {
  id: string;
  content: string;
  sender: string;
  recipient: string;
  timestamp: number;
}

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

export type ProgressCallback = (current: number, total: number) => void;
export type MessageCallback = (message: Message) => void;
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

export interface SdkUpdateEvent<K extends string = SdkUpdateKind | string> {
  kind: K;
  payloadJson: string;
  payload_json?: string;
}

/** Parsed payloadJson for a Wire2 sync guard error. */
export type SdkSyncErrorPayload =
  | { kind: 'sync_error'; reason: 'ack_beyond_delivered'; fatal: false }
  | { kind: 'sync_error'; reason: 'position_ahead'; queue: 'qts'; fatal: true };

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

export class AuthManager {
  constructor(api_endpoint: string);
  login(username: string, password: string): Promise<void>;
  logout(): Promise<void>;
  get_token(): Promise<string | null>;
  is_authenticated(): Promise<boolean>;
  refresh_token(): Promise<void>;
}

export class FileClient {
  constructor(api_endpoint: string, auth_manager: AuthManager);
  /** Configure protocol runtime for authenticated requests. */
  configure_protocol_runtime(user_id: string, access_token: string, server_url?: string | null): Promise<any>;
  /** Configure protocol runtime with explicit backend app_id for multi-tenant deployments. */
  configure_protocol_runtime_with_app_id(user_id: string, access_token: string, server_url: string | null | undefined, app_id: bigint): Promise<any>;
  set_app_id(app_id: number): void;
  app_id(): number;
  generate_file_id(
    app_id: number,
    user_id: number,
    encrypt_type: number,
    content_type: number,
    bucket: string
  ): string;
  upload_with_progress(
    file_data: Uint8Array,
    filename: string,
    progress_callback?: ProgressCallback
  ): Promise<string>;
  download_with_progress(
    file_id: string,
    progress_callback?: ProgressCallback
  ): Promise<Uint8Array>;
  cancel_operation(operation_id: string): Promise<void>;
}

export class FileManager {
  constructor(file_client: FileClient);
  static register_media_engine(engine: MediaEngine): void;
  upload_large_file(
    file_data: Uint8Array,
    filename: string,
    progress_callback?: ProgressCallback
  ): Promise<string>;
  download_file(
    file_id: string,
    progress_callback?: ProgressCallback
  ): Promise<Uint8Array>;
  probe_cached_file_json(file_id: string, variant_json?: string | null): Promise<CachedFileHandle | null>;
  get_or_download_cached_file_json(
    file_id: string,
    options_json?: string | null,
    progress_callback?: ProgressCallback
  ): Promise<CachedFileHandle>;
  get_or_download_cached_variant_json(
    file_id: string,
    variant_json: string,
    options_json?: string | null,
    progress_callback?: ProgressCallback
  ): Promise<CachedFileHandle>;
  remove_cached_variant_json(file_id: string, variant_json: string): Promise<void>;
  remove_cached_file_family(file_id: string): Promise<void>;
  enqueue_upload_file(file_data: Uint8Array, filename: string): Promise<string>;
  enqueue_download_file(file_id: string): Promise<string>;
  pause_transfer(task_id: string): Promise<void>;
  resume_transfer(task_id: string): Promise<void>;
  cancel_transfer(task_id: string): Promise<void>;
  retry_transfer(task_id: string): Promise<void>;
  remove_transfer(task_id: string): Promise<void>;
  pause_all_uploads(): Promise<void>;
  resume_all_uploads(): Promise<void>;
  pause_all_downloads(): Promise<void>;
  resume_all_downloads(): Promise<void>;
  get_transfer_task_status(task_id: string): string;
  get_transfer_task(task_id: string): WasmTransferTask | null;
  is_transfer_resumable(task_id: string): boolean;
  list_transfer_tasks(kind?: 'upload' | 'download' | string | null, status?: string | null): WasmTransferTask[];
  attach_transfer_storage(storage: StorageManager): Promise<number>;
  set_upload_concurrency(limit: number): Promise<void>;
  set_download_concurrency(limit: number): Promise<void>;
  create_cached_file_object_url(file_id: string, mime_type?: string | null): string;
  create_cached_file_object_url_from_path(cache_path: string, mime_type?: string | null): string;
  save_cached_file_with_picker(file_id: string, suggested_name?: string | null, mime_type?: string | null): Promise<void>;
  revoke_object_url(object_url: string): void;
  resume_upload(
    upload_id: string,
    progress_callback?: ProgressCallback
  ): Promise<void>;
  clear_cache(): Promise<void>;
  get_cache_size(): Promise<number>;
  ffmpeg_probe_json(): string;
  media_composition_capabilities_json(): string;
  enqueue_media_task_json(request_json: string): Promise<MediaTask>;
  enqueue_media_composition_json(request_json: string): Promise<MediaTask>;
  get_media_task_json(task_id: string): Promise<string>;
  list_media_tasks_json(status?: string | null): Promise<string>;
  cancel_media_task(task_id: string): Promise<void>;
  decode_cached_webm_first_frame_png(file_id: string): Promise<MediaTask>;
  decode_cached_webm_frame_sequence_json(
    file_id: string,
    max_frames: number,
    fallback_frame_interval_ms: number
  ): Promise<MediaTask>;
  compress_cached_image(file_id: string, quality: number): Promise<string>;
}

export enum ImPushTokenProvider {
  Apns = 0,
  ApnsSandbox = 1,
  Fcm = 2,
  Harmony = 3,
}

export class MessagingClient {
  constructor(api_endpoint: string, auth_manager: AuthManager);
  /** Configure protocol runtime for authenticated requests. */
  configure_protocol_runtime(user_id: string, access_token: string, server_url?: string | null): Promise<any>;
  /** Configure protocol runtime with explicit backend app_id for multi-tenant deployments. */
  configure_protocol_runtime_with_app_id(user_id: string, access_token: string, server_url: string | null | undefined, app_id: bigint): Promise<any>;
  registerPushToken(provider: ImPushTokenProvider, token: string): Promise<void>;
  onHostLogout(): Promise<void>;
  /** Persists PLAIN text. Reuse the UUIDv7 for retries after reconnecting. */
  queueWire2Text(conversation: string, clientMessageId: string, text: string): Promise<void>;
  /** Reads this account's local delivery status without requiring a socket. */
  getWire2OutboxStatus(clientMessageId: string): Promise<Wire2OutboxStatus | null>;
  set_message_listener(callback?: MessageCallback): void;
  set_raw_history_diagnostic_enabled(enabled: boolean): void;
  set_connection_state_listener(callback?: ConnectionStateCallback): void;
  set_update_listener(callback?: SdkUpdateListener | null): void;
  send_message(content: string, recipient: string): Promise<void>;
  get_message_history(limit: number, peer_user_id: string): Promise<Message[]>;
  /** Reads canonical Wire2 private history once the authenticated runtime is ready. */
  getHistory(conversation: string, query: Wire2HistoryQuery): Promise<Wire2HistoryPage>;
  /** Marks a PLAIN private dialog read through a positive decimal conversation position. */
  markRead(conversation: string, maxConvSeq: string): Promise<Wire2ReadReceipt>;
  search_messages(
    query: string,
    limit: number,
    peer_user_id?: string | null
  ): Promise<Message[]>;
  read_peer_history(peer: PeerId, max_id: number | bigint): Promise<void>;
  read_peer_message_contents(
    peer: PeerId,
    message_ids: Array<number | bigint>
  ): Promise<void>;
  received_peer_messages(peer: PeerId, max_id: number | bigint): Promise<void>;
  get_peer_message_views_summary(
    peer: PeerId,
    message_ids: Array<number | bigint>,
    increment: boolean
  ): Promise<MessageViewsSummary>;
  get_peer_unread_mentions_summary(
    peer: PeerId,
    limit: number,
    offset_id: number,
    top_msg_id?: number | null
  ): Promise<UnreadMentionsSummary>;
  get_dialog_unread_marks_summary(): Promise<DialogUnreadMarksSummary>;
  get_peer_dialog_unread_marks_summary(
    peer: PeerId
  ): Promise<DialogUnreadMarksSummary>;
  mark_peer_dialog_unread(peer: PeerId, unread: boolean): Promise<boolean>;
  get_local_dialogs_page(folder_id: number, limit: number, offset: number): Promise<SdkDialogPage>;
  get_local_dialog(peer: PeerId): Promise<SdkDialogSummary | null>;
  get_local_dialog_by_id(dialog_id: DialogId): Promise<SdkDialogSummary | null>;
  /** Diagnostic raw messages.getHistory helper. Disabled by default; enable only with set_raw_history_diagnostic_enabled(true). */
  get_history(
    peer: PeerId,
    limit: number,
    offset_id: number
  ): Promise<RawMessagesSummary>;
  get_messages(message_ids: number[]): Promise<RawMessagesSummary>;
  get_top_reactions_summary(
    limit: number,
    hash: number | bigint
  ): Promise<ReactionSummary>;
  get_recent_reactions_summary(
    limit: number,
    hash: number | bigint
  ): Promise<ReactionSummary>;
  get_default_tag_reactions_summary(
    hash: number | bigint
  ): Promise<ReactionSummary>;
  connect(): Promise<void>;
  disconnect(): Promise<void>;
}

export class StorageManager {
  constructor(db_name: string);
  initialize(): Promise<string>;
  store(store_name: string, key: string, value: any): Promise<string>;
  retrieve(store_name: string, key: string): Promise<any>;
  delete(store_name: string, key: string): Promise<string>;
  clear_store(store_name: string): Promise<string>;
  get_storage_size(): Promise<number>;
}

export class CacheManager {
  constructor(max_size: number);
  initialize(): Promise<string>;
  cache(key: string, data: any): Promise<string>;
  get(key: string): Promise<any>;
  remove(key: string): Promise<string>;
  clear(): Promise<string>;
  size(): Promise<number>;
}

export class SdkClient {
  constructor(config: SdkConfig);
  initialize(): Promise<string>;
  get_auth_manager(): AuthManager;
  get_file_manager(): FileManager;
  get_messaging_client(): MessagingClient;
  is_ready(): boolean;
  shutdown(): Promise<string>;
  get_config(): SdkConfig;
}

export class WasmP2pTransportCapability {
  readonly directP2pSupported: boolean;
  readonly relaySupported: boolean;
  readonly lanDiscoverySupported: boolean;
  readonly backgroundListenSupported: boolean;
  readonly webRelayOnly: boolean;
}

export class WasmP2pTransportEnvelope {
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
  readonly traceId: string;
}

export class PerformanceTimer {
  constructor(label: string);
  end(): number;
}

// Utility functions
export function sdk_version(): string;
export function build_info(): any;
export function bytes_to_uint8_array(data: Uint8Array): Uint8Array;
export function uint8_array_to_bytes(array: Uint8Array): Uint8Array;
export function current_timestamp(): number;
export function generate_uuid(): string;
export function format_file_size(size: number): string;
export function is_web_worker(): boolean;
export function is_node_js(): boolean;
export function get_user_agent(): string | undefined;
export function is_indexeddb_supported(): boolean;
export function is_web_workers_supported(): boolean;
export function log_with_timestamp(level: string, message: string): void;
export function getP2pTransportCapability(): WasmP2pTransportCapability;
export function verifyPluginPackageJson(inputJson: string): string;
export function canonicalizePluginManifestJson(manifestJson: string): string;
export function hashPluginPackageFilesJson(inputJson: string): string;

// Initialize the WASM module
export function init(): void;

// Default export for convenience
export default class MpSdk {
  static create(config: SdkConfig): SdkClient;
  static version(): string;
  static isSupported(): boolean;
}
