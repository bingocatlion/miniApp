// Parses docs/detailed-design/_conventions/error-codes.md into docs/contracts/error-codes.json (f1 task 4.6).
import { readFileSync } from 'node:fs';
import { splitRow, backticks } from './parse-catalog.mjs';

export const ERROR_CODES_MD = 'docs/detailed-design/_conventions/error-codes.md';
export const ERROR_CODES_JSON = 'docs/contracts/error-codes.json';

export class ErrorCodeError extends Error {}

export function parseErrorCodes(text) {
  const codes = []; const ranges = []; const reserved = []; const oauth = [];
  let section = 'main'; let header = null;
  for (const [n, line] of text.split('\n').entries()) {
    if (line.startsWith('## ')) { section = line.includes('保留段') ? 'reserved' : line.includes('OAuth') ? 'oauth' : line.includes('重试') ? 'retry' : 'other'; header = null; continue; }
    if (!line.startsWith('|')) continue;
    const cells = splitRow(line);
    if (/^-+$/.test((cells[0] ?? '').replace(/[: ]/g, ''))) continue;
    if (!header) { header = cells; continue; }
    if (section === 'reserved') {
      const m = cells[0].match(/^(\d+)–(\d+)$/);
      if (m) reserved.push({ from: Number(m[1]), to: Number(m[2]), purpose: cells[1] });
      continue;
    }
    if (section === 'oauth') {
      const codesIn = cells[0].split('/').map((c) => Number(c.trim())).filter(Number.isFinite);
      const err = backticks(cells[1])[0];
      if (err) for (const c of codesIn) oauth.push({ code: c, error: err });
      continue;
    }
    if (section !== 'main') continue;
    const [codeCell, name, http, retry, keyCell] = cells;
    const entry = { name, http: Number(http), retryable: retry === '是', i18n_key: backticks(keyCell)[0] ?? null };
    const range = codeCell.match(/^(\d+)–(\d+)$/);
    if (range) { ranges.push({ from: Number(range[1]), to: Number(range[2]), ...entry }); continue; }
    if (!/^\d+$/.test(codeCell)) throw new ErrorCodeError(`line ${n + 1}: unexpected code cell "${codeCell}"`);
    codes.push({ code: Number(codeCell), ...entry });
  }
  const seen = new Set();
  for (const c of codes) {
    if (seen.has(c.code)) throw new ErrorCodeError(`duplicate error code ${c.code}`);
    seen.add(c.code);
    if (reserved.some((r) => c.code >= r.from && c.code <= r.to)) throw new ErrorCodeError(`code ${c.code} falls inside a reserved range`);
  }
  codes.sort((a, b) => a.code - b.code);
  return { schema_version: 1, source: ERROR_CODES_MD, codes, ranges, reserved, oauth_errors: oauth };
}

export function loadErrorCodes(path = ERROR_CODES_MD) {
  return parseErrorCodes(readFileSync(path, 'utf8'));
}
