import { afterEach, expect, it, vi } from 'vitest';
import type { BrowserCallDeviceKey } from './browserCallDeviceKey';
import type { BrowserCallKeyDirectory, CallDeviceKeyStatement } from './browserCallDeviceKeyProof';
import { createStandaloneBrowserCallCipher } from './browserStandaloneCallCipher';

const owner = { appId: '7', userId: '9007199254740993', deviceRef: 'dev_9007199254740995',
  deviceKeyRef: 'mp_dk_00000000000000000000000004' };
const now = 1_800_000_000;

/** Runs the cipher against a shared state representing one durable public key directory. */
function fixture() {
  let current: CallDeviceKeyStatement | null = null;
  const lifetime = new AbortController();
  const publicKey = new Uint8Array(32).fill(19);
  const local: BrowserCallDeviceKey = { publicKey, deriveBits: vi.fn(), sealTo: vi.fn(), openFrom: vi.fn(),
    prove: vi.fn(async (revision, expiresAt) => ({ owner, revision, expiresAt, publicKey, signature: new Uint8Array(64) })) };
  const directory = {
    get: vi.fn(async () => current),
    ownRevision: vi.fn(async () => current?.revision ?? '0'),
    authorizationExpiresAt: vi.fn(async () => new Date((now + 3_600) * 1_000).toISOString()),
    publish: vi.fn<BrowserCallKeyDirectory['publish']>(async (statement) => {
      current = statement;
      return { revision: statement.revision, replayed: false };
    }),
  };
  const load = vi.fn(async () => local);
  return { directory, lifetime, local, load,
    create: () => createStandaloneBrowserCallCipher(owner, lifetime.signal, load, directory)! };
}

afterEach(() => vi.restoreAllMocks());

it('should start after the last revision, reconcile a lost receipt and reuse the live publication', async () => {
  const clock = vi.spyOn(Date, 'now').mockReturnValue(now * 1_000);
  const { create, directory, lifetime, local } = fixture();
  directory.ownRevision.mockResolvedValueOnce('9007199254740995');
  const commit = directory.publish.getMockImplementation()!;
  directory.publish.mockImplementationOnce(async (statement) => {
    await commit(statement);
    throw new Error('response lost after commit');
  });
  const cipher = create();
  await Promise.all([cipher.prepare!(), cipher.prepare!()]);
  expect(local.prove).toHaveBeenCalledExactlyOnceWith('9007199254740996', `${now + 600}`);
  expect(directory.publish).toHaveBeenCalledOnce();
  expect(directory.get).toHaveBeenLastCalledWith(owner.userId, '9007199254740995');
  await create().prepare!();
  expect(directory.publish).toHaveBeenCalledOnce();

  clock.mockReturnValue((now + 520) * 1_000);
  directory.authorizationExpiresAt.mockResolvedValueOnce(new Date((now + 850) * 1_000).toISOString());
  await cipher.prepare!();
  expect(local.prove).toHaveBeenLastCalledWith('9007199254740997', `${now + 850}`);
  expect(directory.publish).toHaveBeenCalledTimes(2);
  clock.mockReturnValue((now + 750) * 1_000);
  directory.authorizationExpiresAt.mockResolvedValueOnce(new Date((now + 850) * 1_000).toISOString());
  await cipher.prepare!();
  expect(directory.publish).toHaveBeenCalledTimes(2);
  lifetime.abort();
  await expect(cipher.prepare!()).rejects.toHaveProperty('name', 'AbortError');
  expect(directory.publish).toHaveBeenCalledTimes(2);
});
