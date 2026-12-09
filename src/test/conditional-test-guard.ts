// 纯 TS AST 守卫（零 node:* 依赖，供 frontend / e2e / harness 三域共享）：
// 禁止在测试文件里用非白名单条件（if / 三元 / 短路 / switch）绕过 test/it/describe 注册。
// 仅允许 e2e/*.spec.ts 中 `if (shouldRunFunctionalScheme(...))` 的 then 分支，且不得附带 else。
import ts from "typescript";

function unwrapCalleeRoot(expr: ts.Expression): ts.Identifier | null {
  let cur: ts.Expression = expr;
  while (true) {
    if (ts.isIdentifier(cur)) return cur;
    if (ts.isPropertyAccessExpression(cur)) {
      cur = cur.expression;
      continue;
    }
    if (ts.isCallExpression(cur)) {
      cur = cur.expression;
      continue;
    }
    return null;
  }
}

function isDescribeCall(expr: ts.Expression): boolean {
  if (ts.isIdentifier(expr) && expr.text === "describe") return true;
  if (ts.isPropertyAccessExpression(expr)) {
    if (expr.name.text === "describe") {
      const root = unwrapCalleeRoot(expr.expression);
      return root !== null && root.text === "test";
    }
    return isDescribeCall(expr.expression);
  }
  if (ts.isCallExpression(expr)) {
    return isDescribeCall(expr.expression);
  }
  return false;
}

function isTestRegistrationCall(node: ts.CallExpression): "describe" | "case" | null {
  const root = unwrapCalleeRoot(node.expression);
  if (!root) return null;
  if (root.text !== "test" && root.text !== "it" && root.text !== "describe") {
    return null;
  }
  return isDescribeCall(node.expression) ? "describe" : "case";
}

function isWhitelistedFunctionalSchemeGuard(relPath: string, condition: ts.Expression): boolean {
  const normalized = relPath.replace(/\\/g, "/");
  if (!normalized.startsWith("e2e/") || !normalized.endsWith(".spec.ts")) {
    return false;
  }
  return (
    ts.isCallExpression(condition) &&
    ts.isIdentifier(condition.expression) &&
    condition.expression.text === "shouldRunFunctionalScheme" &&
    condition.arguments.length === 1
  );
}

export function findDisallowedConditionalTests(relPath: string, sourceText: string): string[] {
  const scriptKind = relPath.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const sf = ts.createSourceFile(relPath, sourceText, ts.ScriptTarget.ESNext, true, scriptKind);
  const violations: string[] = [];

  function record(node: ts.Node, reason: string): void {
    const { line } = sf.getLineAndCharacterOfPosition(node.getStart(sf));
    violations.push(`${relPath}:${line + 1}: ${reason}`);
  }

  function visit(node: ts.Node, blockedBy: string | null): void {
    if (ts.isCallExpression(node)) {
      const kind = isTestRegistrationCall(node);
      if (kind !== null) {
        if (blockedBy !== null) {
          record(node, `禁止在非白名单条件（${blockedBy}）内注册测试`);
        }
        if (kind === "case") {
          // 测试回调体内的运行时 if 属于断言逻辑，不再下钻。
          return;
        }
      }
    }

    if (ts.isIfStatement(node)) {
      visit(node.expression, blockedBy);
      const allowedThen = isWhitelistedFunctionalSchemeGuard(relPath, node.expression);
      visit(node.thenStatement, allowedThen ? blockedBy : (blockedBy ?? "if"));
      if (node.elseStatement) {
        visit(node.elseStatement, blockedBy ?? "else");
      }
      return;
    }

    if (ts.isConditionalExpression(node)) {
      visit(node.condition, blockedBy);
      visit(node.whenTrue, blockedBy ?? "三元条件");
      visit(node.whenFalse, blockedBy ?? "三元条件");
      return;
    }

    if (
      ts.isBinaryExpression(node) &&
      (node.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken ||
        node.operatorToken.kind === ts.SyntaxKind.BarBarToken ||
        node.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken)
    ) {
      visit(node.left, blockedBy);
      visit(node.right, blockedBy ?? `短路条件 ${node.operatorToken.getText(sf)}`);
      return;
    }

    if (ts.isSwitchStatement(node)) {
      visit(node.expression, blockedBy);
      visit(node.caseBlock, blockedBy ?? "switch");
      return;
    }

    ts.forEachChild(node, (child) => visit(child, blockedBy));
  }

  visit(sf, null);
  return violations;
}
