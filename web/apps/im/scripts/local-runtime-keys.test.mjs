import assert from 'node:assert/strict';
import { createDecipheriv, createHash, createPublicKey, verify } from 'node:crypto';
import { test } from 'node:test';
import { createLocalRuntimeKeys } from './local-runtime-keys.mjs';

test('should_generate_separate_keys_and_a_verifiable_wire_keyset_for_local_auth_and_gateway', () => {
  // given / when
  const keys = createLocalRuntimeKeys();
  // then
  assert.equal(new Set([keys.wrapKey, keys.jwtKey, keys.deviceCertKey, keys.noisePrivateKey, keys.rootPrivateKey].map((key) => key.toString('hex'))).size, 5);
  assert.equal(keys.jwtKey.length, 32);
  const envelope = Buffer.from(keys.wrappedJwt, 'base64');
  assert.equal(envelope[0], 1);
  const decipher = createDecipheriv('aes-256-gcm', keys.wrapKey, envelope.subarray(1, 13));
  decipher.setAAD(Buffer.from('web-im-jwt'));
  decipher.setAuthTag(envelope.subarray(-16));
  assert.deepEqual(Buffer.concat([decipher.update(envelope.subarray(13, -16)), decipher.final()]), keys.jwtKey);
  const { signature, ...body } = keys.keyset;
  const signed = Buffer.concat([Buffer.from('agentbase.wire2.keyset.v1\n'), Buffer.from(JSON.stringify(body))]);
  const rootPublic = createPublicKey({ key: { kty: 'OKP', crv: 'Ed25519', x: keys.rootPublicKey.toString('base64url') }, format: 'jwk' });
  assert.equal(verify(null, signed, rootPublic, Buffer.from(signature, 'hex')), true);
  assert.equal(body.keys[0].pubkey, keys.noisePublicKey.toString('hex'));
  assert.equal(body.keys[0].key_id, createHash('sha256').update('agentbase.wire2.key_id').update(keys.noisePublicKey).digest('hex').slice(0, 16));
  assert.equal(body.keys[0].state, 'active');
  assert.ok(body.keys[0].not_before_us <= Date.now() * 1000);
  assert.ok(body.keys[0].not_after_us > Date.now() * 1000);
});
