import type { App } from 'vue';
import { consoleAccessKey, createAuthDirective } from '@mp/console-sdk-adapter/vue';
import { useAccessCodes } from '@/hooks/business/access-codes';

/** Connects the directive and permission-aware controls to this console. */
export function setupPermissions(app: App) {
  const access = app.runWithContext(() => useAccessCodes());
  app.provide(consoleAccessKey, access);
  app.directive('auth', createAuthDirective(access.hasAuth));
}
