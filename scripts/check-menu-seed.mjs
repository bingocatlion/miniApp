import { readFileSync, writeFileSync } from 'node:fs';

const root = new URL('../', import.meta.url);
const read = path => readFileSync(new URL(path, root), 'utf8');
const { methods } = JSON.parse(read('docs/product/permissions.json'));
const write = process.argv[2] === '--write';

const permissions = {
  developer: {
    home: 'dev.orgs.list',
    orgs: 'dev.orgs.list',
    orgs_detail: 'dev.orgs.get',
    apps: 'dev.apps.list',
    apps_create: 'dev.apps.create',
    apps_detail: 'dev.apps.get',
    versions: null,
    versions_upload: 'dev.versions.upload_sessions.create',
    versions_detail: 'dev.versions.get',
    search: 'dev.search',
    account: 'dev.inbox.list',
    docs: 'dev.inbox.list'
  },
  tenant: {
    home: 'tenant.inbox.list',
    'host-apps': 'tenant.host_apps.list',
    'host-apps_detail': 'tenant.host_apps.get',
    'host-bindings': 'tenant.host_bindings.list',
    'developer-orgs': 'tenant.developer_orgs.list',
    'developer-orgs_detail': 'tenant.developer_orgs.get',
    apps: 'tenant.apps.list',
    apps_detail: 'tenant.apps.get',
    reviews: 'tenant.reviews.list',
    reviews_detail: 'tenant.reviews.get',
    'review-templates': 'tenant.review_templates.create',
    users: 'tenant.users.list',
    users_detail: 'tenant.users.authorizations.list',
    search: 'tenant.search',
    analytics: 'tenant.analytics.query',
    audit: 'tenant.audit.list',
    settings: 'tenant.settings.get',
    featured: 'tenant.featured.list',
    members: 'tenant.members.list',
    usage: 'tenant.usage.get'
  },
  operations: {
    home: 'admin.inbox.list',
    tenants: 'admin.tenants.list',
    tenants_detail: 'admin.tenants.get',
    'tenant-applications': 'admin.tenant_applications.list',
    plans: 'admin.plans.list',
    domains: 'admin.domains.list',
    reviews: 'admin.reviews.list',
    reviews_detail: 'admin.reviews.list',
    apps: 'admin.apps.list',
    'developer-orgs': 'admin.developer_orgs.list',
    users: 'admin.users.list',
    access: null,
    access_roles: 'admin.roles.list',
    access_policies: 'admin.policies.list',
    access_menus: 'admin.menus.list',
    oauth: null,
    oauth_scopes: 'admin.scopes.list',
    oauth_keys: 'admin.signing_keys.list',
    'search-ops': 'admin.search.indexes.list',
    'analytics-ops': 'admin.analytics.backend.get',
    analytics: 'admin.analytics.query',
    i18n: 'admin.i18n.messages.list',
    approvals: 'admin.approvals.list',
    audit: 'admin.audit.list',
    'notify-templates': 'admin.notifications.templates.list',
    system: 'admin.system.health'
  }
};

/** Compiles the frontend handoff and explicit menu policy bindings into server-owned seed data. */
function compile(app, policy) {
  const base = `web/apps/${app}`;
  const { surface, routes } = JSON.parse(read(`${base}/menu-keys.json`));
  const generated = read(`${base}/src/router/elegant/routes.ts`);
  const routePaths = new Map([...generated.matchAll(/^\s*name: ['"]([^'"]+)['"],\s*\n\s*path: ['"]([^'"]+)['"]/gm)]
    .map(([, key, path]) => [key, path]));
  const manifest = new Map(routes.map(route => [route.key, route]));
  const parents = new Set(routes.flatMap(route => route.parent ?? []));

  for (const key of routePaths.keys()) {
    if (!manifest.has(key)) throw new Error(`${app}: missing menu key ${key}`);
  }
  for (const key of Object.keys(policy)) {
    if (!manifest.has(key)) throw new Error(`${app}: obsolete permission binding ${key}`);
  }
  if (manifest.size !== routes.length) throw new Error(`${app}: duplicate menu key`);

  const orderedKeys = new Set();
  const seeds = routes.map(route => {
    const { key, path, parent, constant } = route;
    if (routePaths.get(key) !== path || (parent && !orderedKeys.has(parent))) {
      throw new Error(`${app}: route path or parent differs for ${key}`);
    }
    const code = constant ? null : policy[key];
    if (!constant && (code === undefined || (!code && !parents.has(key)))) {
      throw new Error(`${app}: missing method for menu ${key}`);
    }
    if (code && (!Object.hasOwn(methods, code) || !code.startsWith(`${surface}.`))) {
      throw new Error(`${app}: invalid method ${code} for ${key}`);
    }
    const component = parents.has(key) ? 'layout.base' : `view.${key}`;
    orderedKeys.add(key);
    return { ...route, permission_code: code, component, redirect: key === 'versions' ? '/home' : null };
  });

  return {
    destination: `crates/mp-server/src/api/menu/${app}_menu_seeds.json`,
    keys: [...orderedKeys],
    output: `{\n  "surface": ${JSON.stringify(surface)},\n  "routes": [\n${seeds.map(seed => `    ${JSON.stringify(seed)}`).join(',\n')}\n  ]\n}\n`
  };
}

/** Reports route-key differences as well as stale metadata. */
function check(app, { destination, keys, output }) {
  const existing = read(destination);
  if (existing === output) return;

  const generatedKeys = new Set(JSON.parse(existing).routes.map(route => route.key));
  const missing = keys.filter(key => !generatedKeys.has(key));
  const extra = [...generatedKeys].filter(key => !keys.includes(key));
  const difference = [missing.length && `missing: ${missing.join(', ')}`, extra.length && `extra: ${extra.join(', ')}`]
    .filter(Boolean).join('. ');
  const detail = difference ? `. ${difference}` : '';
  throw new Error(`${app}: stale ${destination}${detail}. Run node scripts/check-menu-seed.mjs --write`);
}

for (const [app, policy] of Object.entries(permissions)) {
  const seed = compile(app, policy);
  if (write) writeFileSync(new URL(seed.destination, root), seed.output);
  else check(app, seed);
  console.log(`${app}: menu seeds match the generated routes and catalog`);
}
