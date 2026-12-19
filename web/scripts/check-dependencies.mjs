import { cruise } from 'dependency-cruiser';
import extractTsConfig from 'dependency-cruiser/config-utl/extract-ts-config';

const apps = ['developer', 'tenant', 'operations', 'website'];
const scopes = [...apps.map(name => `apps/${name}`), 'packages'];
const appImport = `^(?:apps/|@mp/(?:${apps.join('|')})(?:/|$))`;
const ruleSet = {
  forbidden: [
    {
      name: 'no-cross-app-import',
      severity: 'error',
      from: { path: `^apps/(${apps.join('|')})/` },
      to: { path: appImport, pathNot: '^(?:apps/$1/|@mp/$1(?:/|$))' }
    },
    {
      name: 'no-package-to-app-import',
      severity: 'error',
      from: { path: '^packages/' },
      to: { path: appImport }
    }
  ]
};

for (const scope of scopes) {
  const fileName = scope === 'packages' ? 'tsconfig.json' : `${scope}/tsconfig.json`;
  const result = await cruise([scope], {
    validate: true,
    outputType: 'err',
    tsPreCompilationDeps: true,
    exclude: '(?:^|/)(?:dist|node_modules)/',
    tsConfig: { fileName },
    ruleSet
  }, {}, { tsConfig: extractTsConfig(fileName) });
  process.stdout.write(result.output);
  if (result.exitCode) process.exitCode = 1;
}
