import assert from 'node:assert/strict';
import { test } from 'node:test';
import { validateLocalPostgres, validateLocalRedis } from './local-dependencies.mjs';

test('should_reject_a_database_url_pointing_to_a_different_port_than_the_disposable_container', () => {
  // given
  const container = { Config: { Labels: { 'mp.test-env': '1' } },
    NetworkSettings: { Ports: { '5432/tcp': [{ HostIp: '127.0.0.1', HostPort: '65405' }] } } };
  // when / then
  assert.throws(() => validateLocalPostgres('postgres://postgres:fixture@127.0.0.1:65406/test', container), /does not match/);
});

test('should_allow_only_the_matching_redis_container_and_preserve_its_database', () => {
  const container = { Config: { Labels: { 'mp.test-env': '1' } },
    NetworkSettings: { Ports: { '6379/tcp': [{ HostIp: '127.0.0.1', HostPort: '65407' }] } } };
  const target = 'redis://127.0.0.1:65407/4';
  assert.equal(validateLocalRedis(target, container).href, target);
  assert.throws(() => validateLocalRedis('redis://127.0.0.1:65408/4', container), /does not match/);
  assert.throws(() => validateLocalRedis('redis://192.0.2.1:65407/4', container), /labelled loopback Redis/);
  assert.throws(() => validateLocalRedis(target, { ...container, Config: {} }), /labelled loopback Redis/);
});

test('should_reject_dependencies_that_are_not_labelled_loopback_only_postgres', () => {
  // given / when / then: each case identifies an independently unsafe endpoint.
  const cases = [
    ['postgres://postgres:fixture@remote.example.test:65405/test', '1', '127.0.0.1'],
    ['postgres://postgres:fixture@127.0.0.1:65405/test', '0', '127.0.0.1'],
    ['postgres://postgres:fixture@127.0.0.1:65405/test', '1', '0.0.0.0'],
    ['https://127.0.0.1:65405/test', '1', '127.0.0.1'],
  ];
  for (const [url, label, host] of cases) {
    const container = { Config: { Labels: { 'mp.test-env': label } },
      NetworkSettings: { Ports: { '5432/tcp': [{ HostIp: host, HostPort: '65405' }] } } };
    assert.throws(() => validateLocalPostgres(url, container), /labelled loopback PostgreSQL/);
  }
});

test('should_accept_the_exact_disposable_loopback_binding_and_preserve_connection_options', () => {
  const container = { Config: { Labels: { 'mp.test-env': '1' } },
    NetworkSettings: { Ports: { '5432/tcp': [{ HostIp: '127.0.0.1', HostPort: '65405' }] } } };
  const url = 'postgresql://postgres:fixture@127.0.0.1:65405/test?sslmode=disable';
  assert.equal(validateLocalPostgres(url, container).href, url);
  assert.throws(() => validateLocalPostgres(url, {}), /labelled loopback PostgreSQL/);
  assert.throws(() => validateLocalPostgres(url, { ...container, NetworkSettings: { Ports: {} } }), /labelled loopback PostgreSQL/);
});
