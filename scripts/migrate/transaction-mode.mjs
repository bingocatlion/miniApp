import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { pathToFileURL } from 'node:url';

/** Reads the Diesel transaction flag for an up.sql or down.sql file. */
export function runsInTransaction(sqlFile) {
  const path = join(dirname(sqlFile), 'metadata.toml');
  if (!existsSync(path)) return true;

  const settings = readFileSync(path, 'utf8').split(/\r?\n/)
    .map((line) => line.split('#', 1)[0])
    .filter((line) => !/^[ \t]*$/.test(line));
  const flag = settings[0]?.match(/^[ \t]*(?:run_in_transaction|"run_in_transaction"|'run_in_transaction')[ \t]*=[ \t]*(true|false)[ \t]*$/);
  if (settings.length !== 1 || !flag) {
    throw new Error(`${path}: expected a single run_in_transaction = true or false setting`);
  }
  return flag[1] === 'true';
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv.length !== 3) {
    console.error('usage: node transaction-mode.mjs <migration SQL file>');
    process.exitCode = 2;
  } else {
    try {
      console.log(runsInTransaction(process.argv[2]) ? 'transactional' : 'standalone');
    } catch (error) {
      console.error(error.message);
      process.exitCode = 1;
    }
  }
}
