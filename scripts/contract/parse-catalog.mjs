// Parses docs/detailed-design/api/catalog.md into normalized method records.
// Rules: openspec/changes/f1-engineering-foundation/design.md Decision 3, ADR-0005.
import { readFileSync } from 'node:fs';

export const CATALOG_MD = 'docs/detailed-design/api/catalog.md';
export const CONSOLE = ['dev', 'tenant', 'admin'];
export const PREFIX = {
  public: '/api/v1/public',
  dev: '/api/v1/dev',
  tenant: '/api/v1/tenant',
  admin: '/api/v1/admin',
  dist: '/v1/dist',
  oauth: '',
  open: '/v1/open',
};
const SECTION_SURFACE = { '1': 'public', '2': 'auth', '3': 'dev', '4': 'tenant', '5': 'admin', '6': 'dist', '7': 'oauth', '8': 'open', '8b': 'inbox' };
const HTTP_METHODS = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE'];
const MUTATING = new Set(['POST', 'PUT', 'PATCH', 'DELETE']);

export class CatalogError extends Error {}

/** Split a markdown table row on unescaped pipes; returns trimmed cells without the outer empties. */
export function splitRow(line) {
  const cells = line.split(/(?<!\\)\|/).map((c) => c.trim().replace(/\\\|/g, '|'));
  return cells.slice(1, -1);
}

export function backticks(text) {
  return [...text.matchAll(/`([^`]+)`/g)].map((m) => m[1]);
}

/** Expand `{dev,tenant,admin}.x.y` into concrete ids; plain ids pass through. */
export function expandId(raw) {
  const m = raw.match(/^\{([a-z,]+)\}\.(.+)$/);
  if (!m) return [raw];
  return m[1].split(',').map((s) => `${s}.${m[2]}`);
}

/** Extract HTTP routes from an HTTP cell. Returns null when the cell is a dash (no route). */
export function parseHttpCell(cell, lineNo) {
  if (cell.trim() === '—' || cell.trim() === '-') return null;
  const routes = [];
  let lastMethod = null;
  for (const tok of backticks(cell)) {
    const m = tok.match(/^(GET|POST|PUT|PATCH|DELETE)\s+(\/\S*)$/);
    if (m) { routes.push({ method: m[1], ...splitQuery(m[2]) }); lastMethod = m[1]; continue; }
    if (/^\/\S*$/.test(tok)) {
      if (!lastMethod) throw new CatalogError(`line ${lineNo}: path "${tok}" has no method to inherit`);
      routes.push({ method: lastMethod, ...splitQuery(tok) });
      continue;
    }
    if (/^:/.test(tok) || /^(GET|POST|PUT|PATCH|DELETE)\b/.test(tok)) {
      throw new CatalogError(`line ${lineNo}: unsupported route shorthand "${tok}" (see ADR-0005)`);
    }
    // any other backtick token is an annotation (e.g. field names in a multipart note) and is ignored
  }
  return routes;
}

/** Split `/a/{b}?x=&y` into path and query parameter names (values in the catalog are examples). */
export function splitQuery(raw) {
  const q = raw.indexOf('?');
  if (q < 0) return { path: raw, query: [] };
  const query = raw.slice(q + 1).split('&').map((kv) => kv.split('=')[0]).filter((k) => /^[A-Za-z_][A-Za-z0-9_]*$/.test(k));
  return { path: raw.slice(0, q), query };
}

/** Roles cell -> list of role tokens (parenthesized notes removed). */
export function parseRoles(cell) {
  if (!cell || cell === '—') return [];
  const stripped = cell.replace(/（[^）]*）/g, '').replace(/\([^)]*\)/g, '');
  return stripped.split(/[\/、,，]/).map((s) => s.trim()).filter(Boolean);
}

const INT_FIELDS = /^(expected_revision|revision|ratio|size|total|limit|page|page_size|expires_in|ttl|version_code|installed_version_code|part_size|n|attempts)$|_count$|^page_/;

/** Parse the loose payload notation `{a, b?, c[], d{e,f}, g:'x', h: bool}` into a schema. */
export function parseObjectNotation(src) {
  let i = 0;
  const peek = () => src[i];
  const ws = () => { while (i < src.length && /\s/.test(src[i])) i++; };
  const fail = (msg) => { throw new CatalogError(`payload "${src}": ${msg} at ${i}`); };
  function object() {
    ws(); if (peek() !== '{') fail('expected {'); i++;
    const props = {}; const required = [];
    ws();
    if (peek() === '}') { i++; return { type: 'object', properties: props, required }; }
    for (;;) {
      ws();
      const nm = src.slice(i).match(/^[A-Za-z_][A-Za-z0-9_]*/);
      if (!nm) fail('expected field name');
      const name = nm[0]; i += name.length;
      let optional = false; let array = false; let schema = null;
      if (peek() === '?') { optional = true; i++; }
      if (src.startsWith('[]', i)) { array = true; i += 2; }
      else if (peek() === '[') { i++; const inner = object(); ws(); if (peek() !== ']') fail('expected ]'); i++; array = true; schema = inner; }
      if (peek() === '{') schema = object();
      ws();
      if (peek() === ':') {
        i++; ws();
        // value annotation: a literal, a union of quoted literals, a type word, or free text up to the next , or }
        let depth = 0; const start = i;
        while (i < src.length) {
          const ch = src[i];
          if (ch === '{' || ch === '[') depth++;
          else if (ch === '}' || ch === ']') { if (depth === 0) break; depth--; }
          else if (ch === ',' && depth === 0) break;
          i++;
        }
        const v = src.slice(start, i).trim();
        if (!v) fail('expected value');
        const alts = v.split('|').map((a) => a.trim());
        if (/^(true|false|bool)$/.test(v)) schema = { type: 'boolean' };
        else if (/^-?\d+$/.test(v)) schema = { type: 'integer' };
        else if (alts.length > 1 && alts.every((a) => /^'[^']*'$/.test(a))) schema = { type: 'string', enum: alts.map((a) => a.slice(1, -1)) };
        else if (/^'[^']*'$/.test(v)) schema = { type: 'string', const: v.slice(1, -1) };
        else schema = { type: 'string' };
      }
      if (!schema) schema = INT_FIELDS.test(name) ? { type: 'integer' } : { type: 'string' };
      props[name] = array ? { type: 'array', items: schema } : schema;
      if (!optional) required.push(name);
      ws();
      if (peek() === ',') { i++; continue; }
      if (peek() === '}') { i++; return { type: 'object', properties: props, required }; }
      fail('expected , or }');
    }
  }
  const out = object();
  ws();
  if (i !== src.length) fail('trailing text');
  return out;
}

const LOOSE = { 'x-loose': true };

/** Split a payload cell into request/response schemas. Multi-id rows and unparsable text are loose. */
export function parsePayload(cell, idCount, method = null) {
  const empty = { request: null, response: null };
  if (!cell || cell === '—') return empty;
  if (idCount > 1) return { request: { ...LOOSE }, response: { ...LOOSE } };
  const arrow = cell.indexOf('→');
  const reqPart = arrow >= 0 ? cell.slice(0, arrow) : cell;
  const respPart = arrow >= 0 ? cell.slice(arrow + 1) : '';
  const pick = (part) => {
    const objs = backticks(part).filter((t) => t.trim().startsWith('{'));
    if (objs.length === 0) return part.trim() ? { ...LOOSE } : null;
    try { return parseObjectNotation(objs[0].trim()); } catch { return { ...LOOSE }; }
  };
  // GET / DELETE carry no request body: an un-arrowed object there describes the response.
  if (arrow < 0 && (method === 'GET' || method === 'DELETE')) return { request: null, response: pick(reqPart) };
  return { request: pick(reqPart), response: arrow >= 0 ? pick(respPart) : null };
}

function sectionKey(heading) {
  const m = heading.match(/^##\s+(\d+b?)\./);
  return m ? m[1] : null;
}

/** Reads explicitly typed method schemas embedded in the Markdown catalog. */
function applyDtoSchemas(text, records) {
  const methods = new Map(records.map((record) => [record.id, record]));
  const declared = new Set();
  for (const [, json] of text.matchAll(/^```json catalog-dtos\s*\n([\s\S]*?)^```[ \t]*$/gm)) {
    const { $defs = {}, ...entries } = JSON.parse(json);
    function expand(value, chain = []) {
      if (Array.isArray(value)) return value.map((entry) => expand(entry, chain));
      if (!value || typeof value !== 'object') return value;
      if ('$ref' in value) {
        const key = value.$ref.match(/^#\/\$defs\/([A-Za-z0-9_]+)$/)?.[1];
        if (!key || !Object.hasOwn($defs, key) || chain.includes(key)) {
          throw new CatalogError(`invalid catalog DTO reference ${value.$ref}`);
        }
        return expand($defs[key], [...chain, key]);
      }
      return Object.fromEntries(Object.entries(value).map(([key, entry]) => [key, expand(entry, chain)]));
    }
    for (const [id, definition] of Object.entries(entries)) {
      const method = methods.get(id);
      if (!method || declared.has(id)) throw new CatalogError(`unknown or duplicate catalog DTO method ${id}`);
      declared.add(id);
      const { request, response, pagination } = expand(definition);
      const verb = method.http?.method;
      if (request?.type !== 'object' || response?.type !== 'object') {
        throw new CatalogError(`catalog DTOs for ${id} require request and response objects`);
      }
      if (verb === 'GET') {
        if (Object.keys(request.properties).sort().join() !== [...method.http.query].sort().join()) {
          throw new CatalogError(`catalog DTOs for ${id} must describe every GET query parameter`);
        }
      } else if (!['POST', 'PUT', 'PATCH'].includes(verb) || pagination) {
        throw new CatalogError(`catalog DTOs for ${id} require a JSON body method or GET; pagination is only supported for GET`);
      }
      method.request_schema = request;
      method.response_schema = response;
      if (pagination) method.pagination_schema = pagination;
    }
  }
}

/** Parse the whole catalog markdown text into records. */
export function parseCatalog(text) {
  const lines = text.split('\n');
  const records = [];
  const seen = new Map();
  let surface = null; let header = null;
  for (let n = 0; n < lines.length; n++) {
    const line = lines[n]; const lineNo = n + 1;
    if (line.startsWith('## ')) {
      const key = sectionKey(line);
      surface = key && SECTION_SURFACE[key] ? SECTION_SURFACE[key] : null;
      header = null; continue;
    }
    if (!surface || !line.startsWith('|')) continue;
    const cells = splitRow(line);
    if (cells[0] === '方法 ID') { header = cells; continue; }
    if (!header || /^-+$/.test(cells[0].replace(/[: ]/g, '')) || !cells[0].startsWith('`')) continue;
    const col = (name) => { const k = header.indexOf(name); return k >= 0 ? cells[k] ?? '' : ''; };
    const rawIds = backticks(cells[0]);
    const routes = parseHttpCell(col('HTTP'), lineNo);
    if (routes && routes.length !== rawIds.length) {
      throw new CatalogError(`line ${lineNo}: ${rawIds.length} method id(s) but ${routes.length} route(s)`);
    }
    // admin and inbox tables have no 载荷 column; their payload notation lives in 说明
    const payloadCell = header.includes('载荷') ? col('载荷') : col('说明');
    const notes = [col('说明'), col('载荷')].join(' ');
    const rolesCell = col('角色') || col('认证') || col('token');
    const idemCell = col('幂等');
    const scopeCell = col('scope');
    const devOnly = /仅\s*dev/.test(line);
    rawIds.forEach((raw, k) => {
      const route = routes ? routes[k] : null;
      for (const id of expandId(raw)) {
        const ns = id.split('.')[0];
        let recSurface = surface; let surfaces;
        if (surface === 'auth') { recSurface = 'console'; surfaces = devOnly ? ['dev'] : [...CONSOLE]; }
        else if (surface === 'inbox') { recSurface = ns; surfaces = [ns]; }
        else surfaces = [surface];
        if (seen.has(id)) throw new CatalogError(`duplicate method id ${id} at lines ${seen.get(id)} and ${lineNo}`);
        seen.set(id, lineNo);
        const verb = id.split('.').at(-1);
        const method = route?.method ?? null;
        const payload = parsePayload(payloadCell, rawIds.length, method);
        records.push({
          id,
          line: lineNo,
          surface: recSurface,
          surfaces,
          http: route ? { method: route.method, path: route.path, query: route.query } : null,
          routes: route ? surfaces.map((s) => ({ surface: s, method: route.method, path: (PREFIX[s] ?? '') + route.path })) : [],
          roles: parseRoles(rolesCell),
          scope: scopeCell && scopeCell !== '—' ? scopeCell.replace(/`/g, '') : null,
          // Idempotency keys only apply to mutating methods (api-conventions §4); a ✓ on a mixed row covers its mutations.
          idempotent: MUTATING.has(method ?? '') && (idemCell === '✓' || !['dev', 'tenant', 'admin', 'console', 'inbox'].includes(recSurface)),
          paginated: /分页|next_cursor/.test(notes) || verb === 'list' || verb === 'search' || verb === 'query',
          revisioned: /expected_revision/.test(notes),
          request_schema: payload.request,
          response_schema: payload.response,
        });
      }
    });
  }
  applyDtoSchemas(text, records);
  return records;
}

export function loadCatalog(path = CATALOG_MD) {
  return parseCatalog(readFileSync(path, 'utf8'));
}
