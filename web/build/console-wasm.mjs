import { readFileSync } from 'node:fs';

/** Serves and bundles the selected console's optional wasm-bindgen build as native ESM assets. */
export function consoleWasmPlugin(surface) {
  const stem = `mp_console_${surface}`;
  const assets = new Map([
    [`console-wasm/${stem}.js`, ['text/javascript', new URL(`../../sdk/console-sdk/wasm/${stem}.js`, import.meta.url)]],
    [`console-wasm/${stem}_bg.wasm`, ['application/wasm', new URL(`../../sdk/console-sdk/wasm/${stem}_bg.wasm`, import.meta.url)]]
  ]);
  return {
    name: 'console-wasm-assets',
    configureServer(server) {
      const base = server.config.base;
      server.middlewares.use((req, res, next) => {
        const path = req.url?.split('?')[0];
        const asset = path?.startsWith(base) && assets.get(path.slice(base.length));
        if (!asset) return next();
        const [type, source] = asset;
        const content = optionalFile(source);
        if (!content) return res.writeHead(404).end();
        res.writeHead(200, { 'Content-Type': type }).end(content);
      });
    },
    generateBundle() {
      const output = Array.from(assets, ([fileName, [, path]]) => ({ fileName, source: optionalFile(path) }));
      if (output.some(asset => !asset.source)) return;
      for (const asset of output) this.emitFile({ type: 'asset', ...asset });
    }
  };
}

/** Treats a TS-only build as an intentional absence of the optional assets. */
function optionalFile(path) {
  try {
    return readFileSync(path);
  } catch (error) {
    if (error?.code !== 'ENOENT') throw error;
    return undefined;
  }
}
