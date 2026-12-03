import process from 'node:process';
import vue from '@vitejs/plugin-vue';
import { defineConfig, loadEnv } from 'vite-plus';

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, process.cwd());

  return {
    base: env.VITE_BASE_URL || '/',
    plugins: [vue()],
    server: { host: '127.0.0.1', port: 9530 },
    preview: { host: '127.0.0.1', port: 9728 }
  };
});
