#!/usr/bin/env node
/* Generate docs/contracts/log-fields.json (observability.md §3, f2 task 13.2), read by crates/infra/observability
 * (`class::class_of`). Every request/response field name in docs/contracts/catalog.json gets a log class, decided by
 * the first matching rule (same rules as the upstream generator; field types come from the JSON Schema):
 *   D  redacted        secrets: token / password / key / signature names (never `_ref` / `_hash` / counts / ids)
 *   A  raw             names already hashed (`*_hash`)
 *   B  hmac hash       person / tenant identifiers (account, device, tenant, app, user, member, ip, email, phone …)
 *   A  raw             structured values: integer, number, boolean, date-time, states / enums, non-personal refs, ids
 *   C  digest {len,h}  everything else (fail-safe default)
 * Unknown runtime fields default to C in the Rust crate too (D when the name looks secret).
 * Usage: node scripts/dd/gen-log-fields.mjs [--check]   (--check exits 1 when the file is stale) */
import { readFileSync, writeFileSync, existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const CATALOG = path.join(root, 'docs/contracts/catalog.json');
export const LOG_FIELDS_JSON = 'docs/contracts/log-fields.json';
const OUT = path.join(root, LOG_FIELDS_JSON);

const SECRET = /(^|_)(password|passwd|passphrase|secret|refresh|api_key|private_key|signature|usersig|jwt|otp|code_verifier|virtual_key|credential|cvv|card_number|pan|totp|captcha)$|(^|_)token$|^(access|refresh|id|bearer|session|page|resume|upload|download|ticket|data|manifest)_token|_secret$|^secret$|^sig$|^sign(?:_key(?:_enc)?)?$|^mt$/;
const NOT_SECRET = /(_ref|_refs|_hash|_count|_at|_id|_kind|_type|_state|_mode|_ttl_seconds|_seconds|_minutes|_days)$/;
const PERSON = /(^|_)(account|accounts|device|devices|conversation|conversations|tenant|app|user|users|member|members|principal|actor|owner|sender|recipient|recipients|invitee|peer|contact|login|email|phone|ip|handle|username|nickname|operator|reviewer|requester|approver|assignee|participant|participants|author|creator|mention|mentions|openid|unionid)(_|$)/;
const PERSON_ID = /(_ref|_refs|_id|_ids|_account|_accounts|^handle|_handle|^email|_email$|^phone|_phone$|^ip|_ip$|username|nickname|openid|unionid)/;
const PERSON_BARE = /^(account|tenant|app|user|member|sender|recipient|owner|actor|principal|peer|contact|login|email|phone|ip|handle|username|nickname|participants|recipients|mentions|openid|unionid)$/;
const STRUCTURED_NAME = /(_at|_count|_ms|_seconds|_minutes|_days|_minor|_bytes|_size|_percent|_ratio|_rate)$|^(state|status|kind|mode|type|code|version|revision|outcome|phase|role|scope|scopes|surface|region|env|environment|locale|locales|currency|request_id|idempotency_key|expected_revision|enabled|limit|ratio|cursor|page_size)$|(_state|_status|_kind|_mode|_type|_code|_version|_revision|_id|_ids|_ref|_refs|_enabled|_flag|_flags|_level|_unit|_class)$/;
const STRUCTURED_TYPES = new Set(['integer', 'number', 'boolean']);
// These names are the legacy wire fields for a credential change.
const PASSWORD_CHANGE_FIELDS = new Set(['old', 'new']);

/** JSON-Schema type of a property (`type` may be a list; `format: date-time` counts as structured). */
function schemaKind(schema) {
  if (!schema || typeof schema !== 'object') return null;
  if (schema.format === 'date-time' || schema.format === 'date') return 'timestamp';
  if (Array.isArray(schema.enum)) return 'enum';
  const t = Array.isArray(schema.type) ? schema.type.find((x) => x !== 'null') : schema.type;
  if (t === 'array') {
    const inner = schemaKind(schema.items);
    return inner ? `array:${inner}` : 'array';
  }
  return t ?? null;
}

/** Classifies one field name with its schema kind (null when unknown); returns {class, rule}. */
export function classify(name, kind = null) {
  if (PASSWORD_CHANGE_FIELDS.has(name) || name === 'consent_ref' || (SECRET.test(name) && !NOT_SECRET.test(name))) {
    return { class: 'D', rule: 'name:secret' };
  }
  if (name.endsWith('_hash') || name.endsWith('_hashes')) return { class: 'A', rule: 'name:already-hashed' };
  if (PERSON.test(name) && (PERSON_ID.test(name) || PERSON_BARE.test(name))) {
    return { class: 'B', rule: 'name:person-identifier' };
  }
  const base = kind?.startsWith('array:') ? kind.slice(6) : kind;
  if (base && STRUCTURED_TYPES.has(base)) return { class: 'A', rule: `type:${kind}` };
  if (base === 'timestamp' || base === 'enum') return { class: 'A', rule: `type:${kind}` };
  if (STRUCTURED_NAME.test(name)) return { class: 'A', rule: 'name:structured' };
  return { class: 'C', rule: 'default:digest' };
}

/** Visits every named property of `schema` (nested objects and array items) with its kind. */
export function walk(schema, visit) {
  if (!schema || typeof schema !== 'object') return;
  for (const [name, prop] of Object.entries(schema.properties ?? {})) {
    visit(name, schemaKind(prop));
    walk(prop, visit);
  }
  if (schema.items) walk(schema.items, visit);
  for (const key of ['oneOf', 'anyOf', 'allOf']) for (const s of schema[key] ?? []) walk(s, visit);
}

/** Builds the file content from a parsed catalog. */
export function build(catalog) {
  const kinds = new Map();
  for (const m of catalog.methods) {
    for (const schema of [m.request_schema, m.response_schema]) {
      walk(schema, (name, kind) => {
        // A name seen with several kinds keeps the first structured one (stable across catalog order).
        if (!kinds.has(name) || (kinds.get(name) === null && kind !== null)) kinds.set(name, kind);
      });
    }
  }
  const fields = Object.fromEntries(
    [...kinds.keys()].sort().map((n) => [n, classify(n, kinds.get(n))]),
  );
  return (
    JSON.stringify(
      {
        $comment:
          'Generated by scripts/dd/gen-log-fields.mjs from docs/contracts/catalog.json (observability.md §3). Do not edit; change the rules or the catalog.',
        version: 1,
        contract_hash: catalog.contract_hash,
        classes: {
          A: 'raw value allowed (enums, states, counts, timestamps, non-personal refs, ids, already-hashed values)',
          B: 'HMAC-SHA256(per-env key) first 16 hex, field name gets _hash',
          C: 'digest only {len, h} (h = SHA-256 first 8 hex); default for unknown fields',
          D: 'replaced by "[REDACTED]", no digest',
        },
        fields,
      },
      null,
      1,
    ) + '\n'
  );
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const text = build(JSON.parse(readFileSync(CATALOG, 'utf8')));
  const counts = Object.values(JSON.parse(text).fields).reduce(
    (a, f) => ({ ...a, [f.class]: (a[f.class] || 0) + 1 }),
    {},
  );
  if (process.argv.includes('--check')) {
    const same = existsSync(OUT) && readFileSync(OUT, 'utf8') === text;
    console.log(
      same
        ? `log-fields.json up to date (${JSON.stringify(counts)})`
        : 'log-fields.json is stale: run node scripts/dd/gen-log-fields.mjs',
    );
    process.exit(same ? 0 : 1);
  }
  writeFileSync(OUT, text);
  console.log(`wrote ${path.relative(root, OUT)} ${JSON.stringify(counts)}`);
}
