import { test } from 'node:test';
import assert from 'node:assert/strict';
import { buildCatalog } from './catalog-json.mjs';
import { loadErrorCodes } from './error-codes.mjs';
import { renderOpenApi } from './gen-openapi.mjs';
import { loadCatalog } from './parse-catalog.mjs';

const catalog = buildCatalog(loadCatalog()).doc;

test('publishes typed search queries and the distinct cursor and console page wire shapes', () => {
  const api = renderOpenApi(catalog, loadErrorCodes());
  const cases = [
    ['/api/v1/dev/search', 'DevSearch', ['apps', 'versions'], ['app', 'version']],
    ['/api/v1/tenant/search', 'TenantSearch', ['apps', 'orgs', 'versions'], ['app', 'org', 'version']],
  ];
  for (const [path, name, types, resultKinds] of cases) {
    const operation = api.paths[path].get;
    const query = Object.fromEntries(operation.parameters.map((param) => [param.name, param]));
    assert.equal(query.q.required, true, `${path} requires a keyword`);
    assert.equal(query.type.required, true);
    assert.deepEqual(query.type.schema.enum, types);
    assert.deepEqual(query.page.schema, { type: 'integer', minimum: 1, default: 1 });
    assert.deepEqual(query.page_size.schema, { type: 'integer', minimum: 1, maximum: 200, default: 20 });
    assert.equal(operation.requestBody, undefined);

    const envelope = operation.responses[200].content['application/json'].schema.allOf[1];
    assert.deepEqual(envelope.required, ['data', 'pagination']);
    assert.deepEqual(envelope.properties.data.$ref, `#/components/schemas/${name}Response`);
    assert.deepEqual(envelope.properties.pagination.required, ['page', 'page_size', 'total', 'total_pages']);
    const { properties } = api.components.schemas[`${name}Response`];
    assert.deepEqual(properties.fallback, { type: 'boolean' });
    assert.deepEqual(properties.items.items.oneOf.map((variant) => variant.properties.kind.const), resultKinds);
    assert.equal(properties.pagination, undefined);
  }

  const dist = api.paths['/v1/dist/search'].get;
  const query = Object.fromEntries(dist.parameters.map((param) => [param.name, param]));
  assert.deepEqual(Object.values(query).filter((param) => param.required).map((param) => param.name), ['q']);
  assert.equal(query.host, undefined);
  assert.equal(api.components.securitySchemes.HostQueryKey.name, 'host');
  assert.ok(Object.hasOwn(dist.security[0], 'HostQueryKey'));
  assert.ok(api.components.schemas.DistSearchRequest.required.includes('host'));
  assert.deepEqual(query.limit.schema, { type: 'integer', minimum: 1, maximum: 100, default: 20 });
  assert.equal(dist.requestBody, undefined);
  const distEnvelope = dist.responses[200].content['application/json'].schema.allOf[1];
  assert.equal(distEnvelope.properties.pagination, undefined);
  const { properties, required } = api.components.schemas.DistSearchResponse;
  assert.ok(required.includes('next_cursor'));
  assert.deepEqual(properties.next_cursor.type, ['string', 'null']);
  assert.deepEqual(properties.items.items.required, ['appId', 'name', 'icon_url', 'category', 'versionCode', 'highlight']);
});

test('keeps unreleased versions visible without a release code', () => {
  const { components: { schemas } } = renderOpenApi(catalog, loadErrorCodes());
  for (const name of ['DevSearchResponse', 'TenantSearchResponse']) {
    const version = schemas[name].properties.items.items.oneOf.find((item) => item.properties.kind.const === 'version');
    assert.ok(version.required.includes('version_id'));
    assert.ok(version.required.includes('version_code'));
    assert.deepEqual(version.properties.version_code.type, ['integer', 'null']);
  }
  assert.equal(schemas.DistSearchResponse.properties.items.items.properties.versionCode.type, 'integer');
});

test('declares the actual credential options on catalog routes', () => {
  const api = renderOpenApi(catalog, loadErrorCodes());
  const auth = (path, method) => api.paths[path][method].security ?? api.security;

  assert.deepEqual(auth('/api/v1/public/locales', 'get'), []);
  assert.deepEqual(auth('/api/v1/dev/auth/login', 'post'), []);
  assert.deepEqual(auth('/api/v1/admin/auth/mfa:verify', 'post'), [{ ConsoleBearer: [] }, {}]);
  assert.deepEqual(auth('/api/v1/tenant/reviews/{id}:decide', 'post'), [{ ConsoleBearer: [] }]);
  assert.deepEqual(auth('/v1/dist/apps/{appId}/manifest', 'get'), [{ ManifestToken: [] }]);
  assert.deepEqual(auth('/v1/dist/search', 'get'), [{ HostQueryKey: [], HostQueryTimestamp: [], HostQuerySignature: [] }]);
  assert.deepEqual(auth('/v1/dist/manifest-token:rotate', 'post'), [{
    HostKey: [], HostTimestamp: [], HostSignature: [], DeviceTimestamp: [], DeviceSignature: [],
  }]);
  assert.deepEqual(auth('/oauth2/session', 'get'), [{ DeviceSession: [] }]);
  assert.deepEqual(auth('/oauth2/im:credentials', 'post'), [
    { DeviceSession: [], Wire2Key: [], Wire2Proof: [] },
    { OAuthBearer: [], BoundDeviceSession: [], Wire2Key: [], Wire2Proof: [] },
  ]);
  assert.deepEqual(auth('/oauth2/token', 'post'), [{ OAuthClientBasic: [] }, {}, { DeviceSession: [] }]);
  assert.deepEqual(auth('/v1/open/users/me', 'get'), [{ OAuthBearer: [] }]);

  for (const { routes } of catalog.methods) {
    for (const { path, method } of routes) {
      const requirements = auth(path, method.toLowerCase());
      assert.ok(Array.isArray(requirements), `${method} ${path} has no security requirement`);
      for (const combination of requirements) {
        for (const name of Object.keys(combination)) {
          assert.ok(api.components.securitySchemes[name], `${method} ${path} refers to undefined ${name}`);
        }
      }
    }
  }
});

test('keeps the shared token request branches exclusive and covers every catalog method and surface', () => {
  const api = renderOpenApi(catalog, loadErrorCodes());
  const operations = Object.values(api.paths).flatMap(Object.values);
  const actual = operations.flatMap((op) => [op.operationId, ...(op['x-shared-methods'] ?? [])]);
  const expected = catalog.methods.flatMap(({ id, routes, surfaces }) => routes.map(({ surface }) =>
    surfaces.length > 1 ? `${id}.${surface}` : id));

  assert.deepEqual(actual.sort(), expected.sort());
  const token = api.paths['/oauth2/token'].post;
  assert.deepEqual(token['x-shared-methods'], ['oauth.token.device']);
  const { oneOf } = token.requestBody.content['application/x-www-form-urlencoded'].schema;
  assert.equal(oneOf?.length, 2);
  const [confidential, sdk] = oneOf;
  assert.equal(confidential.allOf[0].$ref, '#/components/schemas/OauthTokenRequest');
  assert.equal(sdk.allOf[0].$ref, '#/components/schemas/OauthTokenDeviceRequest');
  const publicSdk = sdk.allOf[1];
  assert.deepEqual(confidential.allOf[1].not, publicSdk);
  assert.deepEqual(publicSdk.required, ['client_id']);
  const matchesSdk = new RegExp(publicSdk.properties.client_id.pattern);
  assert.ok(matchesSdk.test('mp_app_example.sdk'));
  assert.ok(!matchesSdk.test('mp_app_example'));
  assert.ok(!matchesSdk.test('mp_app_example.sdk.other'));
});
