import type { Surface } from '../fallback/descriptor.js';
import { useList } from './list.js';
import type { ConsoleSdkSource } from './sdk.js';

/** Loads the current session's menu tree and cancels on Vue scope disposal. */
export function useMenus<S extends Surface>(sdk: ConsoleSdkSource<S>) {
  const { data, error, loading, refresh } = useList<S, unknown>(
    (api, options) => api.auth.menu(undefined, options), { sdk, immediate: false }
  );
  return { menus: data, error, loading, load: refresh };
}
