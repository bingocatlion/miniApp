import type { Plugin } from 'vite-plus';

/** Serves and packages only the WASM pair used by this surface. */
export function consoleWasmPlugin(surface: 'dev' | 'tenant' | 'ops'): Plugin;
