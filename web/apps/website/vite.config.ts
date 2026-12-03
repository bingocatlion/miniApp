import process from 'node:process';
import vue from '@vitejs/plugin-vue';
import { defineConfig, loadEnv } from 'vite-plus';

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, process.cwd());
  const upstream = loadEnv(mode, process.cwd(), 'MP_PUBLIC_API_').MP_PUBLIC_API_UPSTREAM || 'http://127.0.0.1:8080';
  const proxy = { '/api/v1/public': { target: upstream, changeOrigin: true } };

  return {
    base: env.VITE_BASE_URL || '/',
    plugins: [vue()],
    server: { host: '127.0.0.1', port: 9530, proxy },
    preview: { host: '127.0.0.1', port: 9728, proxy }
  };
});
