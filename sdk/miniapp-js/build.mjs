import { build } from 'esbuild'
import { readFile } from 'node:fs/promises'

const pkg = JSON.parse(await readFile(new URL('./package.json', import.meta.url), 'utf8'))
const names = new Set(Object.values(pkg.exports).map(({ import: target }) => target.slice('./dist/'.length, -'.mjs'.length)))
const sharedModules = new Map([
  ...Array.from(names, name => [name, name]),
  ['runtime', 'runtime'], ['errors', 'runtime'], ['bridge', 'runtime'],
])

await Promise.all(['esm', 'cjs'].map(format => {
  const extension = format === 'esm' ? '.mjs' : '.cjs'
  const options = {
    outdir: 'dist',
    outExtension: { '.js': extension },
    target: 'es2017',
    platform: 'neutral',
    bundle: true,
    minify: true,
    format,
  }
  return Promise.all([
    build({ ...options, entryPoints: ['src/runtime.ts'] }),
    build({ ...options, entryPoints: Array.from(names, name => `src/${name}.ts`), plugins: [{
      name: 'share-sdk-modules',
      setup(builder) {
        builder.onResolve({ filter: /^\.\/[a-z-]+\.js$/ }, ({ path }) => {
          const name = sharedModules.get(path.slice(2, -3))
          if (name) return { path: `./${name}${extension}`, external: true }
        })
      },
    }] }),
  ])
}))
