import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { getIconData } from '@iconify/utils';
import ElegantVueRouter from '@elegant-router/vue/vite';
import { createMenuRouteMeta } from '@mp/web-shared/menu-routes';
import menu from '../../menu-keys.json';

const getMenuRouteMeta = createMenuRouteMeta(menu.routes);

export function setupElegantRouter() {
  return ElegantVueRouter({
    layouts: {
      base: 'src/layouts/base-layout/index.vue',
      blank: 'src/layouts/blank-layout/index.vue'
    },
    routePathTransformer(name, path) {
      return menu.routes.find(route => route.key === name)?.path ?? path;
    },
    onRouteMetaGen(name) {
      const meta = getMenuRouteMeta(name);
      return meta ? { ...meta, i18nKey: meta.i18nKey as App.I18n.I18nKey } : { title: name };
    }
  });
}


/** Resolves the manifest's icons from the locked build dependency for local rendering. */
export function getMenuIcons() {
  const require = createRequire(import.meta.url);
  const mdi = JSON.parse(readFileSync(require.resolve('@iconify/json/json/mdi.json'), 'utf8'));
  const names = new Set(menu.routes.map(route => route.icon));
  const icons = Object.fromEntries([...names].map(icon => {
    const [prefix, name] = icon.split(':');
    const data = prefix === 'mdi' && getIconData(mdi, name);
    if (!data) throw new Error(`Unknown menu icon: ${icon}`);
    return [name, data];
  }));

  return { prefix: 'mdi', icons };
}
