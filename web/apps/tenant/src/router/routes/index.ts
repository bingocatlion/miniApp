import type { CustomRoute, ElegantConstRoute } from '@elegant-router/types';
import { createMenuRouteMeta, restoreMenuIndexViews } from '@mp/web-shared/menu-routes';
import type { ElegantMenuRoute } from '@mp/console-sdk-adapter/menu-to-elegant';
import menu from '~/menu-keys.json';
import { layouts, views } from '../elegant/imports';
import { generatedRoutes } from '../elegant/routes';
import { transformElegantRoutesToVueRoutes } from '../elegant/transform';

/**
 * custom routes
 *
 * @link https://github.com/soybeanjs/elegant-router?tab=readme-ov-file#custom-route
 */
const customRoutes: CustomRoute[] = [];

const menuRouteMeta = createMenuRouteMeta(menu.routes);
const allowedRoutes = new Map(menu.routes.filter(entry => !entry.constant).map(entry => [entry.key, entry]));

/** Registers only authorized routes that match a route compiled into this console. */
export function bindDynamicRoutes(routes: readonly ElegantMenuRoute[], parent: string | null = null): ElegantConstRoute[] {
  return routes.flatMap(route => {
    const entry = allowedRoutes.get(route.name);
    if (!entry || entry.path !== route.path || entry.parent !== parent) return [];
    const children = route.children && bindDynamicRoutes(route.children, route.name);
    const component = !parent && route.component === 'layout.base' && !children?.length
      && Object.hasOwn(indexViews, route.name) ? `layout.base$view.${route.name}` : route.component;
    const meta = {
      ...route.meta,
      i18nKey: (route.meta.i18nKey ?? entry.i18n_key) as App.I18n.I18nKey,
      order: route.meta.order ?? entry.order,
      hideInMenu: route.meta.hideInMenu ?? entry.hide_in_menu,
      icon: route.meta.icon ?? entry.icon,
      constant: false
    };
    return [{ ...route, component, meta, children } as ElegantConstRoute];
  });
}

/** These folders have a list view as well as generated detail routes. */
const indexViews = {
  'host-apps': () => import('@/views/host-apps/overview.vue'),
  'developer-orgs': () => import('@/views/developer-orgs/overview.vue'),
  apps: () => import('@/views/apps/overview.vue'),
  reviews: () => import('@/views/reviews/overview.vue'),
  users: () => import('@/views/users/overview.vue')
};

/** Applies the current manifest even when the generator preserves older route metadata. */
function applyMenuMeta(route: ElegantConstRoute): ElegantConstRoute {
  const meta = menuRouteMeta(route.name);

  return {
    ...route,
    meta: meta ? { ...route.meta, ...meta, i18nKey: meta.i18nKey as App.I18n.I18nKey } : route.meta,
    children: route.children?.map(applyMenuMeta)
  };
}

/** create routes when the auth route mode is static */
export function createStaticRoutes() {
  const constantRoutes: ElegantConstRoute[] = [];

  const authRoutes: ElegantConstRoute[] = [];

  [...customRoutes, ...generatedRoutes.map(applyMenuMeta)].forEach(item => {
    if (item.meta?.constant) {
      constantRoutes.push(item);
    } else {
      authRoutes.push(item);
    }
  });

  return {
    constantRoutes,
    authRoutes
  };
}

/**
 * Get auth vue routes
 *
 * @param routes Elegant routes
 */
export function getAuthVueRoutes(routes: ElegantConstRoute[]) {
  const indexNames = routes.filter(route => route.children?.length && !route.redirect).map(route => route.name);
  const vueRoutes = transformElegantRoutesToVueRoutes(routes, layouts, { ...views, ...indexViews });

  return restoreMenuIndexViews(vueRoutes, indexViews, indexNames);
}
