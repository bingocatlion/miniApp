import { describe, expect, it } from 'vitest';
import type { FormRules } from 'naive-ui';
import catalog from '../../../../docs/contracts/catalog.json';
import errors from '../../../../docs/contracts/error-codes.json';
import { ERROR_MESSAGE_KEYS, PERMISSION_MESSAGE_IDS } from '../../locales/src/generated-keys';
import { PERM, PERM_CODES, rules } from '../src';
import type { PermissionCode } from '../src';

describe('form and permission catalogs', () => {
  it('exports exactly the catalog method IDs as permission codes, locale IDs and form rule keys', () => {
    const ids = catalog.methods.map(method => method.id).sort();
    expect([...PERM_CODES].sort()).toEqual(ids);
    expect([...PERMISSION_MESSAGE_IDS].sort()).toEqual(ids);
    expect(Object.keys(rules).sort()).toEqual(ids);
  });

  it('exports every server error message key and reflects the login request constraints', () => {
    const serverKeys = errors.codes.map(error => error.i18n_key).filter(key => key.startsWith('error.'));
    expect(ERROR_MESSAGE_KEYS.filter(key => key.startsWith('error.')).sort()).toEqual([...new Set(serverKeys)].sort());
    const formRules: Record<PermissionCode, FormRules> = rules;
    expect(formRules[PERM.auth.login]).toMatchObject({
      username: { required: true, type: 'string' },
      password: { required: true, type: 'string' },
      captcha: { type: 'string' }
    });
    expect(formRules[PERM.tenant.reviews.decide]).toEqual({});
  });
});
