import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseInventory, inventoryViolations } from './test-inventory-check.mjs';

const md = `| keep | x | 1 |
| gate-im | x | 1 |
| gate-scylla | x | 0 |
| delete | x | 0 |
| required-features | x | 0 |
| \`a.rs\` | keep |  |  |
| \`b.rs\` | gate-im | im |  |
`;

test('clean inventory covering upstream passes', () => {
  assert.deepEqual(inventoryViolations(parseInventory(md), ['a.rs', 'b.rs']), []);
});

test('missing, duplicate, unknown and miscounted entries are reported', () => {
  const bad = md + '| `a.rs` | keep |  |  |\n| `c.rs` | maybe |  |  |\n';
  const v = inventoryViolations(parseInventory(bad), ['a.rs', 'b.rs', 'd.rs']);
  assert.ok(v.some(x => x.startsWith('重复归类：a.rs')));
  assert.ok(v.some(x => x.startsWith('未知类别 maybe')));
  assert.ok(v.some(x => x.startsWith('汇总数不符 keep')));
  assert.ok(v.some(x => x === '未归类：d.rs'));
  assert.ok(v.some(x => x === '上游不存在：c.rs'));
});

test('gated entries require features', () => {
  const v = inventoryViolations(parseInventory(md.replace('| gate-im | im |', '| gate-im |  |')), null);
  assert.ok(v.includes('缺 features：b.rs'));
});
