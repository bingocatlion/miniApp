import { spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

const nativeTargets = [
  'im_alignment_repository_postgres_contract_test',
  'im_send_atomic_postgres_test',
  'im_send_media_channel_postgres_test',
  'im_tenant_scope_postgres_contract_test',
  'updates_async_difference_test',
  'updates_postgres_migration_contract_test',
  'updates_postgres_runtime_test',
  'updates_redis_seq_queue_lifecycle_test',
  'updates_shared_mq_two_node_test',
  'updates_store_parity_contract_test',
  'push_bridge_delivery_test',
  'push_observability_runtime_test',
  'external_push_native_repository_contract_test',
  'admin_device_token_repository_contract_test',
  'device_token_endpoint_outbox_postgres_nats_contract_test',
  'device_token_endpoint_repository_factory_contract_test',
  'device_token_endpoint_repository_postgres_contract_test',
  'device_token_endpoint_sql_schema_contract_test',
  'device_token_repository_factory_contract_test',
  'messages_received_queue_handler_test',
  'dialog_repository_postgres_contract_test',
];

const scyllaTargets = [
  'im_message_visibility_scylla_contract_test',
  'updates_scylla_runtime_test',
  'device_token_endpoint_repository_scylla_contract_test',
  'device_token_wire2_scylla_contract_test',
];

const compatibilityTargets = [
  'authorization_policy_cluster_invalidation_contract_test',
  'authorization_policy_event_nats_two_node_contract_test',
  'authorization_policy_event_outbox_dispatcher_contract_test',
  'authorization_policy_event_outbox_factory_postgres_contract_test',
  'authorization_policy_expiry_dispatcher_contract_test',
  'authorization_policy_repository_postgres_contract_test',
  'authorization_policy_repository_scylla_contract_test',
  'file_v5_protocol_rpc_test',
  'moderation_report_outbox_postgres_nats_two_node_contract_test',
  'protocol_id_allocator_scylla_contract_test',
  'protocol_message_migration_contract_test',
  'protocol_server_scylla_repair_dispatcher_test',
  'rpc_stub_inventory_contract_test',
];

/** Selects the f5 migration inventory for the supplied test services. */
export function imContractTargets(mode) {
  if (mode === 'all') return [...nativeTargets, ...scyllaTargets];
  if (mode === 'native') return [...nativeTargets];
  if (mode === 'compatibility') return [...compatibilityTargets];
  throw new Error('Usage: node scripts/test/run-im-contracts.mjs [all|native|compatibility]');
}

/** Counts nonempty target runs with every case executed, including opted-in cases. */
export function summarizeImContracts(output, targets) {
  const results = new Map();
  let target;
  for (const line of output.split('\n')) {
    const running = line.match(/^\s*Running tests\/([a-z0-9_]+)\.rs \(/);
    if (running) target = running[1];
    const summary = line.match(
      /^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; \d+ measured; (\d+) filtered out;/,
    );
    if (target && summary) {
      // A restart contract prints a child summary before the suite's final summary.
      const [, status, passed, failed, ignored, filtered] = summary;
      results.set(target, status === 'ok' && Number(passed) > 0
        && Number(failed) + Number(ignored) + Number(filtered) === 0);
    }
  }
  const unverified = targets.filter((name) => results.get(name) !== true);
  return { passed: targets.length - unverified.length, unverified };
}

/** Rejects missing fixture addresses before the Rust tests can return early. */
function testEnvironment(mode) {
  const env = { ...process.env };
  const required = ['DATABASE_URL', 'REDIS_URL', 'MP_TEST_NATS_URL'];
  if (mode !== 'native') required.push('SCYLLA_CONTACT_POINTS', 'SCYLLA_KEYSPACE');
  for (const key of required) {
    if (!env[key]?.trim()) throw new Error(`Missing test fixture environment variable ${key}`);
  }
  env.TEST_DATABASE_URL = env.DATABASE_URL;
  env.UPDATES_POSTGRES_URL = env.DATABASE_URL;
  env.UPDATES_REDIS_URL = env.REDIS_URL;
  env.MP_TEST_REDIS_URL ||= env.REDIS_URL;
  if (mode !== 'native') {
    env.UPDATES_SCYLLA_CONTACT_POINTS = env.SCYLLA_CONTACT_POINTS;
    env.UPDATES_SCYLLA_KEYSPACE = env.SCYLLA_KEYSPACE;
    env.STORAGE_PARITY_SCYLLA_REQUIRED = '1';
  }
  if (mode === 'compatibility') {
    env.EVENT_BUS_NATS_URL = env.MP_TEST_NATS_URL;
    env.AUTHORIZATION_POLICY_POSTGRES_REQUIRED = '1';
    env.AUTHORIZATION_POLICY_SCYLLA_REQUIRED = '1';
    env.PROTOCOL_ID_ALLOCATOR_SCYLLA_REQUIRED = '1';
    env.PROTOCOL_SERVER_SCYLLA_REQUIRED = '1';
  }
  return env;
}

/** Runs the inventory and emits the matching target count for gate reports. */
function runContracts(mode) {
  const targets = imContractTargets(mode);
  const env = testEnvironment(mode);
  const features = mode === 'native' ? 'im,redis-cache,mq-nats' : 'im,redis-cache,mq-nats,scylla-backend';
  const child = spawnSync('scripts/test/run-cargo-test-strict.sh', [
    '--label', `f5-im-contracts-${mode}`,
    '--skip-pattern', 'Skipping|skipping (real|PostgreSQL|Scylla)|skip real .*test:|skip: SCYLLA_',
    '--', 'cargo', 'test', '--locked', '-p', 'mp-server', '--color', 'never',
    '--features', features, '--no-fail-fast',
    ...targets.flatMap((name) => ['--test', name]),
    '--', '--include-ignored', '--nocapture', '--test-threads=1',
  ], { cwd: new URL('../../', import.meta.url), env, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 });
  if (child.error) throw child.error;
  process.stdout.write(child.stdout);
  process.stderr.write(child.stderr);
  if (child.status !== 0) return child.status ?? 1;
  const { passed, unverified } = summarizeImContracts(child.stdout, targets);
  console.log(`${passed}/${targets.length} passed`);
  for (const name of unverified) console.error(`Unverified IM test target ${name}`);
  return unverified.length === 0 ? 0 : 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    process.exitCode = runContracts(process.argv[2] ?? 'all');
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
