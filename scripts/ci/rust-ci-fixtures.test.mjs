import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const source = readFileSync(new URL('../../.github/workflows/rust.yml', import.meta.url), 'utf8');

function job(name) {
  const section = source.split(`\n  ${name}:\n`)[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0];
  assert.ok(section, `rust.yml must define ${name}`);
  return section;
}

test('workspace tests and coverage provision the required test services', () => {
  assert.match(job('test-default'), /scripts\/migrate\/test-env\.sh run -- scripts\/test\/run-cargo-test-strict\.sh/);
  assert.match(job('coverage'), /scripts\/migrate\/test-env\.sh run -- cargo llvm-cov --workspace/);
});

test('G3 identity and distribution runs the shared local gate and archives its evidence', () => {
  const section = job('g3-identity-dist');
  assert.match(section, /bash scripts\/gates\/g3-identity-dist\.sh/);
  assert.match(section, /if: \$\{\{ !cancelled\(\) \}\}/);
  assert.match(section, /name: g3-identity-dist-report/);
  assert.match(section, /if-no-files-found: error/);
});

test('the IM runtime gate uses real NATS and Scylla fixtures for the full inventory', () => {
  const section = job('im-runtime-contracts');
  assert.match(section, /MP_TEST_ENV_NATS: ['"]1['"]/);
  assert.match(section, /MP_TEST_ENV_SCYLLA: ['"]1['"]/);
  assert.match(section, /node --test scripts\/test\/run-im-contracts\.test\.mjs/);
  assert.match(
    section,
    /scripts\/migrate\/test-env\.sh run -- bash -c 'node scripts\/test\/run-im-contracts\.mjs all && node scripts\/test\/run-im-contracts\.mjs compatibility'/,
  );
});

test('the IM feature combinations run RPC contracts and the default server excludes the protocol', () => {
  const section = job('test-features');
  for (const [name, features] of [
    ['im', 'im'],
    ['im-scylla', 'im,scylla-backend'],
    ['im-nats', 'im,mq-nats'],
  ]) {
    assert.match(section, new RegExp(`name: ${name}\\s+args: --features ${features}\\s+im_tests: true`));
  }
  assert.match(section, /if: matrix\.im_tests\s+env:[\s\S]*--test message_envelope_runtime_contract_test --test p2p_call_handler_test/);
  assert.match(section, /--test updates_write_storage_contract_test/);
  assert.match(section, /if: matrix\.name == 'default'\s+run: \|\s+deps=\$\(cargo tree --locked -p mp-server .*\)\s+if grep -Eq '\^mp-im\(-protocol\)\? '/);
});

test('the dedicated F5 gate runs the IM feature matrix and both strict runtime inventories', () => {
  const path = new URL('../../.github/workflows/im-g2.yml', import.meta.url);
  assert.ok(existsSync(path), 'the IM gate needs a workflow independent of the general Rust workflow');
  const gate = readFileSync(path, 'utf8');
  assert.match(gate, /branches: \[master, 'feature\/\*\*'\]/);
  assert.match(gate, /workflow_dispatch:/);
  for (const [name, features] of [
    ['im', 'im'],
    ['im-scylla', 'im,scylla-backend'],
    ['im-nats', 'im,mq-nats'],
  ]) {
    assert.match(gate, new RegExp(`name: ${name}\\s+args: --features ${features}\\s+im_tests: true`));
  }
  assert.match(gate, /name: default\s+args: ''/);
  assert.match(gate, /cargo check --locked -p mp-server --all-targets/);
  assert.match(gate, /if: matrix\.name == 'default'\s+run: \|\s+deps=\$\(cargo tree --locked -p mp-server .*\)\s+if grep -Eq '\^mp-im\(-protocol\)\? '/);
  for (const target of [
    'message_envelope_runtime_contract_test',
    'p2p_call_handler_test',
    'feature_disabled_codes_test',
    'updates_write_storage_contract_test',
  ]) {
    assert.ok(gate.includes(`--test ${target}`), `F5 gate must execute ${target}`);
  }
  assert.match(gate, /inventory: \[all, compatibility\]/);
  assert.match(gate, /MP_TEST_ENV_NATS: '1'/);
  assert.match(gate, /MP_TEST_ENV_SCYLLA: '1'/);
  assert.match(gate, /scripts\/migrate\/test-env\.sh run -- node scripts\/test\/run-im-contracts\.mjs "\$IM_INVENTORY"/);
});

test('the dedicated F5 gate covers shared wire and host startup changes with executable checks', () => {
  const gate = readFileSync(new URL('../../.github/workflows/im-g2.yml', import.meta.url), 'utf8');
  const pushPaths = gate.split('\n    paths:\n')[1]?.split('\n  workflow_dispatch:')[0] ?? '';
  for (const owner of [
    'Cargo.lock',
    'rust-toolchain.toml',
    'crates/mp-im/**',
    'crates/mp-im-protocol/**',
    'crates/mp-server/src/messaging/**',
    'crates/mp-server/src/im_bootstrap.rs',
    'crates/mp-server/src/im_bootstrap/**',
    'crates/mp-server/src/main.rs',
    'crates/mp-server/tests/im_*.rs',
    'scripts/test/im-host-dependency-boundary.sh',
  ]) {
    assert.ok(pushPaths.includes(`- '${owner}'`), `IM G2 must run when ${owner} changes`);
  }
  const shared = gate.split('\n  unit-contracts:\n')[1]?.split(/\n {2}[a-z][a-z0-9-]+:\n/)[0] ?? '';
  assert.match(shared, /cargo test --locked -p mp-im-protocol --no-default-features --features server --lib/);
  assert.match(shared, /services:\s+redis:\s+image: redis:7/);
  assert.match(shared, /MP_TEST_REDIS_URL: redis:\/\/127\.0\.0\.1:\$\{\{ job\.services\.redis\.ports\['6379'\] \}\}\/\s+run:/);
  assert.match(shared, /cargo test --locked -p mp-im --features gateway-bin,scylla-backend --tests -- --include-ignored/);
  assert.match(shared, /--bin mp-server messaging::message_ops_handlers::tests/);
  assert.match(shared, /--bin mp-server envelope_config_tests/);
  assert.match(shared, /bash scripts\/test\/im-host-dependency-boundary\.sh/);
});

test('changing a shared P2P certificate vector or its verifier triggers the independent IM gate', () => {
  const gate = readFileSync(new URL('../../.github/workflows/im-g2.yml', import.meta.url), 'utf8');
  const pushPaths = gate.split('\n    paths:\n')[1]?.split('\n  workflow_dispatch:')[0] ?? '';
  for (const component of [
    'crates/mp-kernel/src/device_certificate.rs',
    'crates/mp-server/tests/p2p_peer_certificate_postgres_contract_test.rs',
    'docs/contracts/fixtures/device-certificate-vectors.json',
  ]) {
    assert.ok(pushPaths.includes(`- '${component}'`), `IM G2 must run when ${component} changes`);
  }
  assert.match(gate, /--label im-p2p-postgres[\s\S]*--test p2p_peer_certificate_postgres_contract_test/);
});

test('the IM gate verifies SDK device issuer rejection with PostgreSQL', () => {
  const gate = readFileSync(new URL('../../.github/workflows/im-g2.yml', import.meta.url), 'utf8');
  const pushPaths = gate.split('\n    paths:\n')[1]?.split('\n  workflow_dispatch:')[0] ?? '';
  for (const sourcePath of [
    'sdk/core/src/error.rs',
    'sdk/core/src/im/session.rs',
    'sdk/core/src/p2p/certificate_identity.rs',
    'sdk/core/src/platform_http.rs',
  ]) {
    assert.ok(pushPaths.includes(`- '${sourcePath}'`), `IM G2 must run when ${sourcePath} changes`);
  }
  const step = gate.split('name: Run the SDK P2P issuer contract')[1]?.split('\n      - ')[0] ?? '';
  assert.match(step, /if: matrix\.name == 'im'/);
  assert.match(step, /scripts\/migrate\/test-env\.sh run -- scripts\/test\/run-cargo-test-strict\.sh/);
  assert.match(step, /--test im_platform_device_id_postgres_test -- --exact should_register_a_certified_p2p_endpoint_from_the_bound_sdk/);
});

test('the dedicated IM gate exercises canonical envelopes against PostgreSQL and Redis', () => {
  const gate = readFileSync(new URL('../../.github/workflows/im-g2.yml', import.meta.url), 'utf8');
  const pushPaths = gate.split('\n    paths:\n')[1]?.split('\n  workflow_dispatch:')[0] ?? '';
  for (const path of [
    'crates/mp-server/tests/message_envelope_*.rs',
    'crates/mp-server/tests/message_envelope_sync_postgres_test/**',
  ]) {
    assert.ok(pushPaths.includes(`- '${path}'`), `IM G2 must run when ${path} changes`);
  }
  const step = gate.split('name: Run the canonical IM envelope contracts')[1]?.split('\n      - ')[0] ?? '';
  assert.match(step, /if: matrix\.name == 'im'/);
  assert.match(step, /scripts\/migrate\/test-env\.sh run -- scripts\/test\/run-cargo-test-strict\.sh/);
  assert.match(step, /cargo test --locked -p mp-server --features im,redis-cache/);
  assert.match(step, /--test message_envelope_inbox_postgres_test --test message_envelope_sync_postgres_test/);
  assert.match(step, /-- --include-ignored --nocapture --test-threads=1/);
});

test('the IM PostgreSQL job prepares actual browser artifacts before including Web OAuth', () => {
  const gate = readFileSync(new URL('../../.github/workflows/im-g2.yml', import.meta.url), 'utf8');
  const prepare = gate.indexOf('bash sdk/scripts/prepare-web-auth-test.sh');
  const run = gate.indexOf('name: Run P2P and SDK OAuth contracts with PostgreSQL');
  assert.ok(prepare >= 0 && prepare < run, 'prepare the real Web host before running the PostgreSQL contracts');
  assert.match(gate, /playwright-core install --with-deps --only-shell chromium/);
  assert.match(gate, /--test sdk_authorize_postgres_contract_test --test surface_chains_test\s*\\\s*-- --include-ignored/);
  for (const name of ['MP_TEST_WASM_HOST_PKG', 'MP_TEST_DIMINA_DIST', 'MP_TEST_DIMINA_MITT', 'MP_TEST_DIMINA_APP']) {
    assert.ok(gate.includes(`${name}=`), `workflow must publish ${name} to the browser process`);
  }
});

test('the dedicated IM gate enforces and archives the Web bridge latency baseline', () => {
  const gate = readFileSync(new URL('../../.github/workflows/im-g2.yml', import.meta.url), 'utf8');
  const pushPaths = gate.split('\n    paths:\n')[1]?.split('\n  workflow_dispatch:')[0] ?? '';
  for (const sourcePath of ['sdk/platforms/web/**', 'sdk/tests/bridge-fixtures/**']) {
    assert.ok(pushPaths.includes(`- '${sourcePath}'`), `IM G2 must run when ${sourcePath} changes`);
  }
  const prepare = gate.indexOf('name: Prepare Chromium, WASM and Dimina for the OAuth contract');
  const measurement = gate.indexOf('name: Measure the Web bridge with Chromium');
  assert.ok(prepare >= 0 && measurement > prepare, 'the latency run must follow real browser fixture preparation');
  const step = gate.slice(measurement).split('\n      - ')[0];
  assert.match(step, /if: matrix\.name == 'im'/);
  assert.match(step, /MP_TEST_BRIDGE_PERF: '1'/);
  assert.match(step, /node --test --test-reporter=tap[\s\S]*sdk\/platforms\/web\/browser\/launch-contract\.mjs/);
  assert.match(step, /set -o pipefail/);
  assert.match(step, /grep -Fq '# BR-06 \{' "\$RUNNER_TEMP\/im-web-bridge-br06\.log"/);
  const upload = gate.split('name: Save the Web bridge latency report')[1]?.split('\n      - ')[0] ?? '';
  assert.match(upload, /actions\/upload-artifact@v4/);
  assert.match(upload, /path: \$\{\{ runner\.temp \}\}\/im-web-bridge-br06\.log/);
  assert.match(upload, /if-no-files-found: error/);
});

test('the platform device contract only links external gateway fixtures when Redis is enabled', () => {
  const url = new URL('../../crates/mp-server/tests/im_platform_device_id_postgres_test.rs', import.meta.url);
  const contract = readFileSync(url, 'utf8');
  assert.match(
    contract,
    /#\[cfg\(feature = "redis-cache"\)\]\s+#\[path = "im_platform_device_id_postgres_test\/standalone_process\.rs"\]\s+mod standalone_process;/,
  );
  assert.match(contract, /#\[cfg\(not\(feature = "redis-cache"\)\)\]\s+assert!\(\s+use_standalone\.is_none\(\) && packaged_backend\.is_none\(\)/);
});

test('native Scylla device token persistence is owned by the standalone IM crate', () => {
  const source = new URL('../../crates/mp-im/src/push/scylla_endpoints.rs', import.meta.url);
  assert.ok(existsSync(source), 'the Scylla endpoint backend must be in mp-im');
  const store = readFileSync(source, 'utf8');
  const host = readFileSync(new URL('../../crates/mp-server/src/repository/scylla_impl/device_token_endpoint.rs', import.meta.url), 'utf8');
  for (const operation of ['register_for_device', 'unregister', 'claim_due', 'mark_delivered']) {
    assert.match(store, new RegExp(`pub async fn ${operation}\\(`));
  }
  assert.match(host, /store: ScyllaDeviceTokenEndpoints/);
  assert.doesNotMatch(host, /query_unpaged|apply_lwt/);
});

test('the portable IM host excludes SDK OAuth and lets mp-miniapp own its application policy', () => {
  const host = readFileSync(new URL('../../crates/mp-server/src/surfaces/mod.rs', import.meta.url), 'utf8');
  const library = new URL('../../crates/mp-miniapp/src/sdk_oauth/postgres.rs', import.meta.url);
  const gated = host.match(/#\[cfg\(feature = "miniapp-sdk-oauth"\)\]\s*\{([^{}]*)\}/)?.[1];
  assert.ok(gated, 'OAuth mounts must have a miniapp-sdk-oauth feature guard');
  for (const route of ['sdk_authorize', 'sdk_token', 'sdk_token::userinfo', 'native_account']) {
    const mount = `${route}::mount(_cfg, scope_prefix);`;
    assert.equal(gated.split(mount).length, 2, `${route} must be mounted in the OAuth feature block`);
    assert.equal(host.split(mount).length, 2, `${route} must have exactly one mount`);
  }
  assert.match(host, /#\[cfg\(feature = "miniapp-sdk-oauth"\)\]\s*if surface == Surface::Open \{\s*sdk_token::authorizations::mount\(_cfg, scope_prefix\);/);
  assert.ok(existsSync(library), 'the small-program grant policy must live in mp-miniapp');
  assert.match(readFileSync(library, 'utf8'), /JOIN mp_release\.miniapp_host_binding/);
  const token = new URL('../../crates/mp-miniapp/src/sdk_oauth/token.rs', import.meta.url);
  assert.ok(existsSync(token), 'code redemption and refresh rotation must live in mp-miniapp');
  assert.match(readFileSync(token, 'utf8'), /FOR UPDATE OF f/);
});

test('app-bound IM process fixtures compile the checkout with MiniApp SDK OAuth', () => {
  const bundle = readFileSync(new URL('../test/im-host-source-bundle-test.sh', import.meta.url), 'utf8');
  const checkoutFeatures = bundle.match(/^    test_features=(\S+)$/m)?.[1].split(',');
  assert.ok(checkoutFeatures?.includes('miniapp-sdk-oauth'), 'bundle checkout fixture needs SDK grant routes');
  const scylla = source.split('- name: Verify bound platform IM with Scylla repositories\n')[1]?.split('\n  im-runtime-contracts:')[0];
  const scyllaFeatures = scylla?.match(/--features (\S+)\s+\\\n/)?.[1].split(',');
  assert.ok(scyllaFeatures?.includes('miniapp-sdk-oauth'), 'Scylla platform fixture needs SDK grant routes');
});

test('the dependency gate rejects edges between independently deployable profiles', () => {
  const directory = mkdtempSync(join(tmpdir(), 'miniapp-im-dependency-'));
  try {
    writeFileSync(join(directory, 'cargo'), `#!/usr/bin/env bash
case " $* " in
  *" -p mp-server -p mp-im "*)
    printf '%s\\n' 'mp-server v0.1.0' 'mp-im v0.1.0' 'mp-im-protocol v0.1.0' 'diesel v2.3.5' "$COMBINED_DEPENDENCY" ;;
  *" -p mp-im "*)
    printf '%s\\n' 'mp-im v0.1.0' 'mp-im-protocol v0.1.0' 'mp-migrations v0.1.0' "$GATEWAY_DEPENDENCY" ;;
  *" -p mp-miniapp --features sdk-oauth-postgres "*)
    printf '%s\\n' 'mp-miniapp v0.1.0' 'diesel v2.3.5' 'mp-dist v0.1.0' "$MINIAPP_OAUTH_DEPENDENCY" ;;
  *" -p mp-miniapp "*)
    printf '%s\\n' 'mp-miniapp v0.1.0' 'mp-dist v0.1.0' ;;
  *" -p mp-server --no-default-features --features miniapp-distribution,miniapp-sdk-oauth "*)
    printf '%s\\n' 'mp-server v0.1.0' 'mp-miniapp v0.1.0' 'mp-dist v0.1.0' "$MINIAPP_SERVER_DEPENDENCY" ;;
  *" -p mp-server --no-default-features "*)
    printf '%s\\n' 'mp-server v0.1.0' 'mp-im v0.1.0' 'mp-im-protocol v0.1.0' 'diesel v2.3.5' "$HOST_DEPENDENCY" ;;
  *" -p mp-server "*)
    printf '%s\\n' 'mp-server v0.1.0' 'mp-miniapp v0.1.0' 'mp-dist v0.1.0' ;;
  *) exit 9 ;;
esac
`, { mode: 0o700 });
    const gate = fileURLToPath(new URL('../test/im-host-dependency-boundary.sh', import.meta.url));
    const run = (edge = {}) => spawnSync('bash', [gate], {
      env: {
        ...process.env,
        PATH: `${directory}${delimiter}${process.env.PATH}`,
        HOST_DEPENDENCY: '',
        GATEWAY_DEPENDENCY: '',
        COMBINED_DEPENDENCY: '',
        MINIAPP_SERVER_DEPENDENCY: '',
        MINIAPP_OAUTH_DEPENDENCY: '',
        ...edge,
      },
      encoding: 'utf8',
    });
    const clean = run();
    assert.equal(clean.status, 0, clean.stderr);
    for (const [edge, expected] of [
      [{ HOST_DEPENDENCY: 'mp-sdk-core v0.1.0' }, /IM PostgreSQL host/],
      [{ GATEWAY_DEPENDENCY: 'mp-server v0.1.0' }, /standalone IM gateway/],
      [{ GATEWAY_DEPENDENCY: 'mp-miniapp-protocol v0.1.0' }, /standalone IM gateway/],
      [{ COMBINED_DEPENDENCY: 'mp-sdk-core v0.1.0' }, /combined IM workspace/],
      [{ MINIAPP_SERVER_DEPENDENCY: 'mp-im v0.1.0' }, /standalone miniapp platform/],
      [{ MINIAPP_SERVER_DEPENDENCY: 'mp-im-protocol v0.1.0' }, /standalone miniapp platform/],
      [{ MINIAPP_OAUTH_DEPENDENCY: 'mp-im-protocol v0.1.0' }, /miniapp business library/],
    ]) {
      const result = run(edge);
      assert.equal(result.status, 1, `unexpected exit for ${JSON.stringify(edge)}: ${result.stderr}`);
      assert.match(result.stderr, expected);
    }
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test('the IM feature gate runs device readiness, peer certificate and mailbox contracts on PostgreSQL', () => {
  const section = job('test-features');
  assert.match(section, /name: Run IM PostgreSQL contracts\s+if: matrix\.name == 'im'/);
  assert.match(section, /scripts\/migrate\/test-env\.sh run -- scripts\/test\/run-cargo-test-strict\.sh --label im-p2p-postgres/);
  assert.match(section, /--test p2p_peer_certificate_postgres_contract_test --test p2p_mailbox_postgres_test/);
  assert.match(section, /--test cluster_redis_runtime_contract_test/);
  assert.match(
    section,
    /--label im-p2p-postgres[\s\S]*--test im_platform_device_id_postgres_test[\s\S]*-- --nocapture --test-threads=1/,
  );
});

test('the independent IM crate exercises the in-memory and Redis cluster registries', () => {
  const section = job('test-features');
  assert.match(section, /cargo test --locked -p mp-im --features server\n/);
  assert.match(section, /--label im-cluster-redis[\s\S]*cargo test --locked -p mp-im --features postgres,redis-cache -- --include-ignored/);
});

test('the Scylla feature job runs the independent IM storage contracts', () => {
  const section = job('test-features');
  assert.match(section, /if: matrix\.name == 'im-scylla'\s+run: cargo test --locked -p mp-im --features scylla-backend/);
});

test('Updates configuration and storage migration are owned by the independent IM crate', () => {
  const shared = readFileSync(new URL('../../crates/mp-im/src/updates/mod.rs', import.meta.url), 'utf8');
  const host = readFileSync(new URL('../../crates/mp-server/src/updates/mod.rs', import.meta.url), 'utf8');
  for (const module of ['config_center', 'migration']) {
    assert.match(shared, new RegExp(`^pub mod ${module};$`, 'm'));
    assert.doesNotMatch(host, new RegExp(`^pub mod ${module};$`, 'm'));
    assert.match(host, new RegExp(`^pub use mp_im::updates::\\{[^\\n]*\\b${module}\\b[^\\n]*\\};$`, 'm'));
  }
});

test('analytics parity provisions both stores and runs strict integration contracts', () => {
  const section = job('analytics-parity');
  assert.match(section, /docker compose --profile analytics up -d --wait .*clickhouse/);
  assert.match(section, /scripts\/migrate\/test-env\.sh run -- scripts\/test\/run-cargo-test-strict\.sh/);
  assert.match(section, /--features analytics-duckdb,analytics-clickhouse/);
  for (const target of [
    'analytics_backend_parity_contract_test',
    'analytics_clickhouse_schema_test',
    'analytics_flusher_contract_test',
    'analytics_outbox_postgres_contract_test',
    'analytics_runtime_contract_test',
  ]) {
    assert.ok(section.includes(`--test ${target}`), `missing ${target}`);
  }
  assert.match(section, /if: always\(\)\s+run: docker compose --profile analytics down --volumes/);
});

test('the full feature matrix denies Clippy warnings', () => {
  const section = job('test-features');
  assert.match(section, /name: all\s+args: --all-features/);
  assert.match(section, /if: matrix\.name == 'all'\s+run: cargo clippy --locked -p mp-server --all-features -- -D warnings/);
});
