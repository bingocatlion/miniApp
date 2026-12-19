// Emits crates/mp-contract/src/generated.rs from catalog.json (f1 tasks 4.1, 4.2).
// Naming follows docs/detailed-design/sdk/console-sdk.md §3.
const RUST_KEYWORDS = new Set(['as', 'break', 'const', 'continue', 'crate', 'else', 'enum', 'extern', 'false', 'fn', 'for', 'if', 'impl', 'in', 'let', 'loop', 'match', 'mod', 'move', 'mut', 'pub', 'ref', 'return', 'self', 'Self', 'static', 'struct', 'super', 'trait', 'true', 'type', 'unsafe', 'use', 'where', 'while', 'async', 'await', 'dyn', 'abstract', 'become', 'box', 'do', 'final', 'macro', 'override', 'priv', 'typeof', 'unsized', 'virtual', 'yield', 'try']);

export const pascal = (s) => s.split(/[._-]/).filter(Boolean).map((w) => w[0].toUpperCase() + w.slice(1)).join('');
export const screaming = (id) => id.replace(/[.-]/g, '_').toUpperCase();
const field = (n) => (RUST_KEYWORDS.has(n) ? `r#${n}` : n);
const SURFACE_VARIANT = { public: 'Public', dev: 'Dev', tenant: 'Tenant', admin: 'Admin', dist: 'Dist', oauth: 'Oauth', open: 'Open' };

/** Distinguishes a typed GET query from catalog methods with loose or no parameters. */
export const hasQueryDto = (method) => method.http?.method === 'GET' && method.request_schema?.type === 'object';

/** The SDK folds the wire pagination sibling into the decoded response data. */
export function clientResponseSchema(method) {
  const data = method.response_schema ?? { 'x-loose': true };
  if (!method.pagination_schema) return data;
  return {
    ...data,
    required: [...data.required, 'pagination'],
    properties: { ...data.properties, pagination: method.pagination_schema },
  };
}

/** Marker type name for one (method, surface). Shared auth.* methods get a surface suffix. */
export function markerName(rec, surface) {
  const base = pascal(rec.id);
  return rec.surfaces.length > 1 ? `${base}${SURFACE_VARIANT[surface]}` : base;
}

/** Renders fields shared by structs and tagged enum variants. */
function rustFields(schema, name, structs, typed, visibility) {
  return Object.entries(schema.properties).map(([key, value]) => {
    const nameInRust = typed ? key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`) : key;
    const optional = !schema.required.includes(key);
    let type = rustType(value, name + pascal(key), structs, typed);
    const attrs = [];
    if (nameInRust !== key) attrs.push(`#[serde(rename = ${JSON.stringify(key)})]`);
    if (optional) {
      type = `Option<${type}>`;
      attrs.push('#[serde(default, skip_serializing_if = "Option::is_none")]');
    } else if (Array.isArray(value.type) && value.type.includes('null')) {
      attrs.push('#[serde(deserialize_with = "crate::required_nullable")]');
    }
    return [...attrs, `${visibility}${field(nameInRust)}: ${type},`].join('\n');
  }).join('\n');
}

/** Collects Rust declarations for a schema and returns the Rust type expression. */
function rustType(schema, name, structs, typed) {
  if (!schema || schema['x-loose']) return 'serde_json::Value';
  if (Array.isArray(schema.type) && schema.type.length === 2 && schema.type.includes('null')) {
    return `Option<${rustType({ ...schema, type: schema.type.find((type) => type !== 'null') }, name, structs, typed)}>`;
  }
  if (schema.oneOf) {
    const variants = schema.oneOf.map((variant) => {
      const { kind, ...properties } = variant.properties;
      if (typeof kind?.const !== 'string' || !variant.required.includes('kind')) {
        throw new Error(`${name}: every variant must have a required kind literal`);
      }
      const variantName = pascal(kind.const);
      const fields = rustFields({ ...variant, properties }, name + variantName, structs, typed, '');
      return `#[serde(rename = ${JSON.stringify(kind.const)})]\n${variantName} {\n${fields}\n},`;
    });
    structs.push(`#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]\n#[serde(tag = "kind")]\npub enum ${name} {\n${variants.join('\n')}\n}`);
    return name;
  }
  switch (schema.type) {
    case 'integer': return 'i64';
    case 'boolean': return 'bool';
    case 'string': {
      if (!typed || !schema.enum) return 'String';
      const variants = schema.enum.map((value) => `#[serde(rename = ${JSON.stringify(value)})]\n${pascal(value)},`);
      structs.push(`#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]\npub enum ${name} {\n${variants.join('\n')}\n}`);
      return name;
    }
    case 'array': return `Vec<${rustType(schema.items, name, structs, typed)}>`;
    case 'object': {
      const fields = rustFields(schema, name, structs, typed, 'pub ');
      structs.push(`#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]\npub struct ${name} {\n${fields}\n}`);
      return name;
    }
    default: return 'serde_json::Value';
  }
}

function dtoAlias(schema, name, structs, typed) {
  if (schema === null) return `pub type ${name} = Empty;`;
  const t = rustType(schema, name, structs, typed);
  return t === name ? null : `pub type ${name} = ${t};`;
}

import { spawnSync } from 'node:child_process';

/** Format with the pinned toolchain's rustfmt so `cargo fmt` leaves the generated file unchanged. */
export function rustfmt(src) {
  const r = spawnSync('rustfmt', ['--edition', '2021', '--emit', 'stdout'], { input: src, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  if (r.status !== 0) throw new Error(`rustfmt failed: ${r.stderr}`);
  return r.stdout;
}

export function renderRust(doc) {
  const out = [];
  out.push(`// @generated by scripts/gen-sdk.mjs from docs/detailed-design/api/catalog.md.
// contract_hash: ${doc.contract_hash}. Do not edit by hand: change catalog.md (with an ADR) and regenerate.
#![allow(clippy::all, non_camel_case_types, dead_code)]

use serde::{Deserialize, Serialize};

use crate::{Empty, HttpMethod, MethodInfo, MethodSpec, Surface};

/// Hash of the catalog this file was generated from.
pub const CONTRACT_HASH: &str = "${doc.contract_hash}";
`);
  const structs = []; const aliases = []; const markers = []; const infos = []; const perms = [];
  for (const rec of doc.methods) {
    perms.push(`    pub const ${screaming(rec.id)}: &str = "${rec.id}";`);
    const base = pascal(rec.id);
    const reqName = `${base}Request`; const respName = `${base}Response`;
    const typed = hasQueryDto(rec);
    const req = dtoAlias(rec.request_schema, reqName, structs, typed);
    const resp = dtoAlias(clientResponseSchema(rec), respName, structs, typed);
    if (req) aliases.push(req);
    if (resp) aliases.push(resp);
    for (const route of rec.routes) {
      const m = markerName(rec, route.surface);
      // routes[].path carries the surface prefix; MethodSpec::PATH is relative (the prefix comes from SURFACE).
      const rel = rec.http.path;
      const params = [...rel.matchAll(/\{([A-Za-z_]+)\}/g)].map((x) => `"${x[1]}"`);
      markers.push(`/// \`${rec.id}\` — ${route.method} ${route.path}
pub struct ${m};
impl MethodSpec for ${m} {
    const ID: &'static str = "${rec.id}";
    const METHOD: HttpMethod = HttpMethod::${route.method[0] + route.method.slice(1).toLowerCase()};
    const PATH: &'static str = "${rel}";
    const SURFACE: Surface = Surface::${SURFACE_VARIANT[route.surface]};
    const IDEMPOTENT: bool = ${rec.idempotent};${typed ? '\n    const TYPED_QUERY: bool = true;' : ''}
    const PATH_PARAMS: &'static [&'static str] = &[${params.join(', ')}];
    type Req = ${reqName};
    type Resp = ${respName};
}`);
      infos.push(`    MethodInfo { id: "${rec.id}", method: HttpMethod::${route.method[0] + route.method.slice(1).toLowerCase()}, path: "${rel}", surface: Surface::${SURFACE_VARIANT[route.surface]}, idempotent: ${rec.idempotent} },`);
    }
  }
  out.push('// ---- DTOs ----\n');
  out.push(structs.join('\n\n'));
  out.push('\n' + aliases.join('\n') + '\n');
  out.push('// ---- Method markers ----\n');
  out.push(markers.join('\n\n'));
  out.push(`
/// Every routed (method, surface) pair, in catalog order.
pub const ROUTED_METHODS: &[MethodInfo] = &[
${infos.join('\n')}
];

/// Every catalog method id, including those without a route.
pub const ALL_METHOD_IDS: &[&str] = &[
${doc.methods.map((r) => `    "${r.id}",`).join('\n')}
];

/// Permission codes: the value of each constant is the method id.
pub mod perm {
${perms.join('\n')}
}
`);
  return rustfmt(out.join('\n'));
}
