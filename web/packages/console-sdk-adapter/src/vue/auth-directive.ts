import { shallowRef, watchEffect } from 'vue';
import type { Directive, ShallowRef, WatchStopHandle } from 'vue';
import type { AccessCodeInput } from './access-codes';

interface AuthBinding {
  grant: ShallowRef<{ codes: AccessCodeInput; orgRef: string | undefined }>;
  stop: WatchStopHandle;
  sync(): void;
}

/** Hides ordinary controls and content when their requested grants are absent. */
export function createAuthDirective(hasAuth: (codes: AccessCodeInput, orgRef?: string) => boolean): Directive<HTMLElement, AccessCodeInput> {
  const bindings = new WeakMap<HTMLElement, AuthBinding>();

  return {
    beforeMount(element, binding) {
      const grant = shallowRef({ codes: binding.value, orgRef: binding.arg });
      let display: { value: string; priority: string } | undefined;

      /** Reapplies the permission after Vue changes an element's inline style. */
      function sync() {
        const value = element.style.display;
        const priority = element.style.getPropertyPriority('display');
        const hiddenByDirective = value === 'none' && priority === 'important';
        if (!hasAuth(grant.value.codes, grant.value.orgRef)) {
          if (!display || !hiddenByDirective) display = { value, priority };
          element.style.setProperty('display', 'none', 'important');
        } else if (display) {
          if (hiddenByDirective) element.style.setProperty('display', display.value, display.priority);
          display = undefined;
        }
      }

      const stop = watchEffect(sync, { flush: 'sync' });
      bindings.set(element, { grant, stop, sync });
    },
    updated(element, binding) {
      const current = bindings.get(element);
      if (!current) return;
      if (current.grant.value.codes === binding.value && current.grant.value.orgRef === binding.arg) current.sync();
      else current.grant.value = { codes: binding.value, orgRef: binding.arg };
    },
    beforeUnmount(element) {
      bindings.get(element)?.stop();
      bindings.delete(element);
    }
  };
}
