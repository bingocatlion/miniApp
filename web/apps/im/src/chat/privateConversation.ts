/** Accepts only positive canonical i64 decimal identities without a Number conversion. */
function isIdentity(value: unknown): value is string {
  return typeof value === 'string' && /^[1-9][0-9]{0,18}$/.test(value) && BigInt(value) <= 9223372036854775807n;
}

/** Converts canonical private participant IDs to the SDK's internal conversation key. */
export function privateConversationKey(selfId: string, peerId: string): string {
  if (!isIdentity(selfId) || !isIdentity(peerId)) throw new Error('会话标识无效。');
  return BigInt(selfId) <= BigInt(peerId) ? `dm:${selfId}:${peerId}` : `dm:${peerId}:${selfId}`;
}

/** Keeps a basic group distinct from a same-numbered user. */
export function groupConversationKey(groupId: string): string {
  if (!isIdentity(groupId)) throw new Error('会话标识无效。');
  return `chat:${groupId}`;
}

/** Recognizes the SDK's stable current-membership denial. */
export function isGroupUnavailable(error: unknown): boolean {
  return !!error && typeof error === 'object'
    && (('kind' in error && error.kind === 'GroupUnavailable') || ('code' in error && error.code === 404));
}
