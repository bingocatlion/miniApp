import { describe, expect, it } from 'vitest';
import { menuToElegant } from '../src/menu-to-elegant';

describe('console menu response', () => {
  it('converts the current auth.menu array and resolves the profile home path to a route key', () => {
    const menu = [
      { id: 1, name: 'home', path: '/home', component: 'view.home', meta: { title: 'Overview' } },
      {
        id: 2, name: 'host-apps', path: '/host-apps', component: 'layout.base',
        meta: { title: 'Host apps', icon: 'mdi:application-outline' },
        children: [{
          id: 3, name: 'host-apps_detail', path: '/host-apps/detail/:host',
          component: 'view.host-apps_detail', meta: { title: 'Host details', hide_menu: true }
        }]
      }
    ];

    expect(menuToElegant(menu, '/host-apps')).toEqual({
      home: 'host-apps',
      routes: [
        { id: '1', name: 'home', path: '/home', component: 'layout.base$view.home', meta: { title: 'Overview' } },
        {
          id: '2', name: 'host-apps', path: '/host-apps', component: 'layout.base',
          meta: { title: 'Host apps', icon: 'mdi:application-outline' },
          children: [{
            id: '3', name: 'host-apps_detail', path: '/host-apps/detail/:host',
            component: 'view.host-apps_detail', meta: { title: 'Host details', hideInMenu: true }
          }]
        }
      ]
    });
  });

  it('maps the documented menu fields and uses the authorized menu home ahead of the profile home', () => {
    expect(menuToElegant({
      home: 'ops-access',
      routes: [
        { id: 'home', route_name: 'home', route_path: '/home', component: 'view.home', i18n_key: 'route.home' },
        {
          id: 'access', route_name: 'ops-access', route_path: '/ops/access', component: 'view.ops-access',
          i18n_key: 'route.ops-access', icon: 'mdi:lock', order: 0, hide_in_menu: false,
          keep_alive: true, roles: ['OpsSecurity'], constant: false
        }
      ]
    }, '/home')).toMatchObject({
      home: 'ops-access',
      routes: [
        { name: 'home', meta: { title: 'home', i18nKey: 'route.home' } },
        {
          name: 'ops-access', path: '/ops/access', component: 'layout.base$view.ops-access',
          meta: {
            title: 'ops-access', i18nKey: 'route.ops-access', icon: 'mdi:lock', order: 0,
            hideInMenu: false, keepAlive: true, roles: ['OpsSecurity'], constant: false
          }
        }
      ]
    });
  });

  it('uses the allowed home for the current root profile path and keeps a visible list whose children were filtered', () => {
    const routes = [
      { id: 1, name: 'home', path: '/home', component: 'view.home', meta: { title: 'Overview' } },
      { id: 2, name: 'reviews', path: '/reviews', component: 'layout.base', meta: { title: 'Reviews' } }
    ];

    expect(menuToElegant(routes, '/')).toMatchObject({
      home: 'home',
      routes: [{ name: 'home' }, { name: 'reviews', component: 'layout.base$view.reviews' }]
    });
    expect(menuToElegant(routes.slice(1), '/').home).toBe('reviews');
    expect(menuToElegant([], '/').home).toBeUndefined();
  });
});
