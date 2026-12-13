import { expect, it } from 'vitest';
import { privateConversationKey } from './privateConversation';

it.each([
  ['10', '2', 'dm:2:10'],
  ['9007199254740993', '9007199254740992', 'dm:9007199254740992:9007199254740993'],
])('should_order_private_participants_numerically_%s_%s', (selfId, peerId, expected) => {
  expect(privateConversationKey(selfId, peerId)).toBe(expected);
});

it.each(['0', '01', '-1', '1.0', '9223372036854775808'])('should_reject_invalid_private_participant_%s', (invalid) => {
  expect(() => privateConversationKey(invalid, '2')).toThrow('会话标识无效。');
  expect(() => privateConversationKey('2', invalid)).toThrow('会话标识无效。');
});
