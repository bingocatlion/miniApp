import type { RouteRecordRaw } from 'vue-router';

interface MenuKey {
  key: string;
  i18n_key: string;
  icon: string;
  order: number;
  roles: string[];
  constant: boolean;
  hide_in_menu: boolean;
}

/** Supplies the same author-owned metadata to the route generator and the running console. */
export function createMenuRouteMeta(keys: readonly MenuKey[]) {
  const entries = new Map(keys.map(entry => [entry.key, entry]));

  return (name: string) => {
    const entry = entries.get(name);
    return entry && {
      title: entry.key,
      i18nKey: entry.i18n_key,
      icon: entry.icon,
      order: entry.order,
      roles: entry.roles,
      constant: entry.constant,
      hideInMenu: entry.hide_in_menu
    };
  };
}

type MenuView = NonNullable<RouteRecordRaw['component']>;

/** Keeps a folder's index view at its own URL when Elegant Router emits the folder as a layout. */
export function restoreMenuIndexViews(
  routes: RouteRecordRaw[],
  views: Readonly<Record<string, MenuView | undefined>>,
  indexNames: readonly string[]
): RouteRecordRaw[] {
  return routes.map(route => {
    const name = route.name;
    if (typeof name !== 'string' || !indexNames.includes(name) || !route.children?.length) return route;

    const component = views[name];
    if (!component) return route;

    const { name: _, redirect: _redirect, meta, children, ...layout } = route;
    return {
      ...layout,
      meta: { title: meta?.title ?? name },
      children: [{ name, path: '', component, meta }, ...children]
    };
  });
}
