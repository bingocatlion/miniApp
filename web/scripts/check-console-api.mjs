import { readdirSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';

const workspace = fileURLToPath(new URL('..', import.meta.url));

/** Reads the complete method paths returned by a generated surface factory. */
function generatedMethods(source) {
  const methods = new Set();
  const factory = source.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text.startsWith('create'));
  const returned = factory?.body?.statements.find(ts.isReturnStatement)?.expression;
  if (!returned || !ts.isObjectLiteralExpression(returned)) throw new Error(`${source.fileName}: generated management object missing`);

  /** Walks generated groups while retaining their property path. */
  function visit(object, prefix) {
    for (const property of object.properties) {
      if (!ts.isPropertyAssignment(property) || !ts.isIdentifier(property.name)) continue;
      const path = `${prefix}.${property.name.text}`;
      if (ts.isObjectLiteralExpression(property.initializer)) visit(property.initializer, path);
      else if (ts.isArrowFunction(property.initializer)) methods.add(path);
    }
  }

  visit(returned, 'api');
  return methods;
}

/** Verifies that API modules use only generated calls wrapped by the request adapter. */
export function checkConsoleApi(source, methods) {
  const errors = [];

  /** Records a source location for the CI report. */
  function reject(node, message) {
    const { line } = source.getLineAndCharacterOfPosition(node.getStart(source));
    errors.push(`${source.fileName}:${line + 1} ${message}`);
  }

  /** Inspects import origins and the AST of each call. */
  function visit(node) {
    if (ts.isImportDeclaration(node)) {
      const path = node.moduleSpecifier.text;
      if (!node.importClause?.isTypeOnly && path !== '../request' && path !== '@/store/modules/auth/shared') {
        reject(node, `unexpected runtime dependency ${path}`);
      }
    }
    if (ts.isCallExpression(node)) {
      const name = node.expression.getText(source);
      if (name === 'flat') {
        const callback = node.arguments[0];
        if (!callback || !ts.isArrowFunction(callback) || !ts.isCallExpression(callback.body)
          || !methods.has(callback.body.expression.getText(source))) {
          reject(node, 'flat must receive a generated API call for this surface');
        }
      } else if (methods.has(name)) {
        if (!ts.isArrowFunction(node.parent) || !ts.isCallExpression(node.parent.parent)
          || node.parent.parent.expression.getText(source) !== 'flat') reject(node, `${name} must be inside flat`);
      } else if (name !== 'getConsoleApi' && name !== 'getToken') {
        reject(node, `unexpected call ${name}`);
      }
    }
    ts.forEachChild(node, visit);
  }

  visit(source);
  return errors;
}

/** Parses TypeScript from disk without executing imported application code. */
function parse(file) {
  return ts.createSourceFile(file, readFileSync(file, 'utf8'), ts.ScriptTarget.Latest, true);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const errors = [];
  for (const [app, surface] of Object.entries({ developer: 'dev', tenant: 'tenant', operations: 'ops' })) {
    const directory = resolve(workspace, 'apps', app, 'src/service/api');
    const methods = generatedMethods(parse(resolve(workspace, '../sdk/console-sdk/src/generated', `${surface}.ts`)));
    for (const file of readdirSync(directory, { recursive: true }).filter(file => file.endsWith('.ts'))) {
      errors.push(...checkConsoleApi(parse(resolve(directory, file)), methods));
    }
  }
  if (errors.length) {
    console.error(errors.join('\n'));
    process.exitCode = 1;
  } else {
    console.log('Console APIs use their generated surface methods.');
  }
}
