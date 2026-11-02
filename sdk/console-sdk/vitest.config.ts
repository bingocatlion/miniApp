import { defineConfig } from 'vitest/config';

/** Vitest config for @mp/console-sdk: Node environment, unit and fixture suites. */
export default defineConfig({
  test: {
    environment: 'node',
    include: ['tests/**/*.test.ts'],
    restoreMocks: true,
  },
});
