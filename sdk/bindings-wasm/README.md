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

After displaying a message, call `markRead` with its decimal conversation position on the same online instance.

```typescript
const displayed = latest.messages[0];
if (displayed) {
  const receipt = await messaging.markRead(dm, displayed.convSeq);
  console.log(receipt.pts, receipt.ptsCount);
}
```

The receipt preserves the account PTS as a string. A repeated position returns `ptsCount: 0` when it has already been committed, and a disconnected instance rejects with `kind: "NotConnected"`.

After first sync, covered queries can still resolve when the current runtime temporarily loses its connection. An offline query that needs a missing page rejects with `kind: "NotConnected"`. An explicit `disconnect()` closes that runtime's cache access. A fresh connection must authenticate before it can use the corresponding history scope.

Configure a `MessagingClient` before calling its local dialog methods. Each method uses that client's configured cache. Once the Wire2 snapshot commits, a temporary connection loss still allows reads of the saved dialogs.

Local dialogs return positions such as `top_message` and `read_outbox_max` as BigInt. Use `dialog.top_message.toString()` to pass a displayed message position to `markRead`. Page offsets are numbers and `next_offset` can be passed directly into `get_local_dialogs_page`.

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
