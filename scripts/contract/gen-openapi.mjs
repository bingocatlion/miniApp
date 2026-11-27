// docs/contracts/openapi.json (f1 task 4.5): OpenAPI 3.1, one operation per (method, surface).
// operationId = method id, plus `.dev/.tenant/.admin` when the method is shared across surfaces (design D6).
import { pascal } from './gen-rust.mjs';

const toOas = (schema) => {
  if (!schema) return null;
  if (schema['x-loose']) return { 'x-loose': true };
  const s = { ...schema };
  if (s.type === 'object') {
    s.properties = Object.fromEntries(Object.entries(s.properties).map(([k, v]) => [k, toOas(v)]));
    if (s.required.length === 0) delete s.required;
  }
  if (s.type === 'array') s.items = toOas(s.items);
  return s;
};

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
      for (const q of m.http.query) params.push({ name: q, in: 'query', required: false, schema: { type: 'string' } });
      const data = resp ? { $ref: `#/components/schemas/${base}Response` } : {};
      const isToken = r.path === '/oauth2/token';
      const media = isToken ? 'application/x-www-form-urlencoded' : 'application/json';
      const success = isToken ? data : { allOf: [{ $ref: '#/components/schemas/Envelope' }, { type: 'object', properties: { data } }] };
      const op = {
        operationId: opId,
        summary: m.id,
        tags: [r.surface],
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
        // ADR-0005: only oauth.* may share a route (oauth.token / oauth.token.device, told apart by client_id).
        if (!m.id.startsWith('oauth.') || !existing.operationId.startsWith('oauth.')) throw new Error(`duplicate operation ${r.method} ${key} (${opId})`);
        existing['x-shared-methods'] = [...(existing['x-shared-methods'] ?? []), opId];
        const bodies = [existing.requestBody?.content[media]?.schema, op.requestBody?.content[media]?.schema].filter(Boolean);
        if (bodies.length > 1) existing.requestBody.content[media].schema = { anyOf: bodies };
        else if (bodies.length === 1 && !existing.requestBody) existing.requestBody = op.requestBody;
        if (isToken) {
          const response = existing.responses[200].content['application/json'];
          response.schema = { anyOf: [response.schema, success] };
        }
        continue;
      }
      paths[key][r.method.toLowerCase()] = op;
    }
  }
  return {
    openapi: '3.1.0',
    info: { title: 'Owl API', version: doc.contract_hash, description: 'Generated from docs/detailed-design/api/catalog.md. Do not edit.', license: { name: 'Proprietary', identifier: 'LicenseRef-Proprietary' } },
    servers: [{ url: 'https://api.example.com' }],
    paths,
    components: {
      schemas: {
        Envelope: { type: 'object', required: ['code', 'message'], properties: { code: { type: 'integer' }, message: { type: 'string' } } },
        ErrorEnvelope: { type: 'object', required: ['code', 'error_key', 'message', 'request_id'], properties: { code: { type: 'integer', enum: errors.codes.map((c) => c.code).filter((c) => c !== 0) }, error_key: { type: 'string' }, message: { type: 'string' }, details: {}, request_id: { type: 'string' } } },
        ...Object.fromEntries(Object.keys(schemas).sort().map((k) => [k, schemas[k]])),
      },
    },
  };
}
