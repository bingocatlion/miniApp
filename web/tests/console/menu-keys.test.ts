import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { createMemoryHistory, createRouter } from 'vue-router';
import type { RouteMeta } from 'vue-router';
import { describe, expect, it } from 'vitest';
import { generatedRoutes } from '@/router/elegant/routes';
import { createStaticRoutes, getAuthVueRoutes } from '@/router/routes';
import { getConstantRoutes, menuToElegant } from '../../packages/console-sdk-adapter/src/menu-to-elegant';

const requirements = {
  developer: {
    section: '6.1',
    technicalKeys: ['iframe-page', 'verify-email', 'versions'],
    list: 'apps',
    detail: 'apps_detail',
    detailPath: '/apps/detail/test-app',
    constant: ['403', '404', '500', 'iframe-page', 'login', 'invites-accept', 'verify-email']
  },
  tenant: {
    section: '6.2',
    technicalKeys: ['403', '404', '500', 'iframe-page'],
    list: 'host-apps',
    detail: 'host-apps_detail',
    detailPath: '/host-apps/detail/test-app',
    constant: ['403', '404', '500', 'iframe-page', 'login']
  },
  operations: {
    section: '6.3',
    technicalKeys: ['403', '404', '500', 'iframe-page', 'access', 'oauth'],
    list: 'tenants',
    detail: 'tenants_detail',
    detailPath: '/tenants/detail/test-app',
    constant: ['403', '404', '500', 'iframe-page', 'login']
  }
} as const;

interface RouteEntry {
  name: string;
  path: string;
  meta?: RouteMeta;
  children?: RouteEntry[];
}

/** Projects generated routes into the same parent/child names used by the menu handoff. */
function walk(routes: RouteEntry[], parent: string | null = null): Array<RouteEntry & { parent: string | null }> {
  return routes.flatMap(route => [{ ...route, parent }, ...walk(route.children ?? [], route.name)]);
}

interface MenuEntry {
  key: string;
  path: string;
  parent: string | null;
  i18n_key: string;
  icon: string;
  order: number;
  roles: string[];
  constant: boolean;
  hide_in_menu: boolean;
}

const application = { dev: 'developer', tenant: 'tenant', ops: 'operations' }[import.meta.env.VITE_MP_SURFACE];
const design = requirements[application];

describe('console menu handoff', () => {
  it('keeps the backend-authorized index page when permissions remove its detail pages', () => {
    const { routes, home } = menuToElegant([{
      id: 1, name: design.list, path: `/${design.list}`, component: 'layout.base', meta: { title: design.list }
    }], '/');
    const router = createRouter({
      history: createMemoryHistory(),
      routes: getAuthVueRoutes(routes as Parameters<typeof getAuthVueRoutes>[0])
    });
    expect(home).toBe(design.list);
    expect(router.resolve({ name: home! }).matched.at(-1)?.components?.default).toBeDefined();
    expect(router.hasRoute(design.detail)).toBe(false);
  });

  it('registers the local constant routes and keeps list and detail URLs independently addressable', () => {
    const { authRoutes } = createStaticRoutes();
    const constantRoutes = getConstantRoutes(createStaticRoutes);
    expect(constantRoutes.map(route => route.name).sort()).toEqual([...design.constant].sort());
    const router = createRouter({ history: createMemoryHistory(), routes: getAuthVueRoutes(authRoutes) });
    const list = router.resolve({ name: design.list });
    const detail = router.resolve(design.detailPath);
    expect(list.path).toBe(`/${design.list}`);
    expect(list.matched.at(-1)?.components?.default).toBeDefined();
    expect(list.matched.some(record => record.redirect)).toBe(false);
    expect(detail.name).toBe(design.detail);
    expect(detail.meta.hideInMenu).toBe(true);
  });

  it('keeps the manifest paths and hierarchy identical to the routes generated from views', () => {
    const root = resolve(import.meta.dirname, '../../apps', application);
    const { routes } = JSON.parse(readFileSync(resolve(root, 'menu-keys.json'), 'utf8')) as { routes: MenuEntry[] };
    const expected = walk(generatedRoutes).map(({ name, path, parent }) => ({ key: name, path, parent }));
    expect(routes.map(({ key, path, parent }) => ({ key, path, parent }))).toEqual(expect.arrayContaining(expected));
    expect(routes).toHaveLength(expected.length);

    const document = readFileSync(resolve(import.meta.dirname, '../../../docs/detailed-design/frontend/consoles.md'), 'utf8');
    const section = document.split(/^### (?=6\.[1-4] )/m).find(part => part.startsWith(`${design.section} `))!;
    const keys = [...section.matchAll(/^\| `([^`]+)` \|/gm)].flatMap(([, key]) => key.split('/'));
    expect(routes.map(route => route.key).sort()).toEqual([...keys, ...design.technicalKeys].sort());

    const { authRoutes, constantRoutes } = createStaticRoutes();
    const metadata = new Map(walk([...authRoutes, ...constantRoutes]).map(({ name, meta }) => [name, meta]));
    for (const entry of routes) {
      expect(metadata.get(entry.key)).toMatchObject({
        i18nKey: `route.${entry.key}`,
        icon: entry.icon,
        order: entry.order,
        roles: entry.roles,
        constant: entry.constant,
        hideInMenu: entry.hide_in_menu
      });
      expect(entry.i18n_key).toBe(`route.${entry.key}`);
    }
  });
});
