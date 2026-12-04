import process from 'node:process';
import { fileURLToPath } from 'node:url';
import { defineConfig, loadEnv } from 'vite-plus';
import { fmt, lint } from '@soybeanjs/oxc-config';
import { contractVersionPlugin } from '../../build/contract-version.mjs';
import { consoleWasmPlugin } from '../../build/console-wasm.mjs';
import { createViteProxy, getBuildTime } from './build/config';
import { setupVitePlugins } from './build/plugins';
import { getMenuIcons } from './build/plugins/router';

export default defineConfig(configEnv => {
  const viteEnv = loadEnv(configEnv.mode, process.cwd()) as unknown as Env.ImportMeta;
  if (configEnv.command === 'build' && configEnv.mode !== 'test' && viteEnv.VITE_MP_UI_GATES !== 'Y') {
    throw new Error('Production console builds require VITE_MP_UI_GATES=Y.');
  }

  const buildTime = getBuildTime();

  const enableProxy = configEnv.command === 'serve' && !configEnv.isPreview;

  return {
    base: viteEnv.VITE_BASE_URL,
    staged: {
      '*': 'vp check --fix'
    },
    lint: {
      ...lint,
      jsPlugins: [...(lint.jsPlugins ?? []), fileURLToPath(new URL('../../lint/mp.mjs', import.meta.url))],
      rules: { ...lint.rules, 'mp/no-literal-perm-code': 'error' }
    },
    fmt: {
      ...fmt,
      ignorePatterns: [
        'CHANGELOG.md',
        'src/typings/components.d.ts',
        'src/typings/elegant-router.d.ts',
        'src/router/elegant'
      ]
    },
    resolve: {
      dedupe: ['vue'],
      tsconfigPaths: true
    },
    css: {
      preprocessorOptions: {
        scss: {
          api: 'modern-compiler',
          additionalData: `@use "@/styles/scss/global.scss" as *;`
        }
      }
    },
    plugins: [
      ...setupVitePlugins(viteEnv, buildTime),
      contractVersionPlugin(configEnv.command === 'build' && configEnv.mode !== 'test'),
      consoleWasmPlugin('tenant')
    ],
    define: {
      BUILD_TIME: JSON.stringify(buildTime),
      MENU_ICONS: JSON.stringify(getMenuIcons())
    },
    server: {
      host: '127.0.0.1',
      port: 9528,
      open: false,
      proxy: createViteProxy(viteEnv, enableProxy)
    },
    preview: {
      port: 9726
    },
    build: {
      reportCompressedSize: false,
      sourcemap: viteEnv.VITE_SOURCE_MAP === 'Y',
      commonjsOptions: {
        ignoreTryCatch: false
      }
    }
  };
});
