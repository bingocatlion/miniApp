import { createConsoleSession } from '../packages/console-sdk-adapter/src/session.ts';
import { findApproval } from '../../sdk/console-sdk/src/vue/approval.ts';

/** Supplies stable request IDs to each brand-new database in the write matrix. */
function writeOptions(sequence) {
  return { requestId: '018f0000-0000-7000-8000-' + String(sequence).padStart(12, '0') };
}

/** Opens the same generated SDK and session adapter in either browser engine. */
async function open(config, mount, grant) {
  let access = grant.access_token;
  let refresh = grant.refresh_token;
  let loggedOut = 0;
  const clear = () => { access = refresh = null; };
  const client = await createConsoleSession({
    surface: config.surface, engine: config.engine, baseUrl: location.origin + '/' + mount,
    wasmAssetBase: location.origin + '/wasm/', getAccessToken: () => access, getRefreshToken: () => refresh,
    clear, saveRotation(tokens) { access = tokens.accessToken; refresh = tokens.refreshToken; },
    onLogout() { loggedOut++; clear(); }
  })();
  return { ...client, loggedOut: () => loggedOut };
}

/** Checks a real revision conflict, commit and replay through the selected SDK. */
async function runRevisionWrite(config, writer) {
  const update = config.surface === 'dev'
    ? (revision, options) => writer.api.apps.update(config.writeFixture.app, {
      name: 'Matrix updated', expected_revision: revision
    }, options)
    : (revision, options) => writer.api.reviews.decide(config.writeFixture.review, {
      decision: 'approve', checklist: { privacy_policy: true }, expected_revision: revision
    }, options);
  const conflict = await writer.flat(() => update(3, writeOptions(1)));
  const response = await writer.flat(() => update(4, writeOptions(2)));
  const replay = await writer.flat(() => update(4, writeOptions(2)));
  return { conflict, response, replay };
}

/** Submits, observes and executes a platform approval using two real operators. */
async function runApprovalWrite(config, requester, approver) {
  const request = () => requester.api.tenants.suspend(config.writeFixture.tenant, {
    reason: 'Console engine matrix'
  }, writeOptions(1));
  const submitted = await requester.flat(request);
  const approval = submitted.pendingApproval?.approval_id;
  if (!approval) return { submitted };
  const replay = await requester.flat(request);
  const signal = AbortSignal.timeout(5_000);
  const observe = () => findApproval(requester, approval, signal, () => true);
  const pending = await observe();
  const sameOperator = await requester.flat(() => requester.api.approvals.approve(approval, {}, writeOptions(2)));
  const decide = () => approver.api.approvals.approve(approval, {}, writeOptions(3));
  const executed = await approver.flat(decide);
  const executionReplay = await approver.flat(decide);
  const observed = await observe();
  return { submitted, replay, pending, sameOperator, executed, executionReplay, observed };
}

/** Runs isolation, refresh and revocation checks with credentials issued by two real instances. */
export async function runMatrixCell(config) {
  const primary = await open(config, 'primary', config.primary);
  const secondary = await open(config, 'secondary', config.secondary);
  const wrong = await open(config, 'wrong', config.otherAudience);
  const writer = config.writeGrant ? await open(config, 'writer', config.writeGrant) : primary;
  const approver = config.approverGrant ? await open(config, 'approver', config.approverGrant) : undefined;
  const read = (client, step, probe) => client.flat(() => client.api.auth.userInfo(undefined, { query: { step, probe } }));
  try {
    const warm = await Promise.all([read(primary, 'warm'), read(secondary, 'warm')]);
    const reads = Array.from({ length: 20 }, (_, probe) => read(primary, 'concurrent', probe));
    const independent = read(secondary, 'isolated');
    const [replays, isolated, rejected] = await Promise.all([Promise.all(reads), independent, read(wrong, 'audience')]);
    const engines = [primary, secondary, wrong].map(client => client.sdk.readiness().engine);
    const realtime = [primary, secondary, wrong].some(client => client.sdk.realtime !== undefined);
    const write = approver
      ? await runApprovalWrite(config, writer, approver)
      : await runRevisionWrite(config, writer);
    await primary.api.auth.logout({});
    const timeout = await secondary.flat(() => secondary.api.auth.logout({}, { timeoutMs: 500 }));
    const revoked = await read(primary, 'revoked');
    return {
      warm, replays, isolated, audienceCode: rejected.error?.code, revokedCode: revoked.error?.code,
      audienceLogouts: wrong.loggedOut(), revokedLogouts: primary.loggedOut(), timeoutCode: timeout.error?.code, engines, realtime,
      databases: await indexedDB.databases(), write
    };
  } finally {
    await Promise.all([...new Set([primary, secondary, wrong, writer, approver])].map(client => client?.sdk.dispose()));
  }
}
