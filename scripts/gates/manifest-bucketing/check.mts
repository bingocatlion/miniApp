import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

type Vector = { device_hash_hex: string; miniapp_id: string; bucket: number };
const fixture = JSON.parse(readFileSync(process.argv[2], 'utf8')) as {
  algorithm: string; seed: number; vectors: Vector[];
};
const p1 = 0x9e3779b185ebca87n;
const p2 = 0xc2b2ae3d27d4eb4fn;
const p3 = 0x165667b19e3779f9n;
const p4 = 0x85ebca77c2b2ae63n;

/** Applies unsigned 64-bit wrapping to the TypeScript reference calculation. */
const u64 = (value: bigint) => BigInt.asUintN(64, value);
const rotate = (value: bigint, shift: bigint) => u64((value << shift) | (value >> (64n - shift)));
const round = (prior: bigint, word: bigint) => u64(rotate(u64(prior + word * p2), 31n) * p1);

/** Checks seed-zero XXH64 for a 32-byte device digest and a 16-byte UUID. */
function bucket(device: string, app: string): number {
  assert.match(device, /^[0-9a-f]{64}$/);
  assert.match(app, /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/);
  const bytes = Buffer.from(device + app.replaceAll('-', ''), 'hex');
  const stripes = [u64(p1 + p2), p2, 0n, u64(-p1)]
    .map((initial, index) => round(initial, bytes.readBigUInt64LE(index * 8)));
  const shifts = [1n, 7n, 12n, 18n];
  let hash = u64(stripes.reduce((sum, stripe, index) => sum + rotate(stripe, shifts[index]), 0n));
  for (const stripe of stripes) {
    hash = u64((hash ^ round(0n, stripe)) * p1 + p4);
  }
  hash = u64(hash + 48n);
  for (const offset of [32, 40]) {
    const word = bytes.readBigUInt64LE(offset);
    hash = u64(rotate(hash ^ round(0n, word), 27n) * p1 + p4);
  }
  hash = u64((hash ^ (hash >> 33n)) * p2);
  hash = u64((hash ^ (hash >> 29n)) * p3);
  return Number((hash ^ (hash >> 32n)) % 100n);
}

assert.equal(fixture.algorithm, 'XXH64');
assert.equal(fixture.seed, 0);
assert.equal(fixture.vectors.length, 20);
for (const vector of fixture.vectors) {
  assert.equal(bucket(vector.device_hash_hex, vector.miniapp_id), vector.bucket, JSON.stringify(vector));
  process.stdout.write(`${vector.device_hash_hex}\t${vector.miniapp_id}\t${vector.bucket}\n`);
}
