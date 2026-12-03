/** MenuTreeNode as serialized by the console auth.menu endpoint. */
export interface ConsoleMenuNode {
  id: number | string;
  name: string;
  path: string;
  component?: string;
  redirect?: string;
  meta: { title: string; icon?: string; hide_menu?: boolean };
  children?: readonly ConsoleMenuNode[];
}

/** Menu route metadata exposed by the documented console menu response. */
export interface ConsoleCatalogMenuNode {
  id: number | string;
  route_name: string;
  route_path: string;
  component?: string;
  redirect?: string;
  i18n_key?: string;
  icon?: string;
  order?: number;
  hide_in_menu?: boolean;
  keep_alive?: boolean;
  roles?: string[];
  constant?: boolean;
  children?: readonly ConsoleCatalogMenuNode[];
}

export type ConsoleMenuPayload = readonly ConsoleMenuNode[] | {
  home?: string;
  routes: readonly ConsoleCatalogMenuNode[];
};

/** Identifies the node tree returned by either console menu representation. */
export function isConsoleMenuPayload(value: unknown): value is ConsoleMenuPayload {
  if (Array.isArray(value)) return value.every(node => isMenuNode(node, false));
  if (typeof value !== 'object' || value === null || !('routes' in value) || !Array.isArray(value.routes)) return false;
  return (!('home' in value) || typeof value.home === 'string') && value.routes.every(node => isMenuNode(node, true));
}

/** Checks fields required by route conversion before reading the backend response. */
function isMenuNode(value: unknown, catalog: boolean): boolean {
  if (typeof value !== 'object' || value === null) return false;
  const node = value as Record<string, unknown>;
  const { id, component, redirect, children } = node;
  if (typeof id !== 'number' && typeof id !== 'string') return false;
  if (component !== undefined && typeof component !== 'string') return false;
  if (redirect !== undefined && typeof redirect !== 'string') return false;
  if (children !== undefined && (!Array.isArray(children) || !children.every(child => isMenuNode(child, catalog)))) return false;
  if (catalog) return typeof node.route_name === 'string' && typeof node.route_path === 'string';
  const { meta } = node;
  return typeof node.name === 'string' && typeof node.path === 'string'
    && typeof meta === 'object' && meta !== null && 'title' in meta && typeof meta.title === 'string';
}

interface ElegantMenuMeta {
  title: string;
  i18nKey?: string;
  icon?: string;
  order?: number;
  hideInMenu?: boolean;
  keepAlive?: boolean;
  roles?: string[];
  constant?: boolean;
}

export interface ElegantMenuRoute {
  id: string;
  name: string;
  path: string;
  component?: string;
  redirect?: string;
  meta: ElegantMenuMeta;
  children?: ElegantMenuRoute[];
}

/** Projects the two menu representations into the metadata read by the route store. */
function menuMeta(node: ConsoleMenuNode | ConsoleCatalogMenuNode, name: string): ElegantMenuMeta {
  if ('meta' in node) {
    const { title, icon, hide_menu } = node.meta;
    return { title, ...(icon === undefined ? {} : { icon }), ...(hide_menu === undefined ? {} : { hideInMenu: hide_menu }) };
  }

  return {
    title: node.i18n_key?.split('.').at(-1) || name,
    i18nKey: node.i18n_key,
    icon: node.icon,
    order: node.order,
    hideInMenu: node.hide_in_menu,
    keepAlive: node.keep_alive,
    roles: node.roles,
    constant: node.constant
  };
}

/** Converts a root layout, view, or redirect after server-side permission filtering. */
function rootComponent(name: string, component: string | undefined, hasChildren: boolean, redirect?: string) {
  if (hasChildren) return component?.startsWith('layout.') ? component : 'layout.base';
  if (redirect) return undefined;
  if (component === 'layout.base') return `layout.base$view.${name}`;
  return component?.startsWith('view.') ? `layout.base$${component}` : component;
}

/** Adds the layout only at the root and preserves the authorized child tree. */
function mapMenuNode(node: ConsoleMenuNode | ConsoleCatalogMenuNode, isRoot: boolean): ElegantMenuRoute {
  const { id, redirect } = node;
  const name = 'name' in node ? node.name : node.route_name;
  const path = 'path' in node ? node.path : node.route_path;
  const children = node.children?.map(child => mapMenuNode(child, false));
  const component = isRoot ? rootComponent(name, node.component, Boolean(children?.length), redirect) : node.component;

  return {
    id: String(id), name, path,
    ...(component ? { component } : {}),
    ...(redirect ? { redirect } : {}),
    meta: menuMeta(node, name),
    ...(children?.length ? { children } : {})
  };
}

/** Lists route records that can be selected as a home without route parameters. */
function homeCandidates(routes: readonly ElegantMenuRoute[]): ElegantMenuRoute[] {
  return routes.flatMap(route => [
    ...(!route.path.includes(':') && !route.meta.constant ? [route] : []),
    ...homeCandidates(route.children ?? [])
  ]);
}

/** Converts an authenticated console menu into Elegant Router records. */
export function menuToElegant(payload: ConsoleMenuPayload, homePath: string) {
  const nodes = 'routes' in payload ? payload.routes : payload;
  const routes = nodes.map(node => mapMenuNode(node, true));
  const requestedHome = 'routes' in payload ? payload.home : undefined;
  const candidates = homeCandidates(routes);
  const profileHome = homePath.replace(/^\/+|\/+$/g, '');
  const home = candidates.find(route => route.name === requestedHome || route.path === requestedHome)?.name
    ?? candidates.find(route => route.name === profileHome || route.path === `/${profileHome}`)?.name
    ?? candidates.find(route => route.name === 'home')?.name
    ?? candidates.find(route => !route.meta.hideInMenu)?.name;
  return { routes, home };
}

/** Returns the application's local constant routes before any authenticated request. */
export function getConstantRoutes<T>(createStaticRoutes: () => { constantRoutes: T[] }): T[] {
  return createStaticRoutes().constantRoutes;
}
