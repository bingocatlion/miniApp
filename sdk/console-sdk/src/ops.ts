import { createOps } from './generated/ops.js';
import { initSurface } from './instance.js';
import type { ConsoleSdkOptions } from './instance.js';

/** Initializes the operations management SDK. */
export function initConsoleSdk(options: Omit<ConsoleSdkOptions, 'surface'>) {
  return initSurface({ ...options, surface: 'ops' }, createOps);
}
