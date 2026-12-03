import { effectScope, watch } from 'vue';
import { isConsoleSdkError } from '../../sdk/console-sdk/dist/index.js';
import { createConsoleSession } from '../packages/console-sdk-adapter/src/session.ts';
import { useMutation } from '../packages/console-sdk-adapter/src/vue/mutation.ts';

/** Copies the SDK error contract, excluding only host-specific stack and underlying fetch exception. */
function errorFields(error) {
  if (!isConsoleSdkError(error)) throw error;
  const { name, code, message, errorKey, retryable, retryClass, requestId, details, httpStatus, retryAfterMs } = error;
  return { name, code, message, errorKey, retryable, retryClass, requestId, details, httpStatus, retryAfterMs };
}

/** Records a contract result while allowing the caller to assert on errors as data. */
async function outcome(call) {
  try {
    return { data: await call() };
  } catch (error) {
    return { error: errorFields(error) };
  }
}

/** Uses a cataloged write on each surface, with a path argument that requires escaping. */
function mutate(surface, api, query, options) {
  const body = { expected_revision: 1, reason: 'fixture' };
  const opts = { ...options, query: { step: query } };
  if (surface === 'dev') return api.apps.update('ref/a b', body, opts);
  if (surface === 'tenant') return api.reviews.decide('ref/a b', body, opts);
  return api.tenants.suspend('ref/a b', body, opts);
}

/** Records logout and dialog effects through the real console adapter. */
async function openSession(config, target, bearer, onRefresh) {
  let access = bearer;
  let refresh = config.surface + '-refresh';
  const clear = () => { access = refresh = null; };
  const effects = [];
  const events = [];
  const dismissed = Promise.withResolvers();
  const loggedOut = Promise.withResolvers();
  const client = await createConsoleSession({
    surface: config.surface,
    baseUrl: target,
    locale: 'en-US',
    tenantId: 'fixture-tenant',
    engine: config.engine,
    wasmAssetBase: config.primary + '/wasm/',
    getAccessToken: () => access,
    getRefreshToken: () => refresh,
    clear,
    saveRotation(tokens) {
      access = tokens.accessToken;
      refresh = tokens.refreshToken;
    },
    logger: {
      debug() {}, warn() {}, error() {},
      info(name) { if (name === 'console_sdk.refresh_join') onRefresh?.(); }
    },
    onEvent(event) { events.push(event.name); },
    onLogout() {
      effects.push('logout');
      clear();
      loggedOut.resolve();
    },
    onModalLogout(error) {
      effects.push('dialog:' + error.code);
      return dismissed.promise;
    }
  })();
  return { ...client, effects, events, dismissed, loggedOut };
}

/** Runs concurrent expired requests while a second gateway completes without waiting for their refresh. */
async function runRefresh(primary, secondary, refreshing) {
  const read = (client, step, probe) => client.api.auth.userInfo(undefined, { query: { step, probe } });
  await Promise.all([read(primary, 'warm'), read(secondary, 'warm')]);
  const reads = Array.from({ length: 20 }, (_, index) => read(primary, 'concurrent', index));
  const isolated = refreshing.then(() => read(secondary, 'isolated'));
  const [replies, independent] = await Promise.all([Promise.all(reads), isolated]);
  return { replies, independent, state: primary.sdk.readiness().management };
}

/** Waits for the real approval poll and ends the scope if the terminal state never arrives. */
async function approvalState(mutation) {
  const executed = Promise.withResolvers();
  const stop = watch(mutation.state, state => { if (state === 'executed') executed.resolve(); });
  const timer = setTimeout(() => executed.reject(new Error('Approval polling did not reach executed')), 22_000);
  try {
    await executed.promise;
    return { state: mutation.state.value, approval: mutation.approval.value };
  } finally {
    stop();
    clearTimeout(timer);
  }
}

/** Exercises both revision conflict and ops approval through the same Vue controls used by the consoles. */
async function runMutationControls(session, surface) {
  const scope = effectScope();
  try {
    let contract;
    const mutation = scope.run(() => useMutation(async (api, step, options) => {
      try {
        const data = await mutate(surface, api, step, options);
        contract = { data };
        return data;
      } catch (error) {
        contract = { error: errorFields(error) };
        throw error;
      }
    }, { sdk: async () => session, hasAuth: () => true }));
    const conflict = await mutation.run('conflict');
    const states = { conflict: { result: conflict, contract, state: mutation.state.value } };
    if (surface === 'ops') {
      const result = await mutation.run('approval');
      const state = mutation.state.value;
      if (state !== 'awaiting_approval') throw new Error('Second approval was not scheduled: ' + state);
      states.approval = { result, contract, state, final: await approvalState(mutation) };
    }
    return states;
  } finally {
    scope.stop();
  }
}

/** Exercises the silent, modal and no-logout status paths without sharing session state. */
async function runLogoutCases(config, open) {
  const results = {};
  for (const code of [1102, 1200, 1301, 1303, 1100, 1101]) {
    const client = await open(config.primary + '/status-' + code, config.surface + '-status-' + code);
    let contract;
    const result = await client.flat(() => client.api.auth.userInfo().catch(error => {
      contract = errorFields(error);
      throw error;
    }));
    const beforeDismiss = [...client.effects];
    if ([1200, 1301, 1303].includes(code) && beforeDismiss.includes('dialog:' + code)) {
      client.dismissed.resolve();
      await client.loggedOut.promise;
    }
    results[code] = { result, contract, beforeDismiss, after: [...client.effects], events: client.events, state: client.sdk.readiness().management };
  }
  return results;
}

/** Runs the same application calls against Node TS or Chrome WASM. */
export async function runScenario(config) {
  const clients = [];
  async function open(target, bearer, onRefresh) {
    const client = await openSession(config, target, bearer, onRefresh);
    clients.push(client);
    return client;
  }
  try {
    const refresh = Promise.withResolvers();
    const primary = await open(config.primary + '/primary', config.surface + '-expired', refresh.resolve);
    const secondary = await open(config.secondary + '/secondary', config.surface + '-independent');
    const reads = await runRefresh(primary, secondary, refresh.promise);
    const retry = await mutate(config.surface, primary.api, 'retry');
    const timedOut = await outcome(() => mutate(config.surface, primary.api, 'timeout', { timeoutMs: 300 }));
    if (timedOut.error?.code !== 9002) throw new Error('The write did not report timeout');
    const explicit = await mutate(config.surface, primary.api, 'timeout', { requestId: timedOut.error.requestId });
    const controls = await runMutationControls(primary, config.surface);
    const wrongAudience = await open(config.primary + '/audience', config.surface === 'tenant' ? 'dev-audience' : 'tenant-audience');
    const audience = await outcome(() => mutate(config.surface, wrongAudience.api, 'audience'));
    const logout = await runLogoutCases(config, open);
    return JSON.parse(JSON.stringify({
      reads, retry, timedOut, explicit, controls, audience, logout,
      engines: clients.map(client => client.sdk.readiness().engine),
      realtime: clients.some(client => client.sdk.realtime !== undefined),
      databases: (await globalThis.indexedDB?.databases()) ?? []
    }));
  } finally {
    await Promise.all(clients.map(client => client.sdk.dispose()));
  }
}
