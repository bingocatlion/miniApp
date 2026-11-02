/**
 * Vite configuration for Owl SDK WASM bindings
 * Provides modern bundling with WASM support and TypeScript integration
 */

import { defineConfig } from 'vite';
import { resolve } from 'path';

export default defineConfig({
  build: {
    lib: {
      entry: resolve(__dirname, 'pkg/mp_sdk_wasm.js'),
      name: 'MpSdk',
      fileName: (format) => `mp-sdk.${format}.js`,
      formats: ['es', 'umd', 'cjs']
    },
    rollupOptions: {
      external: ['fs', 'path', 'crypto'],
      output: {
        globals: {
          'fs': 'fs',
          'path': 'path',
          'crypto': 'crypto'
        }
      }
    },
    target: 'es2020',
    minify: 'terser',
    sourcemap: true,
    assetsDir: 'assets'
  },
  resolve: {
    alias: {
      '@': resolve(__dirname, 'src')
    }
  },
  optimizeDeps: {
    exclude: ['@mp/sdk-wasm']
  },
  server: {
    fs: {
      allow: ['..']
    },
    headers: {
      'Cross-Origin-Embedder-Policy': 'require-corp',
      'Cross-Origin-Opener-Policy': 'same-origin'
    }
  },
  worker: {
    format: 'es'
  },
  define: {
    __SDK_VERSION__: JSON.stringify(process.env.npm_package_version || '0.1.0')
  }
});