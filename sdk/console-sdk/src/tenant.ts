import { createTenant } from './generated/tenant.js';
import { initSurface } from './instance.js';
import type { ConsoleSdkOptions } from './instance.js';

/** Initializes the tenant management SDK. */
export function initConsoleSdk(options: Omit<ConsoleSdkOptions, 'surface' | 'tenantId'>) {
  return initSurface({ ...options, surface: 'tenant' }, createTenant);
}
