import type { MpApi } from './request.js';
import type { MpFlatError } from '../sdk-error.js';

const approvalStates = ['pending', 'approved', 'executed', 'rejected', 'expired'] as const;
export type ApprovalState = typeof approvalStates[number];

export interface MutationApproval {
  approvalId: string;
  state: ApprovalState;
}

/** Reads a matching approval only when its state is part of the console contract. */
function readApproval(item: unknown, approvalId: string): MutationApproval | undefined {
  if (typeof item !== 'object' || item === null) return;
  const record = item as { approval_id?: unknown; state?: unknown };
  if (record.approval_id !== approvalId || typeof record.state !== 'string') return;
  const state = approvalStates.find(value => value === record.state);
  return state ? { approvalId, state } : undefined;
}

/** Finds the requested approval in the authorized operations list. */
export async function findApproval(
  client: MpApi<'ops'>, approvalId: string, signal: AbortSignal, canRead: () => boolean
): Promise<{ approval?: MutationApproval; error: MpFlatError | null }> {
  for (let page = 1; !signal.aborted && canRead(); page++) {
    const { data, error } = await client.flat(() => client.api.approvals.list(undefined, {
      query: { page, page_size: 200 }, signal
    }));
    if (error) return { error };
    const envelope = typeof data === 'object' && data !== null ? data as {
      items?: unknown; pagination?: { total_pages?: unknown }
    } : undefined;
    const items = Array.isArray(data) ? data : envelope?.items;
    if (!Array.isArray(items) || !items.length) break;
    for (const item of items) {
      const approval = readApproval(item, approvalId);
      if (approval) return { approval, error: null };
    }
    const totalPages = envelope?.pagination?.total_pages;
    if (typeof totalPages !== 'number' || !Number.isSafeInteger(totalPages) || page >= totalPages) break;
  }
  return { error: null };
}
