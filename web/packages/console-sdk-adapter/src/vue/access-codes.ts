import { computed } from 'vue';
import type { InjectionKey } from 'vue';
import catalog from '../../../../../docs/product/permissions.json';

export type AccessCodeInput = string | readonly string[];

interface ConsoleAccessProfile {
  active: boolean;
  buttons: readonly string[];
  roles: readonly string[];
}

export interface ConsoleAccessOptions {
  profile(): ConsoleAccessProfile;
  bypass(): boolean;
  explain(required: readonly string[], current: readonly string[]): string;
}

const methods: Readonly<Record<string, { roles?: readonly string[] }>> = catalog.methods;
const roleSets: Readonly<Record<string, readonly string[]>> = catalog.roleSets;

/** Expands role groups, showing the baseline role of a group named “Plus”. */
function requiredRoles(code: string): string[] {
  const roles = (Object.hasOwn(methods, code) ? methods[code]?.roles : undefined) ?? [];
  const expanded = roles.flatMap(role => {
    if (!role.startsWith('@')) return [role];
    const name = role.slice(1);
    const members = Object.hasOwn(roleSets, name) ? roleSets[name] : undefined;
    if (!members) return [];
    return name.endsWith('Plus') ? members.slice(-1) : members;
  });
  return [...new Set(expanded)];
}

/** Derives reactive button grants from the current console profile. */
export function useAccessCodes({ profile, bypass, explain }: ConsoleAccessOptions) {
  const accessCodes = computed<ReadonlySet<string>>(() => {
    const { active, buttons } = profile();
    return new Set(active ? buttons : []);
  });

  /** Arrays allow an action when any of its grants is present. */
  function hasAuth(codes: AccessCodeInput): boolean {
    if (bypass()) return true;
    const granted = accessCodes.value;
    return typeof codes === 'string' ? granted.has(codes) : codes.some(code => granted.has(code));
  }

  /** Uses catalog roles only to explain a denied action. */
  function gateReason(code: string): string | undefined {
    if (hasAuth(code)) return undefined;
    const { active, roles } = profile();
    return explain(requiredRoles(code), active ? roles : []);
  }

  return { accessCodes, hasAuth, gateReason };
}

export const consoleAccessKey: InjectionKey<ReturnType<typeof useAccessCodes>> = Symbol('consoleAccess');
