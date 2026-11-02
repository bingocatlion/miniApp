/**
 * Runs every pipeline fixture in `cases/` against the TS fallback engine (task 2.8). The wasm engine will replay
 * the same files (CS-09).
 */
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import { runFixture, type Fixture } from './runner';

const dir = join(fileURLToPath(new URL('.', import.meta.url)), 'cases');
const files = readdirSync(dir)
  .filter((f) => f.endsWith('.json'))
  .sort();

describe('pipeline fixtures (TS engine)', () => {
  it('should_find_fixture_files', () => {
    expect(files.length).toBeGreaterThanOrEqual(15);
  });

  it.each(files)('%s', async (file) => {
    const fx = JSON.parse(readFileSync(join(dir, file), 'utf8')) as Fixture;
    expect(fx.name, 'fixture name must equal its file name').toBe(file.replace(/\.json$/, ''));
    await runFixture(fx);
  });
});
