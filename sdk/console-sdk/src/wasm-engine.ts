import { localError, LOCAL_ERROR_CODES } from './errors.js';
import type { HttpClientOptions, NativeExchange } from './fallback/http-client.js';
import type { ConsoleSdkOptions } from './instance.js';
import { loadConsoleModule, type WasmManagementClient } from './loader.js';

type Transport = NonNullable<HttpClientOptions['resolveTransport']>;

/** Selects the browser transport once per SDK while retaining call policy and credential ownership. */
export class ConsoleEngine {
  private pending?: Promise<WasmManagementClient | undefined>;
  private client?: WasmManagementClient;
  private disabled = false;
  private disposed = false;
  private inflight = 0;

  /** Creates a lazy selector without touching the network. */
  constructor(private readonly options: ConsoleSdkOptions, private readonly fallback: (reason: string) => void) {
    if (options.engine === 'ts') {
      this.disabled = true;
      return;
    }
    if (typeof window === 'undefined' || typeof WebAssembly === 'undefined' || options.fetch) {
      if (options.engine === 'wasm') throw this.unavailable();
      this.disabled = true;
      fallback('wasm_build_unavailable');
    }
  }

  /** Reports the currently initialized management engine. */
  get engine(): 'ts' | 'wasm' {
    return this.client ? 'wasm' : 'ts';
  }

  /** Chooses the compiled transport for authenticated catalog calls. */
  resolve: Transport = (method, args) => {
    if (this.disposed || this.disabled || method.id === 'auth.login' ||
        method.id.startsWith('public.') || !this.options.credential.getAccessToken() ||
        this.options.canLoadWasm?.() === false) return undefined;
    if (this.client) return this.bind(this.client, method.id, args);
    this.pending ??= this.initialize();
    return this.pending.then(client => client && !this.disposed ? this.bind(client, method.id, args) : undefined);
  };

  /** Closes the selector, allowing pending exchanges to release their native borrow first. */
  dispose(): void {
    this.disposed = true;
    this.release();
  }

  /** Loads and owns an independent native client over the cached compiled module. */
  private async initialize(): Promise<WasmManagementClient | undefined> {
    const { surface, wasmAssetBase, wasmUrl, baseUrl, locale, engine } = this.options;
    try {
      const { Client } = await loadConsoleModule(surface, wasmAssetBase, wasmUrl);
      if (this.disposed) return undefined;
      this.client = new Client(baseUrl, locale);
      return this.client;
    } catch {
      if (this.disposed) return undefined;
      if (engine === 'wasm') throw this.unavailable();
      this.disabled = true;
      this.fallback('wasm_build_unavailable');
      return undefined;
    }
  }

  /** Binds an operation to its generated native catalog entry. */
  private bind(client: WasmManagementClient, methodId: string, args: readonly string[]): NativeExchange {
    return async (url, init) => {
      if (this.disposed) throw localError(LOCAL_ERROR_CODES.NotInitialized);
      this.inflight += 1;
      try {
        return await client.exchangeBrowser(methodId, args, init, url.search || undefined);
      } finally {
        this.inflight -= 1;
        this.release();
      }
    };
  }

  /** Releases the bindgen client only after its exchanges have returned. */
  private release(): void {
    if (!this.disposed || this.inflight !== 0 || !this.client) return;
    this.client.free();
    delete this.client;
  }

  /** Builds the surface error for an explicitly required WASM engine. */
  private unavailable() {
    return localError(LOCAL_ERROR_CODES.SurfaceDisabled, { engine: 'wasm', reason: 'wasm_build_unavailable' });
  }
}
