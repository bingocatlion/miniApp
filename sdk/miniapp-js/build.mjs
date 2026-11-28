import { build } from 'esbuild'

await Promise.all(['esm', 'cjs'].map(format => {
  const extension = format === 'esm' ? '.mjs' : '.cjs'
  const options = {
    outdir: 'dist',
    outExtension: { '.js': extension },
    target: 'es2017',
    platform: 'neutral',
    bundle: true,
    format,
  }
  return Promise.all([
    build({ ...options, entryPoints: ['src/index.ts'] }),
    build({ ...options, entryPoints: ['src/wx-compat.ts'], plugins: [{
      name: 'share-sdk-entry',
      setup(builder) {
        builder.onResolve({ filter: /^\.\/(index|errors)\.js$/ }, () => ({ path: `./index${extension}`, external: true }))
      },
    }] }),
  ])
}))
