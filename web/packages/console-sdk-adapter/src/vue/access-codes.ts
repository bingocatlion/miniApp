import { useAccessCodes as useSdkAccessCodes } from '@mp/console-sdk/vue';
import type { ConsoleAccessOptions as SdkAccessOptions } from '@mp/console-sdk/vue';
import catalog from '../../../../../docs/product/permissions.json';

export { consoleAccessKey } from '@mp/console-sdk/vue';
export type { AccessCodeInput } from '@mp/console-sdk/vue';
export type ConsoleAccessOptions = Omit<SdkAccessOptions, 'roleHints'>;

const methods: Readonly<Record<string, { roles?: readonly string[] }>> = catalog.methods;
const roleSets: Readonly<Record<string, readonly string[]>> = catalog.roleSets;

/** Expands catalog role groups, optionally keeping only their baseline for a denial hint. */
function rolesForPermission(code: string, baselineOnly: boolean): string[] {
  const roles = (Object.hasOwn(methods, code) ? methods[code]?.roles : undefined) ?? [];
  const expanded = roles.flatMap(role => {
    if (!role.startsWith('@')) return [role];
    const name = role.slice(1);
    const members = Object.hasOwn(roleSets, name) ? roleSets[name] : undefined;
    if (!members) return [];
    return baselineOnly && name.endsWith('Plus') ? members.slice(-1) : members;
  });
  return [...new Set(expanded)];
}

/** Checks whether any of the supplied roles is eligible for the catalog method. */
export function allowsPermissionRole(code: string, roles: readonly string[]): boolean {
  return rolesForPermission(code, false).some(role => roles.includes(role));
}

/** Provides permission catalog role hints to the shared SDK composable. */
export function useAccessCodes(options: ConsoleAccessOptions) {
  return useSdkAccessCodes({ ...options, roleHints: code => rolesForPermission(code, true) });
}
