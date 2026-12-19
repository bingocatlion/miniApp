import { storeToRefs } from 'pinia';
import { useRouteStore } from '@/store/modules/route';

/** Provides the current authenticated menu to the console navigation. */
export function useMenus() {
  const { menus } = storeToRefs(useRouteStore());
  return menus;
}
