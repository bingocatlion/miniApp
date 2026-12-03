import { readdirSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parse } from '@vue/compiler-sfc';
import ts from 'typescript';
import { permissionCalls, permissionMessage } from '../lint/mp.mjs';

/** Finds literal operands in a parsed Vue binding. */
function hasLiteral(node) {
  if (!node) return false;
  if (ts.isStringLiteralLike(node)) return true;
  if (ts.isArrayLiteralExpression(node)) return node.elements.some(hasLiteral);
  if (ts.isConditionalExpression(node)) return hasLiteral(node.whenTrue) || hasLiteral(node.whenFalse);
  if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node) || ts.isSatisfiesExpression(node)) return hasLiteral(node.expression);
  return false;
}

/** Checks inline bindings that Oxlint's script visitor cannot see. */
export function checkPermissionTemplate(filename, text) {
  const { descriptor } = parse(text, { filename });
  const template = descriptor.template;
  if (!template?.ast) return [];
  const errors = [];

  /** Adds a source location for the permission expression. */
  function report(prop) {
    errors.push(`${filename}:${prop.loc.start.line}:${prop.loc.start.column} mp/no-literal-perm-code ${permissionMessage}`);
  }

  /** Checks one template attribute and its embedded TypeScript expressions. */
  function checkProp(prop, gatedButton) {
    // The Vue template AST uses 6 for attributes and 7 for directives.
    if (prop.type === 6 && gatedButton && prop.name === 'code') report(prop);
    if (prop.type !== 7 || !prop.exp?.content) return;
    const permissionBinding = prop.name === 'auth' || (gatedButton && prop.name === 'bind' && prop.arg?.content === 'code');
    if (checkExpression(prop.exp.content, permissionBinding)) report(prop);
  }

  /** Parses Vue expression source without executing it. */
  function checkExpression(expression, permissionBinding = false) {
    const source = ts.createSourceFile('template-expression.ts', `(${expression})`, ts.ScriptTarget.Latest, true);
    let invalid = permissionBinding && source.statements.some(statement => ts.isExpressionStatement(statement) && hasLiteral(statement.expression));

    /** Finds calls to the permission helpers within a template expression. */
    function visitExpression(node) {
      if (ts.isCallExpression(node)) {
        const callee = node.expression;
        const name = ts.isIdentifier(callee) ? callee.text : ts.isPropertyAccessExpression(callee) ? callee.name.text : undefined;
        if (permissionCalls.has(name) && hasLiteral(node.arguments[0])) invalid = true;
      }
      ts.forEachChild(node, visitExpression);
    }

    ts.forEachChild(source, visitExpression);
    return invalid;
  }

  /** Walks the template before any Vue render helpers are generated. */
  function visitTemplate(node) {
    const gatedButton = /^gated-?button$/i.test(node.tag ?? '');
    node.props?.forEach(prop => checkProp(prop, gatedButton));
    // The Vue template AST uses 5 for interpolated expressions.
    if (node.type === 5 && node.content?.content && checkExpression(node.content.content)) report(node);
    node.children?.forEach(visitTemplate);
  }

  visitTemplate(template.ast);
  return errors;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const root = resolve(process.argv[2] ?? 'src');
  const files = readdirSync(root, { recursive: true }).filter(file => file.endsWith('.vue'));
  const errors = files.flatMap(file => checkPermissionTemplate(file, readFileSync(join(root, file), 'utf8')));
  if (errors.length) {
    console.error(errors.join('\n'));
    process.exitCode = 1;
  }
}
