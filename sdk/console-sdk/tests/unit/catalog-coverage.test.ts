import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { createDev, type Call, type MethodRef } from '../../src/generated/dev';
import { createOps } from '../../src/generated/ops';
import { createTenant } from '../../src/generated/tenant';

type CatalogRoute = Pick<MethodRef, 'method' | 'path'> & { surface: string };
interface CatalogMethod {
  id: string;
  idempotent: boolean;
  routes: CatalogRoute[];
}

const catalog = JSON.parse(readFileSync(new URL('../../../../docs/contracts/catalog.json', import.meta.url), 'utf8')) as {
  methods: CatalogMethod[];
};
const surfaces = [
  { surface: 'dev', wasm: 'dev', create: createDev, r16: [
    'versions.upload_sessions.abort', 'versions.upload_sessions.complete', 'versions.upload_sessions.create'
  ] },
  { surface: 'tenant', wasm: 'tenant', create: createTenant, r16: [
    'auth_policy.get', 'auth_policy.update', 'featured.list', 'featured.set', 'host_apps.unsuspend',
    'host_apps.push_credentials.delete', 'host_apps.push_credentials.put', 'i18n_overrides.list'
  ] },
  { surface: 'admin', wasm: 'ops', create: createOps, r16: [
    'menus.create', 'menus.delete', 'menus.list', 'menus.sync_policies', 'menus.update',
    'policies.create', 'policies.delete', 'policies.list',
    'roles.assign', 'roles.create', 'roles.delete', 'roles.list', 'roles.unassign', 'roles.update',
    'users.create', 'users.disable', 'users.enable', 'users.get', 'users.list', 'users.reset_password', 'users.update'
  ] }
];

/** Invokes each generated function against the descriptor capture instead of a network transport. */
async function invokeAll(namespace: object): Promise<void> {
  for (const value of Object.values(namespace)) {
    if (typeof value === 'function') await value();
    else if (value !== null && typeof value === 'object') await invokeAll(value);
    else throw new Error('Generated catalog namespaces must contain callable methods or groups');
  }
}

describe('CS-14 generated catalog coverage', () => {
  it.each(surfaces)('$surface has every catalog method in TypeScript and the WASM binding table', async ({ surface, wasm, create, r16 }) => {
    const expected = catalog.methods.flatMap(({ id, idempotent, routes }) => routes
      .filter(route => route.surface === surface)
      .map(({ method, path }) => ({ id, method, path, idempotent })));
    const actual: MethodRef[] = [];
    const collect: Call = async ref => {
      actual.push(ref);
      return undefined as never;
    };
    await invokeAll(create(collect));
    expect(actual.sort((a, b) => a.id.localeCompare(b.id))).toEqual(expected.sort((a, b) => a.id.localeCompare(b.id)));
    const ids = expected.map(({ id }) => id);
    expect(ids).toEqual(expect.arrayContaining(['inbox.list', 'inbox.mark_read', ...r16].map(id => `${surface}.${id}`)));

    const publicRoutes = catalog.methods.flatMap(({ id, routes }) => routes
      .filter(route => route.surface === 'public')
      .map(({ method, path }) => ({ id, method, path })));
    const wasmRoutes = [...expected.map(({ id, method, path }) => ({ id, method, path })), ...publicRoutes]
      .sort((a, b) => a.id.localeCompare(b.id));
    const rust = readFileSync(new URL(`../../../bindings-wasm/src/console_generated/${wasm}.rs`, import.meta.url), 'utf8');
    const exports = [...rust.matchAll(/^\s*\/\/\/ `([^`]+)` — (\w+) (\/\S+)\n\s*#\[wasm_bindgen\(js_name = "[^"]+"\)\]\n\s*pub async fn /gm)]
      .map(([, id, method, path]) => ({ id, method, path }));
    expect(exports.sort((a, b) => a.id!.localeCompare(b.id!))).toEqual(wasmRoutes);
    const dispatch = [...rust.matchAll(/^\s*"([a-z][a-z0-9_.]+)" =>/gm)].map(([, id]) => id);
    expect(dispatch.sort()).toEqual(wasmRoutes.map(({ id }) => id).sort());
  });
});
