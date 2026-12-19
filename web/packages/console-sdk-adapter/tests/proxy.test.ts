import { expect, it } from 'vitest';
import { rewriteConsoleProxyPath } from '../src/proxy';

it('sends each SDK request through a proxy target that already includes the surface prefix', () => {
  const target = 'http://127.0.0.1:8080/api/v1/tenant';
  const prefix = '/proxy-default';
  expect(rewriteConsoleProxyPath(`${prefix}/api/v1/tenant/auth/logout`, prefix, target)).toBe('/auth/logout');
  expect(rewriteConsoleProxyPath(`${prefix}/auth/login`, prefix, target)).toBe('/auth/login');
  expect(rewriteConsoleProxyPath(`${prefix}/api/v1/tenant/auth/logout`, prefix, 'http://127.0.0.1:8080')).toBe('/api/v1/tenant/auth/logout');
});
