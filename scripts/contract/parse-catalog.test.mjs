import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadCatalog, parseCatalog, parseObjectNotation, CatalogError } from './parse-catalog.mjs';

const records = loadCatalog();
const byId = Object.fromEntries(records.map((r) => [r.id, r]));
const routes = (id) => byId[id].routes.map((r) => `${r.method} ${r.path}`);

const table = (rows, header = '| 方法 ID | HTTP | 角色 | 幂等 | 载荷 |\n|---|---|---|---|---|') =>
  `## 3. 开发者面 \`/api/v1/dev\`\n\n${header}\n${rows.join('\n')}\n`;

// 3.1 table parsing and expansion
test('should_parse_262_methods_with_prefix_counts_when_reading_frozen_catalog', () => {
  assert.equal(records.length, 262);
  const counts = {};
  for (const r of records) { const p = r.id.split('.')[0]; counts[p] = (counts[p] ?? 0) + 1; }
  assert.deepEqual(counts, { public: 4, auth: 12, dev: 52, tenant: 68, admin: 82, dist: 10, oauth: 17, open: 17 });
});

test('should_fail_with_both_line_numbers_when_method_id_is_duplicated', () => {
  const md = table(['| `dev.x.get` | `GET /x` | Viewer+ | | |', '| `dev.x.get` | `GET /y` | Viewer+ | | |']);
  assert.throws(() => parseCatalog(md), (e) => e instanceof CatalogError && /duplicate method id dev\.x\.get at lines 5 and 6/.test(e.message));
});

test('should_expand_three_surfaces_when_id_uses_brace_prefix', () => {
  assert.deepEqual(routes('dev.inbox.list'), ['GET /api/v1/dev/inbox']);
  assert.deepEqual(routes('tenant.inbox.list'), ['GET /api/v1/tenant/inbox']);
  assert.deepEqual(routes('admin.inbox.list'), ['GET /api/v1/admin/inbox']);
});

// 3.2 HTTP column
test('should_pair_routes_in_order_and_inherit_method_when_row_lists_several_ids', () => {
  assert.deepEqual(routes('dev.orgs.list'), ['GET /api/v1/dev/orgs']);
  assert.deepEqual(routes('dev.orgs.get'), ['GET /api/v1/dev/orgs/{org}']);
});

test('should_map_four_paths_when_parsing_dev_members_row', () => {
  assert.deepEqual(['list', 'invite', 'change_role', 'remove'].map((v) => routes(`dev.members.${v}`)[0]), [
    'GET /api/v1/dev/orgs/{org}/members', 'POST /api/v1/dev/orgs/{org}/invites',
    'PATCH /api/v1/dev/members/{id}', 'DELETE /api/v1/dev/members/{id}',
  ]);
});

test('should_mount_auth_login_on_three_console_surfaces', () => {
  assert.deepEqual(byId['auth.login'].surfaces, ['dev', 'tenant', 'admin']);
  assert.deepEqual(routes('auth.login'), ['POST /api/v1/dev/auth/login', 'POST /api/v1/tenant/auth/login', 'POST /api/v1/admin/auth/login']);
});

test('should_mount_auth_register_on_dev_only', () => {
  assert.deepEqual(routes('auth.register'), ['POST /api/v1/dev/auth/register']);
});

test('should_have_no_route_when_http_cell_is_dash', () => {
  assert.equal(byId['open.authorizations.webhook_events'].http, null);
  assert.deepEqual(byId['open.authorizations.webhook_events'].routes, []);
});

test('should_split_query_parameters_out_of_the_path', () => {
  assert.deepEqual(byId['tenant.reviews.list'].http, { method: 'GET', path: '/reviews', query: ['state', 'stage'] });
  assert.ok(records.every((r) => r.routes.every((x) => !x.path.includes('?'))));
});

test('should_fail_when_route_count_differs_from_id_count', () => {
  const md = table(['| `dev.a.list`、`dev.a.get` | `GET /a` | Viewer+ | | |']);
  assert.throws(() => parseCatalog(md), /2 method id\(s\) but 1 route\(s\)/);
});

test('should_reject_bare_verb_shorthand_per_adr_0005', () => {
  const md = table(['| `dev.a.on`、`dev.a.off` | `POST /a:on`、`:off` | Admin+ | ✓ | |']);
  assert.throws(() => parseCatalog(md), /unsupported route shorthand ":off"/);
});

// 3.3 roles and flags
test('should_mark_release_create_idempotent_and_revisioned', () => {
  const create = byId['dev.releases.create'];
  assert.deepEqual(routes(create.id), ['POST /api/v1/dev/apps/{app}/releases']);
  assert.deepEqual(create.roles, ['Admin+']);
  assert.equal(create.idempotent, true);
  assert.equal(create.revisioned, true);
  assert.deepEqual(create.response_schema.required, ['release', 'revision']);
  const release = create.response_schema.properties.release;
  assert.match('mp_rel_01K99YKXYVF3ER0CQ2VP4SH0ZZ', new RegExp(release.properties.release_ref.pattern));
  assert.doesNotMatch('mp_ver_01K99YKXYVF3ER0CQ2VP4SH0ZZ', new RegExp(release.properties.release_ref.pattern));
  assert.deepEqual(release.properties.slot.enum, ['stable', 'candidate']);
  assert.equal(release.properties.version_code.type, 'integer');
});

test('should_describe_the_revisioned_developer_metadata_patch_without_changing_its_route', () => {
  const update = byId['dev.apps.update'];
  assert.deepEqual(routes(update.id), ['PATCH /api/v1/dev/apps/{app}']);
  assert.equal(update.idempotent, true);
  assert.equal(update.revisioned, true);
  assert.deepEqual(update.roles, ['Editor+']);
  assert.deepEqual(update.request_schema.required, ['expected_revision']);
  assert.equal(update.request_schema.properties.expected_revision.type, 'integer');
  assert.deepEqual(Object.keys(update.request_schema.properties).sort(), [
    'category', 'description', 'expected_revision', 'icon_file_id', 'name'
  ]);
  assert.equal(update.response_schema.properties.revision.type, 'integer');
});

test('should_mark_list_methods_paginated_and_not_idempotent', () => {
  assert.equal(byId['dev.apps.list'].paginated, true);
  assert.equal(byId['dev.apps.list'].idempotent, false);
});

test('should_read_tenant_host_admin_plus_for_tenant_host_apps_list', () => {
  assert.deepEqual(byId['tenant.host_apps.list'].roles, ['TenantHostAdmin+']);
});

// 3.4 payload notation
test('should_parse_optional_array_nested_and_union_fields', () => {
  const s = parseObjectNotation("{a, b?, c[], d{e, f?}, g[{n, url}], h: bool, k: 'x'|'y', ratio}");
  assert.deepEqual(s.required, ['a', 'c', 'd', 'g', 'h', 'k', 'ratio']);
  assert.equal(s.properties.c.type, 'array');
  assert.deepEqual(s.properties.d.required, ['e']);
  assert.equal(s.properties.g.items.properties.n.type, 'integer');
  assert.equal(s.properties.h.type, 'boolean');
  assert.deepEqual(s.properties.k.enum, ['x', 'y']);
  assert.equal(s.properties.ratio.type, 'integer');
});

test('should_mark_multi_id_rows_and_unparsable_payloads_loose', () => {
  assert.equal(byId['dev.orgs.get'].request_schema, null);
  assert.equal(byId['dev.members.invite'].request_schema['x-loose'], true);
});

test('should_treat_unarrowed_payload_of_get_as_response', () => {
  assert.equal(byId['open.users.me'].request_schema, null);
  assert.deepEqual(Object.keys(byId['open.users.me'].response_schema.properties), ['openid', 'unionid', 'profile']);
});

test('should_read_payload_from_notes_column_when_table_has_no_payload_column', () => {
  assert.deepEqual(Object.keys(byId['admin.realtime.credentials.issue'].response_schema.properties), ['token', 'expires_at', 'url']);
});

test('should_match_golden_schemas_for_20_representative_methods', async () => {
  const { readFileSync } = await import('node:fs');
  const golden = JSON.parse(readFileSync(new URL('./__golden__/schemas.json', import.meta.url), 'utf8'));
  assert.equal(Object.keys(golden).length, 20);
  for (const [id, want] of Object.entries(golden)) {
    assert.deepEqual({ request_schema: byId[id].request_schema, response_schema: byId[id].response_schema }, want, id);
  }
});
