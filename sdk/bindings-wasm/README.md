# Web SDK bindings

[![npm version](https://badge.fury.io/js/%40mp%2Fsdk-wasm.svg)](https://badge.fury.io/js/%40mp%2Fsdk-wasm)
[![TypeScript](https://img.shields.io/badge/TypeScript-Ready-blue.svg)](https://www.typescriptlang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)

Browser bindings for the platform host and standalone Wire2 IM. The package ships declarations generated from each WASM build.
For strict TypeScript projects with a custom `lib` list, include `DOM` and `ESNext.Disposable` for the generated browser and resource-disposal types.

## Features

- 🚀 **High Performance**: The default Web host has a 2 MiB gzip budget.
- 📁 **File Management**: Upload, download, and manage files with progress tracking and resumable transfers
- 💬 **Real-time Messaging**: WebSocket-based messaging with connection state management
- 🔐 **Authentication**: Secure user authentication with token management
- 💾 **IndexedDB Storage**: Persistent local storage with batch operations and caching
- 📦 **Multiple Targets**: Support for web, Node.js, bundlers, and no-modules environments
- 🔧 **TypeScript**: Full TypeScript support with comprehensive type definitions
- 🌐 **Cross-Platform**: Works in browsers, Node.js, and web workers

## Installation

```bash
npm install @mp/sdk-wasm
```

## Platform host

The default build includes application launch, the native bridge and IndexedDB storage. Build with `--im` to include the authenticated application's IM client and its persistent outbox. This build prints the gzip size for each target.

```sh
npm run build
npm run build -- --im
```

Initialize the WASM module and pass the host configuration and device signer provided by your integration.

```typescript
import init, { MpSdk } from '@mp/sdk-wasm';

await init();
const sdk = await MpSdk.create(hostConfig, devicePorts);
const launch = await sdk.prepareLaunch(appId);
if (launch.allowed && launch.ticket) {
  const session = await sdk.bindApp(appId, launch.ticket, hostUserToken);
  // The IM build exposes await session.im().
}
await sdk.shutdown();
```

For standalone Wire2 integrations, the IM build also provides `MessagingClient.forWire2(apiEndpoint)`. Configure it with the host's authorized Wire2 credentials before connecting.

## Compatibility build

The examples below use the historical `SdkClient`, `AuthManager` and file APIs. Generate a local compatibility artifact from this crate directory to run them.

```sh
wasm-pack build --target web --out-dir pkg-legacy-web -- --locked --no-default-features \
  --features legacy-client,js,single-threaded,client-storage-indexeddb,animation
```

### ES Modules (Recommended)

```typescript
import init, { SdkClient, SdkConfig } from './pkg-legacy-web/mp_sdk_wasm.js';

// Initialize the WASM module
await init();

// Create SDK configuration
const config = new SdkConfig('https://api.example.com');

// Create and initialize SDK client
const client = new SdkClient(config);
await client.initialize();

// Use the SDK
const authManager = client.get_auth_manager();
await authManager.login('username', 'password');

const fileManager = client.get_file_manager();
const fileId = await fileManager.upload_large_file(
  fileData,
  'example.pdf',
  (current, total) => {
    console.log(`Upload progress: ${(current / total * 100).toFixed(1)}%`);
  }
);
```

### CommonJS (Node.js)

Generate the compatibility artifact with `--target nodejs --out-dir pkg-legacy-nodejs`.

```javascript
const { SdkClient, SdkConfig } = require('./pkg-legacy-nodejs/mp_sdk_wasm.js');

async function main() {
  const config = new SdkConfig('https://api.example.com');

  const client = new SdkClient(config);
  await client.initialize();

  // Use the SDK...
}

main().catch(console.error);
```

### Script Tag (No Modules)

Generate the compatibility artifact with `--target no-modules --out-dir pkg-legacy-no-modules`.

```html
<script src="./pkg-legacy-no-modules/mp_sdk_wasm.js"></script>
<script>
  wasm_bindgen('./pkg-legacy-no-modules/mp_sdk_wasm_bg.wasm').then(() => {
    const { SdkClient, SdkConfig } = wasm_bindgen;
    const config = new SdkConfig('https://api.example.com');

    const client = new SdkClient(config);
    client.initialize().then(() => {
      console.log('SDK initialized');
    });
  });
</script>
```

## Compatibility API reference

### Core Classes

#### `SdkClient`

Main entry point for the SDK.

```typescript
class SdkClient {
  constructor(config: SdkConfig);
  initialize(): Promise<string>;
  get_auth_manager(): AuthManager;
  get_file_manager(): FileManager;
  get_messaging_client(): MessagingClient;
  get_storage_manager(): StorageManager;
  is_ready(): boolean;
  shutdown(): Promise<string>;
}
```

#### `AuthManager`

Handles user authentication and token management.

```typescript
class AuthManager {
  constructor(api_endpoint: string);
  login(username: string, password: string): Promise<void>;
  logout(): Promise<void>;
  get_token(): Promise<string | null>;
  is_authenticated(): Promise<boolean>;
  refresh_token(): Promise<void>;
}
```

#### `FileManager`

Advanced file management with chunking and caching.

```typescript
class FileClient {
  constructor(api_endpoint: string, auth_manager: AuthManager);
  set_app_id(app_id: number): void;
  app_id(): number;
  generate_file_id(
    app_id: number,
    user_id: number,
    encrypt_type: number,
    content_type: number,
    bucket: string
  ): string;
  upload_with_progress(file_data: Uint8Array, filename: string, progress_callback?: ProgressCallback): Promise<string>;
  download_with_progress(file_id: string, progress_callback?: ProgressCallback): Promise<Uint8Array>;
  cancel_operation(operation_id: string): Promise<void>;
}

interface WasmTransferTask {
  task_id: string;
  kind: 'upload' | 'download';
  status: 'pending' | 'running' | 'paused' | 'cancelled' | 'completed' | 'failed' | string;
  file_id?: string | null;
  filename?: string | null;
  local_path?: string | null;
}

class FileManager {
  constructor(file_client: FileClient);
  upload_large_file(
    file_data: Uint8Array,
    filename: string,
    progress_callback?: ProgressCallback
  ): Promise<string>;
  download_file(
    file_id: string,
    progress_callback?: ProgressCallback
  ): Promise<Uint8Array>;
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
  resume_upload(upload_id: string, progress_callback?: ProgressCallback): Promise<void>;
  clear_cache(): Promise<void>;
  get_cache_size(): Promise<number>;
  compress_cached_image(file_id: string, quality: number): Promise<string>;
}
```

#### `MessagingClient`

Real-time messaging with WebSocket connectivity.

```typescript
class MessagingClient {
  constructor(api_endpoint: string, auth_manager: AuthManager);
  configureProtocolRuntimeFromPlatform(
    auth_origin: string,
    wire_app_ref: string,
    device_session: string,
    app_access_token: string | null | undefined,
    noise_private_key: Uint8Array,
    sign_device_proof: (input: Uint8Array) => Uint8Array | Promise<Uint8Array>,
    encryption: ImEncryption
  ): Promise<void>;
  configure_protocol_runtime(
    user_id: string,
    access_token: string,
    server_url?: string | null
  ): Promise<void>;
  configure_protocol_runtime_with_app_id(
    user_id: string,
    access_token: string,
    server_url: string | null | undefined,
    app_id: bigint
  ): Promise<void>;
  set_message_listener(callback?: MessageCallback): void;
  set_connection_state_listener(callback?: ConnectionStateCallback): void;
  setWire2Typing(conversation: string, active: boolean): Promise<void>;
  setWire2DialogPinned(conversation: string, pinned: boolean): Promise<void>;
  send_message(content: string, recipient: string): Promise<void>;
  get_message_history(limit: number, peer_user_id: string): Promise<Message[]>;
  getHistory(conversation: string, query: Wire2HistoryQuery): Promise<Wire2HistoryPage>;
  markRead(conversation: string, maxConvSeq: string): Promise<Wire2ReadReceipt>;
  get_local_dialogs_page(folder_id: number, limit: number, offset: number): Promise<SdkDialogPage>;
  get_local_dialog(peer: PeerId): Promise<SdkDialogSummary | null>;
  get_local_dialog_by_id(dialog_id: DialogId): Promise<SdkDialogSummary | null>;
  connect(): Promise<void>;
  disconnect(): Promise<void>;
}
```

For a browser platform session, pass the registered device session, the
independent 32-byte Noise private key, and a callback backed by the registered
Ed25519 device key. The callback signs only the SDK-provided proof bytes; keep
device session tokens in memory and do not store signing inputs or access
tokens in browser storage. `ImEncryption.Plain` is currently supported by the
platform runtime; `ImEncryption.E2ee` rejects until the browser runtime supports
that mode.

```typescript
await messaging.configureProtocolRuntimeFromPlatform(
  authOrigin,
  wireAppRef,
  deviceSession,
  undefined,
  noisePrivateKey,
  input => deviceKey.sign(input),
  ImEncryption.Plain
);
```

Use `get_message_history` to load legacy private history by `peer_user_id`. It
uses the core hole-aware history API and closes local message holes after remote recovery.
For multi-tenant backend deployments, configure the runtime with
`configure_protocol_runtime_with_app_id(...)` so the WASM IndexedDB updates
storage and `updates.getDifference` use the backend `app_id` partition instead
of the default user-id partition.
The lower-level `get_history(...)` helper maps directly to the diagnostic RPC.
Explicit diagnostics can enable it with `set_raw_history_diagnostic_enabled(true)`.

For canonical Wire2 PLAIN private history, set `wire2_message_envelope_v2: true`
in the host's `AUTH_JSON` runtime configuration. The gateway must select
`im.envelope.v2`. Once `configure_protocol_runtime_with_app_id` resolves, use the
same `MessagingClient` instance to read history.

```typescript
const dm = "dm:11:30";
const latest = await messaging.getHistory(dm, { limit: 20 });
const oldest = latest.messages.at(-1);
if (oldest) {
  const previous = await messaging.getHistory(dm, { before: oldest.convSeq, limit: 20 });
  renderMessages(previous.messages);
}
```

`before`, `after`, and `around` accept one positive decimal string per query.
Omitting the position reads the latest page. The result is ordered newest first.
Conversation positions, author IDs, random IDs, and device IDs are strings.
Content uses ProtoJSON, including decimal strings for nested 64-bit fields.
When replies have been counted, `Wire2HistoryMessage.replyCount` contains the merged count. Use `message.replyCount ?? 0` as the display value.
Covered queries read the local cache. Missing coverage is fetched through the same authenticated session.

`searchWire2Messages` searches visible text and attachment captions in one
authenticated PLAIN private conversation or basic group. The gateway examines a
bounded range of the timeline per request. `nextBefore` can be set even when
the returned range has zero matches. Pass it back unchanged for the next page.

```typescript
const matches = await messaging.searchWire2Messages(dm, "项目进度", undefined, 25);
if (matches.nextBefore) {
  const more = await messaging.searchWire2Messages(dm, "项目进度", matches.nextBefore, 25);
  console.log(more.messages.length);
}
const selected = matches.messages[0];
if (selected) {
  const context = await messaging.getHistory(dm, { around: selected.convSeq, limit: 50 });
  console.log(context.messages.length);
}
```

Queries accept 1–64 Unicode characters after trimming. Searches are
case-insensitive literal substrings and require an online Wire2 instance.

`queueWire2Forward` accepts a committed PLAIN message reference, its destination,
and privacy options. The gateway reads the source under the caller's current
authorization. Submission means the forward is persisted in the device outbox.
Use `getWire2OutboxStatus` to distinguish queued, confirmed, and rejected sends.

```typescript
const source = latest.messages[0];
if (source) {
  await messaging.queueWire2Forward(destination, clientMessageId, {
    conversation: source.ref.conversation,
    authorId: source.ref.authorUserId,
    randomId: source.ref.randomId,
    sequence: source.convSeq,
    dropAuthor: true,
    dropCaption: false,
  });
}
```

For confirmed forwards, `getHistory` includes `forwardOrigin` when the SDK
supports the server's delivery annotation.

After displaying a message, call `markRead` with its decimal conversation position on the same online instance.

```typescript
const displayed = latest.messages[0];
if (displayed) {
  const receipt = await messaging.markRead(dm, displayed.convSeq);
  console.log(receipt.pts, receipt.ptsCount);
}
```

The receipt preserves the account PTS as a string. A repeated position returns `ptsCount: 0` when it has already been committed, and a disconnected instance rejects with `kind: "NotConnected"`.

For online typing, call `setWire2Typing(dm, true)` while composing and
`setWire2Typing(dm, false)` when composing ends. The conversation must include
the account confirmed on this instance. Typing uses an ephemeral RPC and does
not advance account positions or enter the outbox.

```typescript
messaging.set_update_listener(event => {
  if (event.kind !== "user_typing") return;
  const update = JSON.parse(event.payloadJson);
  if (update.peer_type === 1 && typeof update.is_typing === "boolean") {
    showPrivateTyping(update.actor_user_id, update.is_typing);
  }
});
await messaging.setWire2Typing(dm, true);
```

The live event includes exact decimal `actor_user_id` and `peer_id_string`.
A view should expire the indicator if no new event arrives.

After first sync, covered queries can still resolve when the current runtime temporarily loses its connection. An offline query that needs a missing page rejects with `kind: "NotConnected"`. An explicit `disconnect()` closes that runtime's cache access. A fresh connection must authenticate before it can use the corresponding history scope.

Configure a `MessagingClient` before calling its local dialog methods. Each method uses that client's configured cache. Once the Wire2 snapshot commits, a temporary connection loss still allows reads of the saved dialogs.

Local dialogs return positions such as `top_message` and `read_outbox_max` as BigInt. Use `dialog.top_message.toString()` to pass a displayed message position to `markRead`. Page offsets are numbers and `next_offset` can be passed directly into `get_local_dialogs_page`.

On a Wire2 connection, an existing private dialog can be pinned for the current
account. Render the confirmed `is_pinned` and `pinned_order` from the local
dialog page after the SDK applies the account state update.

```typescript
await messaging.setWire2DialogPinned(dm, true);
```

Set or clear a manual unread mark on an existing PLAIN private dialog or basic
group with `setWire2DialogUnread`. The mark belongs to the authenticated account.
Render `is_unread_mark` after the SDK projects the confirmed change. Visible
message counts and read positions follow their own updates.

```typescript
await messaging.setWire2DialogUnread(dm, true);
await messaging.setWire2DialogUnread(dm, false);
```

For a `dialog_updated` event, read `JSON.parse(event.payloadJson).positions` to get the decimal strings for `top_message`, `read_inbox_max`, and `read_outbox_max`.

```typescript
const page = await messaging.get_local_dialogs_page(0, 20, 0);
const first = page.dialogs.at(0);
```

The local methods return `NotReady` before runtime configuration or after an explicit `disconnect()`.

#### `StorageManager`

IndexedDB-based persistent storage.

```typescript
class StorageManager {
  constructor(db_name: string);
  initialize(): Promise<string>;
  store(store_name: string, key: string, value: any): Promise<string>;
  retrieve(store_name: string, key: string): Promise<any>;
  delete(store_name: string, key: string): Promise<string>;
  clear_store(store_name: string): Promise<string>;
  get_storage_stats(): Promise<any>;
}
```

### Utility Functions

```typescript
// Version and build info
function sdk_version(): string;
function build_info(): any;

// Environment detection
function is_web_worker(): boolean;
function is_node_js(): boolean;
function is_indexeddb_supported(): boolean;
function is_web_workers_supported(): boolean;

// Utilities
function generate_uuid(): string;
function format_file_size(size: number): string;
function current_timestamp(): number;
```

## Bundle Targets

The package provides multiple build targets for different environments:

| Target | Use Case | Import Path |
|--------|----------|-------------|
| `web` | Modern browsers with ES modules | `@mp/sdk-wasm/web` |
| `nodejs` | Node.js applications | `@mp/sdk-wasm/nodejs` |
| `bundler` | Webpack, Rollup, Vite, etc. | `@mp/sdk-wasm/bundler` |
| `no-modules` | Script tag usage | `@mp/sdk-wasm/no-modules` |

## Bundler Configuration

### Webpack

```javascript
module.exports = {
  experiments: {
    asyncWebAssembly: true,
    topLevelAwait: true
  },
  resolve: {
    fallback: {
      "fs": false,
      "path": false,
      "crypto": false
    }
  }
};
```

### Vite

```javascript
export default defineConfig({
  optimizeDeps: {
    exclude: ['@mp/sdk-wasm']
  },
  server: {
    headers: {
      'Cross-Origin-Embedder-Policy': 'require-corp',
      'Cross-Origin-Opener-Policy': 'same-origin'
    }
  }
});
```

### Rollup

```javascript
export default {
  plugins: [
    nodeResolve({
      browser: true,
      preferBuiltins: false
    })
  ],
  external: ['fs', 'path', 'crypto']
};
```

## Compatibility examples

### File Upload with Progress

```typescript
import init, { SdkClient, SdkConfig } from './pkg-legacy-web/mp_sdk_wasm.js';

await init();

const client = new SdkClient(new SdkConfig('https://api.example.com'));

await client.initialize();

// Login
const auth = client.get_auth_manager();
await auth.login('username', 'password');

// Upload file
const fileManager = client.get_file_manager();
const fileInput = document.getElementById('file-input') as HTMLInputElement;
const file = fileInput.files[0];

if (file) {
  const arrayBuffer = await file.arrayBuffer();
  const uint8Array = new Uint8Array(arrayBuffer);

  const fileId = await fileManager.upload_large_file(
    uint8Array,
    file.name,
    (current, total) => {
      const progress = (current / total * 100).toFixed(1);
      console.log(`Upload progress: ${progress}%`);

      // Update progress bar
      const progressBar = document.getElementById('progress-bar');
      if (progressBar) {
        progressBar.style.width = `${progress}%`;
      }
    }
  );

  console.log(`File uploaded with ID: ${fileId}`);
}
```

### Real-time Messaging

```typescript
import init, { SdkClient } from './pkg-legacy-web/mp_sdk_wasm.js';

await init();

const client = new SdkClient(config);
await client.initialize();

// Setup messaging
const messaging = client.get_messaging_client();

// Set up message listener
messaging.set_message_listener((message) => {
  console.log(`New message from ${message.sender}: ${message.content}`);

  // Add to chat UI
  const chatContainer = document.getElementById('chat-messages');
  const messageElement = document.createElement('div');
  messageElement.innerHTML = `
    <strong>${message.sender}:</strong> ${message.content}
    <small>${new Date(message.timestamp).toLocaleTimeString()}</small>
  `;
  chatContainer?.appendChild(messageElement);
});

// Set up connection state listener
messaging.set_connection_state_listener((state) => {
  console.log(`Connection state: ${state}`);

  const statusElement = document.getElementById('connection-status');
  if (statusElement) {
    statusElement.textContent = state;
    statusElement.className = `status-${state.toLowerCase()}`;
  }
});

// Connect and send message
await messaging.connect();
await messaging.send_message('Hello, world!', 'recipient-id');
```

### Storage Operations

```typescript
import init, { StorageManager, BatchOperations } from './pkg-legacy-web/mp_sdk_wasm.js';

await init();

const storage = new StorageManager('my-app-db');
await storage.initialize();

// Store data
await storage.store('user-preferences', 'theme', { mode: 'dark', color: 'blue' });
await storage.store('user-preferences', 'language', 'en-US');

// Retrieve data
const theme = await storage.retrieve('user-preferences', 'theme');
console.log('User theme:', theme);

// Batch operations
const batch = new BatchOperations(storage);
await batch.batch_store('cache', {
  'key1': 'value1',
  'key2': 'value2',
  'key3': 'value3'
});

const values = await batch.batch_retrieve('cache', ['key1', 'key2']);
console.log('Batch retrieved:', values);

// Storage statistics
const stats = await storage.get_storage_stats();
console.log('Storage usage:', stats);
```

## Performance Considerations

- **Bundle Size**: The default host checks the combined gzip size of the WASM binary and its JavaScript loader.
- **Memory Usage**: The SDK uses efficient memory management with automatic cleanup
- **Caching**: File operations use intelligent caching to reduce network requests
- **Chunking**: Large files are automatically chunked for better performance
- **Compression**: All network requests use compression when available

## Runtime requirements

Platform host APIs run in a browser with WASM and IndexedDB. IM also uses WebSocket, and the host provides its device signer. The Node.js build provides a CommonJS loader for integrations that supply the required browser APIs.

## Contributing

1. Fork the repository
2. Create a feature branch
3. Make your changes
4. Add tests
5. Run `npm test`
6. Submit a pull request

## License

MIT License - see [LICENSE](LICENSE) file for details.

## Support

- 📖 [Documentation](https://docs.owl.example.com)
- 🐛 [Issue Tracker](https://github.co/mp/sdk/issues)
- 💬 [Discussions](https://github.co/mp/sdk/discussions)
- 📧 [Email Support](mailto:support@owl.example.com)

`await messaging.getConfirmedImScope()` reads only that `MessagingClient` instance's
server-confirmed envelope scope: `{ appId: string, userId: string, deviceRef: string }`.
It returns `null` before connection and after explicit disconnect. Keep these decimal
identity strings intact; do not convert them to JavaScript Number. A different client
instance cannot inherit the connected instance's identity. Use this public method for
application state; the global runtime debug snapshot is intended for smoke harnesses.

`await messaging.searchImUsers(query, limit)` searches public usernames or display names
inside this client's authenticated IM application (3..64 characters, limit 1..20).
`await messaging.getImUserProfile(userId)` verifies one decimal i64 identity and returns
`{ userId: string, username: string | null, displayName: string }`. These scoped APIs
never inherit another client's runtime and omit email, phone and credential fields.
The profile also includes `presence` when the gateway confirms a state. An online observation
has `{ state: 'online', expiresAt: number }` with an epoch-millisecond expiry. An offline
observation has `{ state: 'offline' }`. An omitted value leaves the current status unknown.
They reject unconfigured/disconnected instances with `NotReady`. The independent Web
client assigns random 16-character alphanumeric usernames in the database; see
`web/apps/im/docs/user-discovery-api.md` for migrations and a complete example.

### 登记中继通话设备

启用 `p2p` 的绑定源码提供 `registerWire2RelayCallEndpoint` 和 `listWire2CallDevices`。使用当前实例的 Auth 设备会话、Noise 私钥及注册时的设备签名回调。登记有效期为 60 秒，`expiresAt` 以 Unix 毫秒的十进制字符串返回。需要继续接受通话时可重新登记。离开通话工作区时撤销最后一次登记。

```typescript
const endpoint = await messaging.registerWire2RelayCallEndpoint?.(
  authOrigin, deviceSession, appAccessToken, noisePrivateKey, signDeviceProof,
);
if (endpoint) {
  try {
    const devices = await messaging.listWire2CallDevices?.(peerAccountId) ?? [];
    await runCallSession(devices);
  } finally {
    try { await endpoint.unregister(); }
    finally { endpoint.free(); }
  }
}
```

### 订阅在线 P2P 通话事件

在启用 `p2p` 的 SDK 源码中，`subscribeWire2P2pCalls()` 订阅当前实例后续的通话信令和终态。完成账户同步基线后网关可在线投递。信令的设备坐标和时间使用十进制字符串，密文以 `Uint8Array` 交给加密组件。退出通话工作区时关闭订阅，通话终态仍可从邮箱批次补收。

```typescript
const events = await messaging.subscribeWire2P2pCalls?.();
if (events) {
  try {
    const event = await events.recv();
    await handleCallEvent(event);
  } finally {
    events.close();
    events.free();
  }
}
```

### 读取离线 P2P 邮箱

在启用 `p2p` 的生成包中，`pullWire2P2pMailbox(limit)` 从当前 `MessagingClient` 的 Wire2 身份取得应用、账号和设备。`limit` 为 1–500。批次内的设备和时间字段使用十进制字符串，`encryptedPayload` 为 `Uint8Array`。只有应用确认已持久处理的条目才可按 ID 确认。未确认的条目由服务端重投，重试时回执可把已确认条目标为 `missingItemIds`。

通话条目可用 `batch.readCallEvent(itemId)` 解析。事件格式与在线订阅一致，普通邮箱条目返回 `null`。新邀约的信令包含发起方完整账号和设备坐标，可用于创建应答句柄。原连接退役后需要重新拉取邮箱。

```ts
const batch = await messaging.pullWire2P2pMailbox?.(20);
if (batch) {
  try {
    const processed: string[] = [];
    for (const item of batch.items) {
      if (await applicationMailbox.processAndPersist(item)) processed.push(item.itemId);
    }
    await batch.acknowledge(processed);
  } finally {
    batch.free();
  }
}
```

`applicationMailbox.processAndPersist` 由宿主实现，需识别并持久处理信令。调用方只有在接受相应条目后才确认。将消息交给媒体协商仍需要生产设备加密实现。现有冻结生成包尚不提供该方法。

### 提交通话信令

`openWire2P2pCall(callId, peerAccountId, peerDeviceId)` 在原实例的认证连接上绑定一个同应用设备。将设备加密组件生成的字节交给 `invite`、`answer` 和 `sendIce`。邀约和 ICE 返回 `relay` 或 `mailbox`，对应网关的投递回执。`reject` 用于拒接，`hangup` 用于挂断。释放句柄前由宿主决定是否提交终态。

```typescript
const call = await messaging.openWire2P2pCall?.(callId, peerAccountId, peerDeviceId);
if (call) {
  try {
    await call.invite(encryptedOffer);
    await runCallSession(call);
  } finally {
    call.free();
  }
}
```

### 发布和读取通话设备公钥

启用 `p2p` 的绑定源码提供 `publishWire2CallDeviceKey` 和 `getWire2CallDeviceKey`。发布需要 Auth 设备证明签名器及已绑定的 Wire2 会话。查询只返回指定设备的当前或精确版本，缺失、到期或撤销时可返回 `null`。公钥与签名使用 `Uint8Array`，账号、设备、版本及 Unix 秒使用完整十进制字符串。

```ts
const receipt = await client.publishWire2CallDeviceKey?.(
  location.origin, deviceSession, appAccessToken, noisePrivateKey,
  signedLocalCallKey, signDeviceProof,
);
const peerKey = await client.getWire2CallDeviceKey?.(peerAccountId, peerDeviceId, mailboxKeyRevision);
```

### 回复已提交的消息

同时接入不同版本的浏览器包时，请先检查 `MessagingClient` 实例是否导出所需的回复、编辑、撤回、回应或建群方法。缺少对应导出时，界面应禁用该操作。以下示例的能力检查用于避免已分配操作 ID 却没有实际提交请求。

`queueWire2TextReply(conversation, clientMessageId, targetSequence, text)` 将私聊或普通群的回复放入当前账号发件箱。`targetSequence` 保留 `getHistory()` 返回的完整会话序号。网关检查目标在发送者当前可见的历史区间内，解析原作者和消息键。使用原 UUIDv7 重试同一回复，并通过 `getWire2OutboxStatus()` 核对提交。回读历史时，`replyTo` 包含原消息的会话、作者和随机标识。

服务端对回复返回 403 或 404 时，该条回复以 `rejected` 和对应错误码结束，发件箱继续发送后续消息。连接中断期间仍保留原请求，等连接恢复后再确认。

```ts
import { v7 as uuidv7 } from "uuid";

if (!messaging.queueWire2TextReply) throw new Error("当前 SDK 不支持回复");
const operation = uuidv7();
await messaging.queueWire2TextReply("chat:9007199254740993", operation,
  "9007199254741017", "收到群内消息");
const status = await messaging.getWire2OutboxStatus(operation);
```

### 编辑已提交的文本

`MessagingClient.queueWire2TextEdit(conversation, clientMessageId, target, text)` 将编辑写入已确认账号的发件箱。目标的三个字段和会话标识用十进制字符串保留完整精度。返回值代表本地持久化，服务端结果由 `getWire2OutboxStatus(clientMessageId)` 读取。收到确认后，使用 `getHistory` 读取原消息，比较 `editRevision` 和 `editAsOf` 与回执位置。

```ts
import { v7 as uuidv7 } from "uuid";

if (!messaging.queueWire2TextEdit) throw new Error("当前 SDK 不支持编辑");
const clientMessageId = uuidv7();
const target = {
  authorId: "9007199254740993",
  randomId: "-9007199254740995",
  sequence: "9007199254741010",
};
await messaging.queueWire2TextEdit("dm:9007199254740993:9007199254740994",
  clientMessageId, target, "校正后的文本");
const receipt = await messaging.getWire2OutboxStatus(clientMessageId);
```

### 撤回已提交的消息

`MessagingClient.queueWire2Retract(conversation, clientMessageId, target)` 使用同一持久队列。复用上例的完整目标，为撤回创建独立 UUIDv7。返回表示已入队，随后通过 `getWire2OutboxStatus` 确认服务端结果，并从 `getHistory` 读取 `retracted: true` 的原消息位置。

```ts
if (!messaging.queueWire2Retract) throw new Error("当前 SDK 不支持撤回");
const withdrawalId = uuidv7();
await messaging.queueWire2Retract("dm:9007199254740993:9007199254740994",
  withdrawalId, target);
const withdrawalReceipt = await messaging.getWire2OutboxStatus(withdrawalId);
```

### 添加或移除消息回应

`MessagingClient.queueWire2Reaction(conversation, clientMessageId, target, emoji, remove)` 支持当前可见的私聊和普通群消息。选项为 👍、❤️、😂、😮、😢、🔥、🎉。相同操作的本地结果不确定时复用 UUIDv7。`getWire2OutboxStatus` 返回服务端回执，`getHistory` 的 `reactionAsOf` 覆盖该回执位置后，以返回的计数和 `mine` 渲染。最后一个回应移除后，历史返回空 `reactions` 和递增的 `reactionAsOf`。

```ts
if (!messaging.queueWire2Reaction) throw new Error("当前 SDK 不支持回应");
const reactionId = uuidv7();
await messaging.queueWire2Reaction("dm:9007199254740993:9007199254740994",
  reactionId, target, "👍", false);
const reactionReceipt = await messaging.getWire2OutboxStatus(reactionId);
// Remove with a new UUIDv7 and true as the last argument.
```

### 创建普通群

`MessagingClient.createWire2BasicGroup(operationId, title, memberIds)` 通过当前实例的已认证 Wire2 连接创建普通群。`memberIds` 使用十进制字符串。提交前保存操作 UUID、名称和初始成员，结果不明确时重用这三个值。已创建结果的 `groupId` 是十进制字符串。打开群之前用 `getCurrentBasicGroup` 确认当前资格。

```ts
if (!messaging.createWire2BasicGroup || !messaging.getCurrentBasicGroup) {
  throw new Error("当前 SDK 不支持创建和读取普通群");
}
const operationId = uuidv7();
const title = "项目讨论";
const members = ["9007199254740994", "9007199254740995"];
const result = await messaging.createWire2BasicGroup(operationId, title, members);
if (result.state === "created") {
  const group = await messaging.getCurrentBasicGroup(result.groupId);
  // Use the verified group to open its current history.
}
```

### 查看和管理普通群成员

`getWire2BasicGroupRoster(groupId)` 返回当前账号可读的群信息、名单角色、邀请及移除权限和完整成员版本。`changeWire2BasicGroupMembership(operationId, groupId, userId, action)` 支持 `invite`、`remove`、`promote` 和 `demote`。群 ID、用户 ID 和成员版本均使用十进制字符串。提交结果不明确时用原操作 ID、群和目标重试。收到已完成回执后重新读取群成员版本。

```ts
const groupId = "9007199254740993";
const roster = await messaging.getWire2BasicGroupRoster(groupId);
if (roster.canInvite && messaging.changeWire2BasicGroupMembership) {
  const operationId = uuidv7();
  const userId = "9007199254740994";
  // Persist operationId, groupId, userId and the action before the request.
  const outcome = await messaging.changeWire2BasicGroupMembership(operationId, groupId, userId, "invite");
  if (outcome.state === "completed") {
    const latest = await messaging.getWire2BasicGroupRoster(groupId);
    if (BigInt(latest.memberRevision) >= BigInt(outcome.memberRevision)) {
      // Display the latest authorized roster.
    }
  }
}
```
