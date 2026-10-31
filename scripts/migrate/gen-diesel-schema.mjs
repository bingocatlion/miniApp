#!/usr/bin/env node
// Assemble crates/mp-server/src/schema.rs and schema_im.rs from `diesel print-schema` output (f2 task 6.15).
//
//   node scripts/migrate/gen-diesel-schema.mjs <dir with public.rs, ab_im.rs, mp_*.rs>
//
// Normally run through scripts/migrate/gen-diesel-schema.sh. Layout:
// - schema.rs: public tables flattened (paths stay `crate::schema::users`), one `pub mod mp_<domain>` per domain
//   schema as printed, and under feature `im` a re-export of schema_im plus the cross-schema joinable! /
//   allow_tables_to_appear_in_same_query! that need both groups.
// - schema_im.rs: ab_im tables flattened (feature `im` only), plus the hand-written `dialogs` table.
// Tables keep their schema qualifier (`public.users`, `ab_im.messages`), so queries do not depend on search_path.
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const SRC = join(ROOT, 'crates/mp-server/src');

/** Body of the single top-level `pub mod <name> { ... }`, de-indented by 4 spaces. */
export function unwrapModule(text, name) {
  const lines = text.replace(/^\/\/ @generated.*\n/gm, '').split('\n');
  const start = lines.findIndex((l) => l === `pub mod ${name} {`);
  if (start < 0) throw new Error(`pub mod ${name} not found`);
  let end = lines.length - 1;
  while (end > start && lines[end].trim() !== '}') end -= 1;
  return lines
    .slice(start + 1, end)
    .map((l) => (l.startsWith('    ') ? l.slice(4) : l))
    .join('\n')
    .trim();
}

/** Removes the allow_tables_to_appear_in_same_query! block; returns [body, table names]. */
export function takeAllowTables(body) {
  const re = /diesel::allow_tables_to_appear_in_same_query!\(([\s\S]*?)\);\n?/;
  const m = body.match(re);
  const tables = m ? m[1].split(',').map((t) => t.trim()).filter(Boolean) : [];
  return [body.replace(re, '').trim(), tables];
}

/** Table names declared by table! macros (schema qualifier dropped). */
export function tableNames(body) {
  return [...body.matchAll(/diesel::table! \{\n\s+(?:\w+\.)?(\w+) \(/g)].map((m) => m[1]);
}

/** Adds the im sql types to public's sql_types module (paths `crate::schema::sql_types::X` keep working). */
export function extendSqlTypes(body) {
  const marker = 'pub mod sql_types {';
  const reexport = '    #[cfg(feature = "im")]\n    pub use crate::schema_im::sql_types::*;\n';
  if (!body.includes(marker)) return `${marker}\n${reexport}}\n\n${body}`;
  const at = body.indexOf(marker) + marker.length + 1;
  return body.slice(0, at) + reexport + '\n' + body.slice(at);
}

// ab_im.dialogs: no primary key in the database (upstream); diesel identity = the unique owner identity
// (app_id, owner_user_id, peer_type, peer_id) of uq_dialogs_owner_identity (live rows).
const DIALOGS = `// ab_im.dialogs: no primary key in the database (upstream); diesel identity = the unique owner identity
// (app_id, owner_user_id, peer_type, peer_id) of uq_dialogs_owner_identity (live rows). Hand-written.
diesel::table! {
    ab_im.dialogs (app_id, owner_user_id, peer_type, peer_id) {
        app_id -> Int8,
        owner_user_id -> Int8,
        #[max_length = 20]
        peer_type -> Varchar,
        peer_id -> Int8,
        top_message -> Int8,
        read_inbox_max -> Int8,
        unread_count -> Int4,
        pts -> Int8,
        folder_id -> Int4,
        pinned_order -> Nullable<Int4>,
        notify_settings -> Nullable<Jsonb>,
        notify_settings_from -> Nullable<Int8>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        deleted_at -> Nullable<Timestamptz>,
        tenant_id -> Uuid,
    }
}`;

// Tables of im-legacy-keep code (docs/migration/im-legacy-keep.md) that ADR-0007 does not build. They exist only so
// that code compiles until f5 task 1.4 deletes it; any query against them fails at runtime.
const LEGACY_SHIMS = `// ---- not built (ADR-0007): compile shims for im-legacy-keep code, deleted by f5 task 1.4 ----
diesel::table! {
    ab_im.matchmaking (id) {
        id -> Int8,
        #[max_length = 255]
        title -> Varchar,
        #[max_length = 100]
        game -> Varchar,
        #[max_length = 100]
        mode -> Nullable<Varchar>,
        #[max_length = 100]
        rank -> Nullable<Varchar>,
        start_time -> Nullable<Timestamptz>,
        total_seats -> Int4,
        filled_seats -> Int4,
        chat_id -> Int8,
        message_id -> Int8,
        #[max_length = 32]
        status -> Varchar,
        creator_id -> Int8,
        template_id -> Nullable<Int8>,
        metadata -> Nullable<Jsonb>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        app_id -> Int8,
    }
}

diesel::table! {
    ab_im.matchmaking_templates (id) {
        id -> Int8,
        #[max_length = 255]
        title -> Varchar,
        #[max_length = 100]
        game -> Varchar,
        #[max_length = 100]
        mode -> Nullable<Varchar>,
        #[max_length = 100]
        rank -> Nullable<Varchar>,
        total_seats -> Int4,
        enabled -> Bool,
        source_matchmaking_id -> Nullable<Int8>,
        metadata -> Nullable<Jsonb>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        app_id -> Int8,
    }
}`;
const LEGACY_SHIM_TABLES = ['matchmaking', 'matchmaking_templates'];

// Foreign keys from ab_im to public tables: diesel prints joinable! only within one schema.
const CROSS_JOINABLE = [
  ['documents', 'files', 'file_id'],
  ['documents', 'users', 'creator_id'],
  ['moderation_keywords', 'tenants', 'tenant_id'],
  ['moderation_reports', 'tenants', 'tenant_id'],
];

const HEADER = (what) => `// @generated by scripts/migrate/gen-diesel-schema.sh from db/migrations (f2 task 6.15). Do not edit by hand.
// ${what}
`;

function allowTables(names) {
  return `diesel::allow_tables_to_appear_in_same_query!(\n${names.map((n) => `    ${n},`).join('\n')}\n);`;
}

export function assemble(dir) {
  const files = readdirSync(dir).filter((f) => f.endsWith('.rs')).sort();
  const read = (f) => readFileSync(join(dir, f), 'utf8');

  const [publicBody, publicTables] = takeAllowTables(unwrapModule(read('public.rs'), 'public'));
  const [imBody] = takeAllowTables(unwrapModule(read('ab_im.rs'), 'ab_im'));
  const imTables = [...tableNames(imBody), 'dialogs', ...LEGACY_SHIM_TABLES].sort();
  const crossJoinable = CROSS_JOINABLE.filter(([a, b]) => imTables.includes(a) && publicTables.includes(b));

  const domainModules = files
    .filter((f) => f.startsWith('mp_'))
    .map((f) => read(f).replace(/^\/\/ @generated.*\n/gm, '').trim());

  const schema = [
    HEADER('public tables (db/migrations/core 0001_legacy_base), mp_* domain schemas, and the im bridge.'),
    extendSqlTypes(publicBody),
    '',
    '#[cfg(not(feature = "im"))]',
    allowTables(publicTables),
    '',
    ...domainModules.flatMap((m) => [m, '']),
    '// ---- im bridge: ab_im tables (schema_im.rs) are reachable as crate::schema::<table> ----',
    '#[cfg(feature = "im")]',
    'pub use crate::schema_im::*;',
    '',
    ...crossJoinable.flatMap(([a, b, col]) => ['#[cfg(feature = "im")]', `diesel::joinable!(${a} -> ${b} (${col}));`]),
    '',
    '#[cfg(feature = "im")]',
    allowTables([...publicTables, ...imTables]),
    '',
  ].join('\n');

  const schemaIm = [
    HEADER('ab_im tables (db/migrations/im, ADR-0007); compiled with feature `im` only.'),
    imBody,
    '',
    DIALOGS,
    '',
    LEGACY_SHIMS,
    '',
  ].join('\n');

  return { schema, schemaIm, counts: { public: publicTables.length, im: imTables.length, domains: domainModules.length } };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const dir = process.argv[2];
  if (!dir) {
    console.error('usage: gen-diesel-schema.mjs <print-schema output dir>');
    process.exit(2);
  }
  const { schema, schemaIm, counts } = assemble(dir);
  writeFileSync(join(SRC, 'schema.rs'), schema);
  writeFileSync(join(SRC, 'schema_im.rs'), schemaIm);
  console.log(`schema.rs: ${counts.public} public tables, ${counts.domains} domain schemas; schema_im.rs: ${counts.im} tables`);
}
