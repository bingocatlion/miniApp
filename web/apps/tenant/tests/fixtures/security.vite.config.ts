import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite-plus';
import tenantConfig from '../../vite.config';

const home = fileURLToPath(new URL('../../src/views/home/index.vue', import.meta.url));
const probe = fileURLToPath(new URL('./security-probe.vue', import.meta.url));

/** Builds the tenant console with a test view on its dynamically registered home route. */
export default defineConfig(env => {
  if (env.command !== 'build' || env.mode !== 'test') throw new Error('The security fixture requires a test build');
  const config = tenantConfig(env);
  return {
    ...config,
    plugins: [
      {
        name: 'tenant-security-probe',
        enforce: 'pre',
        transform(_source, id) {
          if (id !== home) return;
          return `<script setup>import SecurityProbe from ${JSON.stringify(probe)}</script>\n<template><SecurityProbe /></template>`;
        }
      },
      ...(config.plugins ?? [])
    ]
  };
});
