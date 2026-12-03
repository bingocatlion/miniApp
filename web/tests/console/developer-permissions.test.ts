import { describe, expect, it } from 'vitest';
import { useAccessCodes } from '@/hooks/business/access-codes';
import { useAuthStore } from '@/store/modules/auth';
import { PERM } from '../../packages/shared/src';
import { useConsoleHarness } from './harness';

useConsoleHarness();

describe('developer organization permissions', () => {
  it('uses the selected developer membership and server grants for an organization action', () => {
    const auth = useAuthStore();
    const access = useAccessCodes();
    const edit = PERM.dev.apps.update;
    const read = PERM.dev.apps.list;
    const rotate = PERM.dev.apps.secret.rotate;
    auth.token = 'console-access';
    auth.userInfo.roles = ['developer_account'];
    auth.userInfo.buttons = [edit, read];
    auth.userInfo.orgs = [
      { org_ref: 'owned', name: 'Owned', my_role: 'owner' },
      { org_ref: 'viewed', name: 'Viewed', my_role: 'viewer' },
      { org_ref: 'unknown-role', name: 'Unknown', my_role: 'unknown' }
    ];

    expect(access.hasAuth(edit, 'owned')).toBe(true);
    expect(access.hasAuth(edit, 'viewed')).toBe(false);
    expect(access.gateReason(edit, 'viewed')).toContain('DeveloperViewer');
    expect(access.hasAuth([edit, read], 'viewed')).toBe(true);
    expect(access.hasAuth(rotate, 'owned')).toBe(false);
    expect(access.hasAuth(read, 'unlisted')).toBe(false);
    expect(access.hasAuth(read, 'unknown-role')).toBe(false);
  });
});
