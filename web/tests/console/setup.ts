import { vi } from 'vitest';

// Keep HTTP outside the shell tests. The stores and their state transitions run as shipped.
vi.mock('@/service/api', () => ({
  fetchLogin: vi.fn(),
  fetchMfaEnrollment: vi.fn(),
  fetchVerifyMfa: vi.fn(),
  fetchLogout: vi.fn(),
  fetchGetUserInfo: vi.fn(),
  fetchGetUserRoutes: vi.fn()
}));

vi.mock('@/router', async () => {
  const { createMemoryHistory, createRouter } = await import('vue-router');
  return { router: createRouter({ history: createMemoryHistory(), routes: [] }) };
});
