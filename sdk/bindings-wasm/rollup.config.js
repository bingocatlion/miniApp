/**
 * Rollup configuration for Owl SDK WASM bindings
 * Provides ES module and UMD builds with WASM support
 */

import { nodeResolve } from '@rollup/plugin-node-resolve';
import { terser } from 'rollup-plugin-terser';
import copy from 'rollup-plugin-copy';

const production = !process.env.ROLLUP_WATCH;

export default [
  // ES Module build
  {
    input: 'pkg/mp_sdk_wasm.js',
    output: {
      file: 'dist/mp-sdk.esm.js',
      format: 'es',
      sourcemap: true
    },
    plugins: [
      nodeResolve({
        browser: true,
        preferBuiltins: false
      }),
      copy({
        targets: [
          { src: 'pkg/mp_sdk_wasm_bg.wasm', dest: 'dist' },
          { src: 'types/index.d.ts', dest: 'dist', rename: 'mp-sdk.d.ts' }
        ]
      }),
      production && terser({
        compress: {
          drop_console: true,
          drop_debugger: true
        }
      })
    ].filter(Boolean),
    external: ['fs', 'path', 'crypto']
  },
  
  // UMD build for browsers
  {
    input: 'pkg/mp_sdk_wasm.js',
    output: {
      file: 'dist/mp-sdk.umd.js',
      format: 'umd',
      name: 'MpSdk',
      sourcemap: true,
      globals: {
        'fs': 'fs',
        'path': 'path',
        'crypto': 'crypto'
      }
    },
    plugins: [
      nodeResolve({
        browser: true,
        preferBuiltins: false
      }),
      production && terser({
        compress: {
          drop_console: true,
          drop_debugger: true
        }
      })
    ].filter(Boolean),
    external: ['fs', 'path', 'crypto']
  },

  // CommonJS build for Node.js
  {
    input: 'pkg-nodejs/mp_sdk_wasm.js',
    output: {
      file: 'dist/mp-sdk.cjs.js',
      format: 'cjs',
      sourcemap: true,
      exports: 'auto'
    },
    plugins: [
      nodeResolve({
        preferBuiltins: true
      }),
      copy({
        targets: [
          { src: 'pkg-nodejs/mp_sdk_wasm_bg.wasm', dest: 'dist', rename: 'mp-sdk-nodejs.wasm' }
        ]
      }),
      production && terser()
    ].filter(Boolean),
    external: ['fs', 'path', 'crypto', 'util']
  }
];