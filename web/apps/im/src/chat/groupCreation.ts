import type { ConfirmedImScope } from '../session/scope';

/** A submitted group intent and its optional confirmed group, isolated by account and device. */
export interface GroupCreationCheckpoint {
  id: string;
  title: string;
  memberIds: string[];
  groupId?: string;
  rejectedCode?: number;
}

/** Recognizes a definitive gateway rejection of this operation attempt. */
export function isGroupCreationRejection(value: unknown): value is number {
  return value === 400 || value === 403 || value === 404 || value === 409 || value === 413 || value === 422 || value === 501;
}

/** Builds the storage key without sharing pending intents between applications, accounts or devices. */
export function groupCreationKey(scope: ConfirmedImScope): string {
  return `mp-im.group-creation.v1:${JSON.stringify([scope.appId, scope.userId, scope.deviceRef])}`;
}

/** Restricts locally persisted references to full-width positive protocol identifiers. */
function validId(value: unknown): value is string {
  return typeof value === 'string' && /^[1-9][0-9]{0,18}$/.test(value) && BigInt(value) <= 9223372036854775807n;
}

/** Guards the immutable local request before a reread can trigger network replay. */
function validCheckpoint(value: unknown): value is GroupCreationCheckpoint {
  return !!value && typeof value === 'object'
    && 'id' in value && typeof value.id === 'string' && /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value.id)
    && 'title' in value && typeof value.title === 'string' && value.title.trim() === value.title
    && !value.title.includes('\0') && Array.from(value.title).length >= 1 && Array.from(value.title).length <= 255
    && 'memberIds' in value && Array.isArray(value.memberIds) && value.memberIds.length >= 1
    && value.memberIds.length <= 199 && value.memberIds.every(validId) && new Set(value.memberIds).size === value.memberIds.length
    && (!('groupId' in value) || validId(value.groupId))
    && (!('rejectedCode' in value) || (!('groupId' in value) && isGroupCreationRejection(value.rejectedCode)));
}

/** Restores only the current identity's verified request shape, including a known receipt. */
export function readGroupCreation(scope: ConfirmedImScope): GroupCreationCheckpoint | null {
  const raw = localStorage.getItem(groupCreationKey(scope));
  if (raw === null) return null;
  const value: unknown = JSON.parse(raw);
  if (!validCheckpoint(value) || value.memberIds.includes(scope.userId)) throw new Error('群聊创建记录不可用。');
  return value;
}

/** Commits the immutable intent before sending, or records its authorized outcome for reopening. */
export function saveGroupCreation(scope: ConfirmedImScope, next: GroupCreationCheckpoint): void {
  if (!validCheckpoint(next) || next.memberIds.includes(scope.userId)) throw new Error('群聊创建参数无效。');
  const prior = readGroupCreation(scope);
  if (prior && (prior.id !== next.id || prior.title !== next.title
    || prior.memberIds.join(',') !== next.memberIds.join(',') || (prior.groupId !== undefined && prior.groupId !== next.groupId)
    || (prior.rejectedCode !== undefined && prior.rejectedCode !== next.rejectedCode))) {
    throw new Error('另一项群聊创建正在确认。');
  }
  localStorage.setItem(groupCreationKey(scope), JSON.stringify(next));
}

/** Completes the same persisted operation without clearing a newer request. */
export function clearGroupCreation(scope: ConfirmedImScope, id: string): void {
  if (readGroupCreation(scope)?.id === id) localStorage.removeItem(groupCreationKey(scope));
}
