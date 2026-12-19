import type { Surface } from './fallback/descriptor.js';

/** Browser transport exports emitted with wasm-bindgen for one console surface. */
interface Glue {
  initSync(options: { module: WebAssembly.Module }): unknown;
  ManagementClient: new (baseUrl: string, locale?: string) => WasmManagementClient;
}

/** An isolated Rust client using the shared compiled module for its surface. */
export interface WasmManagementClient {
  free(): void;
  exchangeBrowser(id: string, args: readonly string[], init: RequestInit, query?: string): Promise<Response>;
}

interface ConsoleModule {
  module: WebAssembly.Module;
  Client: Glue['ManagementClient'];
}

const modules = new Map<string, Promise<ConsoleModule>>();

/** Loads one build with stateless asset requests and caches concurrent compilations. */
export function loadConsoleModule(surface: Surface, assetBase?: string, wasmUrl?: string): Promise<ConsoleModule> {
  const directory = assetBase ? new URL(assetBase, globalThis.location?.href) : new URL('../wasm/', import.meta.url);
  const glue = new URL(`mp_console_${surface}.js`, directory);
  const binary = new URL(wasmUrl ?? `mp_console_${surface}_bg.wasm`, directory);
  // Each wasm-bindgen module has a single initialized instance. Distinct binary overrides need distinct glue instances.
  if (wasmUrl !== undefined) glue.hash = encodeURIComponent(binary.href);
  const key = glue.href;
  const cached = modules.get(key);
  if (cached) return cached;
  const pending = initialize(glue, binary);
  modules.set(key, pending);
  void pending.catch(() => { modules.delete(key); });
  return pending;
}

/** Compiles the binary without depending on the server's WASM MIME configuration. */
async function initialize(glueUrl: URL, binary: URL): Promise<ConsoleModule> {
  const response = await fetch(binary, { credentials: 'omit', signal: AbortSignal.timeout(30_000) });
  if (!response.ok) throw new Error(`WASM asset request failed (${response.status})`);
  const href = glueUrl.href;
  const [module, glue] = await Promise.all([
    WebAssembly.compile(await response.arrayBuffer()),
    import(/* @vite-ignore */ href) as Promise<Glue>,
  ]);
  glue.initSync({ module });
  if (typeof glue.ManagementClient.prototype.exchangeBrowser !== 'function') throw new Error('Incompatible console WASM artifact');
  return { module, Client: glue.ManagementClient };
}
