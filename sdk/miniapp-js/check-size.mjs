import { appendFile, readFile } from 'node:fs/promises'
import { basename, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { gzipSync } from 'node:zlib'

const pkg = JSON.parse(await readFile(new URL('./package.json', import.meta.url), 'utf8'))
const dist = process.argv[2] ?? fileURLToPath(new URL('./dist/', import.meta.url))
const columns = ['Format', 'Bundle', 'gzip bytes', 'Limit bytes', 'Result']
const rows = []

for (const [format, extension, condition] of [['ESM', 'mjs', 'import'], ['CommonJS', 'cjs', 'require']]) {
  const runtime = `runtime.${extension}`
  const files = new Set([runtime, ...Object.values(pkg.exports).map(entry => basename(entry[condition]))])
  const sizes = new Map(await Promise.all(Array.from(files, async file => [
    file, gzipSync(await readFile(join(dist, file)), { level: 9 }).length,
  ])))
  const full = [...sizes.values()].reduce((total, size) => total + size, 0)
  for (const [bundle, size, limit] of [['core', sizes.get(runtime), 8 * 1024], ['full', full, 18 * 1024]]) {
    rows.push([format, bundle, size, limit, size <= limit ? 'PASS' : 'FAIL'])
  }
}

const report = ['### Mini-program SDK gzip budgets', '', ...[columns, columns.map(() => '---'), ...rows]
  .map(row => `| ${row.join(' | ')} |`), ''].join('\n')
console.log(report)
if (process.env.GITHUB_STEP_SUMMARY) await appendFile(process.env.GITHUB_STEP_SUMMARY, `${report}\n`)
if (rows.some(row => row.at(-1) === 'FAIL')) process.exitCode = 1
