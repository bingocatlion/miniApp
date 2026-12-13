import { expect, it } from 'vitest';
import { contactSearchQuery } from './contactSearch';

it.each([
  ['  @bob0000000000042  ', 'bob0000000000042'],
  ['@BOB0000000000042', 'BOB0000000000042'],
  ['bob0000000000042', 'bob0000000000042'],
  ['@研发同事', '@研发同事'],
  ['@abcdefghijklmnop', '@abcdefghijklmnop'],
  ['@0000000000000001', '@0000000000000001'],
])('should interpret displayed usernames and preserve literal nicknames: %s', (input, expected) => {
  expect(contactSearchQuery(input)).toBe(expected);
});
