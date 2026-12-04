import assert from 'node:assert/strict';
import test from 'node:test';
import { buildFormRules } from './gen-form-rules.mjs';

test('creates form rules from declared presence, length and pattern constraints', () => {
  const methods = [
    {
      id: 'auth.register',
      request_schema: {
        type: 'object', required: ['display_name', 'scopes'],
        properties: {
          display_name: { type: 'string', minLength: 1, maxLength: 64, pattern: '^[a-z]+$' },
          scopes: { type: 'array', minItems: 1, items: { type: 'string', maxLength: 50 } },
          preferences: {
            type: 'object', required: ['locale'],
            properties: { locale: { type: 'string' }, notifications: { type: 'boolean' } }
          }
        }
      }
    },
    { id: 'tenant.reviews.decide', request_schema: { 'x-loose': true } },
    { id: 'auth.menu' }
  ];

  assert.deepEqual(buildFormRules({ methods }), {
    'auth.register': {
      display_name: { required: true, type: 'string', min: 1, max: 64, pattern: '^[a-z]+$' },
      scopes: { required: true, type: 'array', min: 1, defaultField: { type: 'string', max: 50 } },
      preferences: { type: 'object', fields: { locale: { required: true, type: 'string' }, notifications: { type: 'boolean' } } }
    },
    'tenant.reviews.decide': {},
    'auth.menu': {}
  });
});
