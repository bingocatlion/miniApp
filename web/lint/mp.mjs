export const permissionCalls = new Set(['hasAuth', 'gateReason']);
export const permissionMessage = 'Use a generated PERM constant for a permission code.';

/** Finds hardcoded operands, including choices and arrays of permission codes. */
function literalOperands(node) {
  if (!node) return [];
  if (node.type === 'Literal' && typeof node.value === 'string') return [node];
  if (node.type === 'TemplateLiteral' && !node.expressions.length) return [node];
  if (node.type === 'ArrayExpression') return node.elements.flatMap(literalOperands);
  if (node.type === 'ConditionalExpression') return [node.consequent, node.alternate].flatMap(literalOperands);
  if (['TSAsExpression', 'TSTypeAssertion', 'TSSatisfiesExpression'].includes(node.type)) return literalOperands(node.expression);
  return [];
}

export default {
  meta: { name: 'mp' },
  rules: {
    'no-literal-perm-code': {
      meta: { type: 'problem', messages: { constant: permissionMessage }, schema: [] },
      create(context) {
        return {
          CallExpression(node) {
            const callee = node.callee;
            const name = callee.type === 'Identifier' ? callee.name : callee.property?.name;
            if (!permissionCalls.has(name)) return;
            for (const literal of literalOperands(node.arguments[0])) {
              context.report({ node: literal, messageId: 'constant' });
            }
          }
        };
      }
    }
  }
};
