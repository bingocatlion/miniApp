import { getCurrentScope, onScopeDispose, readonly, ref } from 'vue';

/** Reports browser connectivity and unsubscribes when the current Vue scope ends. */
export function useConsoleOnline() {
  const online = ref(globalThis.navigator?.onLine !== false);
  if (typeof window !== 'undefined' && getCurrentScope()) {
    /** Refreshes the browser's reported connectivity after a network event. */
    function update() {
      online.value = navigator.onLine !== false;
    }
    window.addEventListener('online', update);
    window.addEventListener('offline', update);
    onScopeDispose(() => {
      window.removeEventListener('online', update);
      window.removeEventListener('offline', update);
    });
  }
  return readonly(online);
}
