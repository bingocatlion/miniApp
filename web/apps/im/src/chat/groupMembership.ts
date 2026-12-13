import type { ConfirmedImScope } from '../session/scope';
import type { GroupMembershipAction, GroupRoster } from './contracts';
import { isGroupCreationRejection } from './groupCreation';

/** The original confirmed intent with its eventual committed revision or rejection. */
export interface GroupMembershipCheckpoint {
  id: string;
  userId: string;
  action: GroupMembershipAction;
  memberRevision?: string;
  rejectedCode?: number;
}

/** Isolates the submitted operation to the application, account, device and group. */
function key(scope: ConfirmedImScope, group: string): string {
  return `mp-im.group-membership.v1:${JSON.stringify([scope.appId, scope.userId, scope.deviceRef, group])}`;
}

/** Verifies a persisted decimal without narrowing it through Number. */
function position(value: unknown, allowZero = false): boolean {
  return typeof value === 'string' && ((allowZero && value === '0') || /^[1-9][0-9]{0,18}$/.test(value))
    && BigInt(value) <= 9223372036854775807n;
}

/** Returns the currently committed local checkpoint only if its entire replay shape is valid. */
export function readMembership(scope: ConfirmedImScope, group: string): GroupMembershipCheckpoint | null {
  const raw = localStorage.getItem(key(scope, group));
  if (raw === null) return null;
  const value: unknown = JSON.parse(raw);
  if (!value || typeof value !== 'object' || !('id' in value) || typeof value.id !== 'string'
    || !/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value.id)
    || !('userId' in value) || !position(value.userId)
    || !('action' in value) || !['invite', 'remove', 'promote', 'demote'].some((action) => action === value.action)
    || ('memberRevision' in value && (!position(value.memberRevision, true) || 'rejectedCode' in value))
    || ('rejectedCode' in value && !isGroupCreationRejection(value.rejectedCode))) throw new Error('群成员操作记录无效。');
  return value as GroupMembershipCheckpoint;
}

/** Writes a stable intent before sending and only allows its own immutable receipt to settle it. */
export function saveMembership(scope: ConfirmedImScope, group: string, next: GroupMembershipCheckpoint): void {
  const prior = readMembership(scope, group);
  if (prior && (prior.id !== next.id || prior.userId !== next.userId || prior.action !== next.action
    || (prior.memberRevision !== undefined && prior.memberRevision !== next.memberRevision)
    || (prior.rejectedCode !== undefined && prior.rejectedCode !== next.rejectedCode))) throw new Error('此群已有待确认操作。');
  localStorage.setItem(key(scope, group), JSON.stringify(next));
}

/** Removes only the checkpoint that the current view has explicitly reconciled. */
export function clearMembership(scope: ConfirmedImScope, group: string, id: string): void {
  if (readMembership(scope, group)?.id === id) localStorage.removeItem(key(scope, group));
}

/** Exposes only controls supported by the caller's current authoritative roster. */
export function canChangeMembership(view: GroupRoster, userId: string, action: GroupMembershipAction): boolean {
  const member = view.members.find((row) => row.userId === userId);
  if (action === 'invite') return view.canInvite && !member && view.members.length < 200;
  if (!member || member.role === 'creator') return false;
  if (action === 'remove') return view.canRemove && (view.selfRole === 'creator' || member.role === 'member');
  return view.selfRole === 'creator' && member.role === (action === 'promote' ? 'member' : 'admin');
}
