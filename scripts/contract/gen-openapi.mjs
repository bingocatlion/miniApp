// docs/contracts/openapi.json (f1 task 4.5): OpenAPI 3.1, one operation per (method, surface).
// operationId = method id, plus `.dev/.tenant/.admin` when the method is shared across surfaces (design D6).
import { pascal } from './gen-rust.mjs';
import { bodyCredentialDescription, consoleSecurity, operationSecurity, securitySchemes } from './openapi-security.mjs';

const toOas = (schema) => {
  if (!schema) return null;
  if (schema['x-loose']) return { 'x-loose': true };
  const s = { ...schema };
  if (s.type === 'object') {
    s.properties = Object.fromEntries(Object.entries(s.properties).map(([k, v]) => [k, toOas(v)]));
    if (s.required.length === 0) delete s.required;
  }
  if (s.type === 'array') s.items = toOas(s.items);
  if (s.oneOf) s.oneOf = s.oneOf.map(toOas);
  return s;
};

/** Separates SDK and confidential token submissions by the reserved SDK client ID suffix. */
function sharedTokenRequest(confidential, device) {
  const sdkClient = {
    type: 'object',
    required: ['client_id'],
    properties: { client_id: { type: 'string', pattern: '\\.sdk$' } },
  };
  return {
    oneOf: [
      { allOf: [confidential, { type: 'object', not: sdkClient }] },
      { allOf: [device, sdkClient] },
    ],
  };
}

export function renderOpenApi(doc, errors) {
  const paths = {}; const schemas = {};
  for (const m of doc.methods) {
    const base = pascal(m.id);
    const req = toOas(m.request_schema); const resp = toOas(m.response_schema);
    if (req) schemas[`${base}Request`] = req;
    if (resp) schemas[`${base}Response`] = resp;
    for (const r of m.routes) {
      const opId = m.surfaces.length > 1 ? `${m.id}.${r.surface}` : m.id;
      const params = [...r.path.matchAll(/\{([A-Za-z_]+)\}/g)].map((x) => ({ name: x[1], in: 'path', required: true, schema: { type: 'string' } }));
      const security = operationSecurity(m, r);
      const authQuery = new Set((security ?? []).flatMap(Object.keys)
        .map((name) => securitySchemes[name]).filter((scheme) => scheme.in === 'query').map((scheme) => scheme.name));
      for (const q of m.http.query) {
        if (authQuery.has(q)) continue;
        const schema = r.method === 'GET' ? req?.properties?.[q] : undefined;
        params.push({ name: q, in: 'query', required: schema ? req.required?.includes(q) ?? false : false, schema: schema ?? { type: 'string' } });
      }
      const data = resp ? { $ref: `#/components/schemas/${base}Response` } : {};
      const isToken = r.path === '/oauth2/token';
      const isForm = isToken || m.id === 'oauth.introspect' || m.id === 'oauth.revoke';
      const media = isForm ? 'application/x-www-form-urlencoded' : 'application/json';
      const envelope = { type: 'object', properties: { data } };
      if (m.pagination_schema) {
        envelope.required = ['data', 'pagination'];
        envelope.properties.pagination = toOas(m.pagination_schema);
      }
      const success = isToken ? data : { allOf: [{ $ref: '#/components/schemas/Envelope' }, envelope] };
      const description = bodyCredentialDescription(m.id);
      const op = {
        operationId: opId,
        summary: m.id,
        ...(description ? { description } : {}),
        tags: [r.surface],
        ...(security === undefined ? {} : { security }),
        'x-roles': m.roles,
        'x-idempotent': m.idempotent,
        'x-paginated': m.paginated,
        ...(params.length ? { parameters: params } : {}),
        ...(req && !['GET', 'DELETE'].includes(r.method) ? { requestBody: { required: true, content: { [media]: { schema: { $ref: `#/components/schemas/${base}Request` } } } } } : {}),
        responses: {
          200: { description: 'OK', content: { 'application/json': { schema: success } } },
          default: { description: 'Error envelope (_conventions/error-codes.md)', content: { 'application/json': { schema: { $ref: '#/components/schemas/ErrorEnvelope' } } } },
        },
      };
      const key = r.path;
      paths[key] ??= {};
      const existing = paths[key][r.method.toLowerCase()];
      if (existing) {
        // ADR-0005 permits only the confidential and SDK grants to share their token route.
        if (!isToken || r.method !== 'POST' || existing.operationId !== 'oauth.token' || opId !== 'oauth.token.device') {
          throw new Error(`duplicate operation ${r.method} ${key} (${opId})`);
        }
        existing['x-shared-methods'] = [opId];
        existing.security = [...existing.security, ...op.security];
        const body = existing.requestBody.content[media];
        body.schema = sharedTokenRequest(body.schema, op.requestBody.content[media].schema);
        const response = existing.responses[200].content['application/json'];
        response.schema = { anyOf: [response.schema, success] };
        continue;
      }
      paths[key][r.method.toLowerCase()] = op;
    }
  }
  return {
    openapi: '3.1.0',
    info: { title: 'Owl API', version: doc.contract_hash, description: 'Generated from docs/detailed-design/api/catalog.md. Do not edit.', license: { name: 'Proprietary', identifier: 'LicenseRef-Proprietary' } },
    servers: [{ url: 'https://api.example.com' }],
    security: consoleSecurity,
    paths,
    components: {
      securitySchemes,
      schemas: {
        Envelope: { type: 'object', required: ['code', 'message'], properties: { code: { type: 'integer' }, message: { type: 'string' } } },
        ErrorEnvelope: { type: 'object', required: ['code', 'error_key', 'message', 'request_id'], properties: { code: { type: 'integer', enum: errors.codes.map((c) => c.code).filter((c) => c !== 0) }, error_key: { type: 'string' }, message: { type: 'string' }, details: {}, request_id: { type: 'string' } } },
        ...Object.fromEntries(Object.keys(schemas).sort().map((k) => [k, schemas[k]])),
      },
    },
  };
}
