import { build } from 'esbuild'

await Promise.all(['esm', 'cjs'].map(format => build({
  entryPoints: ['src/index.ts', 'src/wx-compat.ts'],
  outdir: 'dist',
  outExtension: { '.js': format === 'esm' ? '.mjs' : '.cjs' },
  target: 'es2017',
  platform: 'neutral',
  bundle: true,
  format,
})))
