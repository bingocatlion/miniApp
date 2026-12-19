import { createDev } from './generated/dev.js';
import { initSurface } from './instance.js';
import type { ConsoleSdkOptions } from './instance.js';

/** Initializes the developer management SDK. */
export function initConsoleSdk(options: Omit<ConsoleSdkOptions, 'surface' | 'tenantId'>) {
  return initSurface({ ...options, surface: 'dev' }, createDev);
}
