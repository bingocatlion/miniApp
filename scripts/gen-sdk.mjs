#!/usr/bin/env node
// Contract generator (f1). Single source: docs/detailed-design/api/catalog.md (+ _conventions/error-codes.md).
//   node scripts/gen-sdk.mjs          regenerate every output
//   node scripts/gen-sdk.mjs --check  fail if any output differs from what would be generated
import { readFileSync, writeFileSync, mkdirSync, existsSync } from 'node:fs';
import { dirname } from 'node:path';
import { loadCatalog } from './contract/parse-catalog.mjs';
import { buildCatalog, serialize, checkCatalogJson, CATALOG_JSON } from './contract/catalog-json.mjs';
import { loadErrorCodes, renderSdkErrorCodes, ERROR_CODES_JSON, SDK_ERROR_CODES } from './contract/error-codes.mjs';
import { buildPermissions, checkPermissions, appendixSkeleton, loadPermissions, PERMISSIONS_JSON } from './contract/permissions.mjs';
import { CATALOG_MD } from './contract/parse-catalog.mjs';
import { renderRust } from './contract/gen-rust.mjs';
import { renderCasbinSeeds } from './contract/gen-casbin.mjs';
import { renderOpenApi } from './contract/gen-openapi.mjs';
import { renderContractTest } from './contract/gen-contract-test.mjs';
import { renderConsoleWasm, renderSdkNamespace, renderSdkMod } from './contract/gen-sdk-rust.mjs';
import { renderTypes, renderNamespace, renderPermissions, renderErrorCodes, renderFallback, renderPermCodes } from './contract/gen-ts.mjs';
import { renderLocaleKeys } from './contract/gen-locale-keys.mjs';
import { loadSdkLocalErrors, renderSdkLocalErrorsRust, renderSdkLocalErrorsTs, renderSdkLocalMessagesTs, SDK_LOCAL_ERRORS_RUST } from './contract/sdk-local-errors.mjs';
import { renderFormRules } from './contract/gen-form-rules.mjs';
import { build as buildLogFields, LOG_FIELDS_JSON } from './dd/gen-log-fields.mjs';

export const RUST_GENERATED = 'crates/mp-contract/src/generated.rs';
export const OPENAPI_JSON = 'docs/contracts/openapi.json';
export const CONTRACT_TEST = 'crates/mp-contract/tests/catalog_contract_test.rs';
export const SDK_GEN_DIR = 'sdk/core/src/management/generated';
const CONSOLE_WASM_GEN_DIR = 'sdk/bindings-wasm/src/console_generated';
export const TS_GEN_DIR = 'sdk/console-sdk/src/generated';

/** Every generated file: path -> rendered text. Order is stable. */
export function renderAll() {
  const records = loadCatalog();
  const { doc } = buildCatalog(records);
  const errors = loadErrorCodes();
  const sdkLocal = loadSdkLocalErrors();
  // dev/tenant permission entries are hand-maintained in permissions.json (seeded from user-stories appendix A)
  const handwritten = loadPermissions() ?? appendixSkeleton();
  const permissions = buildPermissions(records, handwritten, readFileSync(CATALOG_MD, 'utf8').split('\n'), doc.contract_hash);
  return [
    [CATALOG_JSON, serialize(doc)],
    [LOG_FIELDS_JSON, buildLogFields(doc)],
    [ERROR_CODES_JSON, JSON.stringify({ contract_hash: doc.contract_hash, ...errors }, null, 2) + '\n'],
    [SDK_ERROR_CODES, renderSdkErrorCodes(errors)],
    [SDK_LOCAL_ERRORS_RUST, renderSdkLocalErrorsRust(sdkLocal)],
    [PERMISSIONS_JSON, JSON.stringify(permissions, null, 2) + '\n'],
    ['crates/mp-server/src/repository/casbin_catalog_generated.rs', renderCasbinSeeds(permissions)],
    [RUST_GENERATED, renderRust(doc)],
    [OPENAPI_JSON, JSON.stringify(renderOpenApi(doc, errors), null, 2) + '\n'],
    [CONTRACT_TEST, renderContractTest(doc)],
    [`${SDK_GEN_DIR}/mod.rs`, renderSdkMod(doc)],
    [`${SDK_GEN_DIR}/dev.rs`, renderSdkNamespace(doc, 'dev')],
    [`${SDK_GEN_DIR}/tenant.rs`, renderSdkNamespace(doc, 'tenant')],
    [`${SDK_GEN_DIR}/ops.rs`, renderSdkNamespace(doc, 'admin')],
    [`${CONSOLE_WASM_GEN_DIR}/dev.rs`, renderConsoleWasm(doc, 'dev')],
    [`${CONSOLE_WASM_GEN_DIR}/tenant.rs`, renderConsoleWasm(doc, 'tenant')],
    [`${CONSOLE_WASM_GEN_DIR}/ops.rs`, renderConsoleWasm(doc, 'admin')],
    [`${TS_GEN_DIR}/types.ts`, renderTypes(doc)],
    [`${TS_GEN_DIR}/dev.ts`, renderNamespace(doc, 'dev')],
    [`${TS_GEN_DIR}/tenant.ts`, renderNamespace(doc, 'tenant')],
    [`${TS_GEN_DIR}/ops.ts`, renderNamespace(doc, 'admin')],
    [`${TS_GEN_DIR}/permissions.ts`, renderPermissions(doc)],
    [`${TS_GEN_DIR}/error-codes.ts`, renderErrorCodes(doc, errors)],
    [`${TS_GEN_DIR}/local-error-codes.ts`, renderSdkLocalErrorsTs(sdkLocal)],
    ['sdk/console-sdk/src/fallback/management.ts', renderFallback(doc)],
    ['web/packages/shared/src/perm-codes.ts', renderPermCodes(doc)],
    ['web/packages/shared/src/form-rules.ts', renderFormRules(doc)],
    ['web/packages/locales/src/generated-keys.ts', renderLocaleKeys(doc, errors, sdkLocal.entries)],
    ['web/packages/locales/src/generated-sdk-errors.ts', renderSdkLocalMessagesTs(sdkLocal)],
  ];
}

function main() {
  const check = process.argv.includes('--check');
  if (check) {
    const problems = checkCatalogJson();
    const perms = loadPermissions();
    if (perms) problems.push(...checkPermissions(perms, loadCatalog()));
    for (const [path, text] of renderAll()) {
      if (path === CATALOG_JSON) continue; // covered by checkCatalogJson with id-level messages
      if (!existsSync(path)) problems.push(`${path}: 缺少生成物`);
      else if (readFileSync(path, 'utf8') !== text) problems.push(`${path}: 与生成结果不一致（手改或未重新生成）`);
    }
    for (const p of problems) console.error(p);
    if (problems.length) process.exit(1);
    console.log('全部生成物与单源一致');
    return;
  }
  for (const [path, text] of renderAll()) {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text);
    console.log(`wrote ${path}`);
  }
}

if (import.meta.url === `file://${process.argv[1]}`) main();
