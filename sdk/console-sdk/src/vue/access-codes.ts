import { computed } from 'vue';
import type { InjectionKey } from 'vue';

export type AccessCodeInput = string | readonly string[];

interface ConsoleAccessProfile {
  active: boolean;
  buttons: readonly string[];
  roles: readonly string[];
}

export interface ConsoleAccessOptions {
  profile(orgRef?: string): ConsoleAccessProfile;
  bypass(): boolean;
  explain(required: readonly string[], current: readonly string[]): string;
  roleHints?(code: string): readonly string[];
}

/** Derives reactive button grants from the current console profile. */
export function useAccessCodes({ profile, bypass, explain, roleHints }: ConsoleAccessOptions) {
  const accessCodes = computed<ReadonlySet<string>>(() => {
    const { active, buttons } = profile();
    return new Set(active ? buttons : []);
  });

  /** Arrays allow an action when any of its grants is present. */
  function hasAuth(codes: AccessCodeInput, orgRef?: string): boolean {
    if (bypass()) return true;
    const scoped = orgRef === undefined ? undefined : profile(orgRef);
    const granted = scoped ? new Set(scoped.active ? scoped.buttons : []) : accessCodes.value;
    return typeof codes === 'string' ? granted.has(codes) : codes.some(code => granted.has(code));
  }

  /** Uses host role hints only to explain a denied action. */
  function gateReason(code: string, orgRef?: string): string | undefined {
    if (hasAuth(code, orgRef)) return undefined;
    const { active, roles } = profile(orgRef);
    return explain(roleHints?.(code) ?? [], active ? roles : []);
  }

  return { accessCodes, hasAuth, gateReason };
}

export const consoleAccessKey: InjectionKey<ReturnType<typeof useAccessCodes>> = Symbol('consoleAccess');
