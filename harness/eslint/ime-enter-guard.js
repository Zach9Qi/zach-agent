// H-056：前端 onKeyDown 监听 Enter 触发业务提交时必须包含 !isComposing 守卫，防中文 IME 合成态误提交。

/** @typedef {{ type: string, [key: string]: any }} AnyNode */

const EVENT_SUPPRESS_METHODS = new Set(["preventDefault", "stopPropagation"]);

/** 剥离括号与可选链包装节点。 */
function unwrap(/** @type {AnyNode | null | undefined} */ node) {
  let cur = node;
  while (cur && (cur.type === "ChainExpression" || cur.type === "TSNonNullExpression")) {
    cur = cur.expression;
  }
  return cur ?? null;
}

/** 判断节点是否为 `<ev>.key === "Enter"` 或 `<ev>.key !== "Enter"`。 */
function isEnterKeyCheck(/** @type {AnyNode | null | undefined} */ rawNode, /** @type {"===" | "!=="} */ op) {
  const node = unwrap(rawNode);
  if (!node || node.type !== "BinaryExpression") return false;
  if (node.operator !== op && node.operator !== op.slice(0, 2)) return false;
  const pairs = [
    [unwrap(node.left), unwrap(node.right)],
    [unwrap(node.right), unwrap(node.left)],
  ];
  for (const [keyExpr, lit] of pairs) {
    if (
      lit?.type === "Literal" &&
      lit.value === "Enter" &&
      keyExpr?.type === "MemberExpression" &&
      !keyExpr.computed &&
      keyExpr.property?.type === "Identifier" &&
      keyExpr.property.name === "key"
    ) {
      return true;
    }
  }
  return false;
}

/** 判断表达式是否引用了 `*.isComposing` 或 `isComposing`。 */
function isComposingAccess(/** @type {AnyNode | null | undefined} */ rawNode) {
  const node = unwrap(rawNode);
  if (!node) return false;
  if (node.type === "Identifier") return node.name === "isComposing";
  if (node.type === "MemberExpression" && !node.computed && node.property?.type === "Identifier") {
    return node.property.name === "isComposing";
  }
  return false;
}

/** 判断表达式是否为“非合成态”守卫（`!*.isComposing` 或 `*.isComposing === false`）。 */
function isNotComposingCheck(/** @type {AnyNode | null | undefined} */ rawNode) {
  const node = unwrap(rawNode);
  if (!node) return false;
  if (node.type === "UnaryExpression" && node.operator === "!") {
    return isComposingAccess(node.argument);
  }
  if (node.type === "BinaryExpression" && (node.operator === "===" || node.operator === "==")) {
    return (
      (isComposingAccess(node.left) && unwrap(node.right)?.type === "Literal" && unwrap(node.right)?.value === false) ||
      (isComposingAccess(node.right) && unwrap(node.left)?.type === "Literal" && unwrap(node.left)?.value === false)
    );
  }
  return false;
}

/** 判断表达式是否为“合成态”判定（`*.isComposing` 或 `*.isComposing === true`）。 */
function isPositiveComposingCheck(/** @type {AnyNode | null | undefined} */ rawNode) {
  const node = unwrap(rawNode);
  if (!node) return false;
  if (isComposingAccess(node)) return true;
  if (node.type === "BinaryExpression" && (node.operator === "===" || node.operator === "==")) {
    return (
      (isComposingAccess(node.left) && unwrap(node.right)?.type === "Literal" && unwrap(node.right)?.value === true) ||
      (isComposingAccess(node.right) && unwrap(node.left)?.type === "Literal" && unwrap(node.left)?.value === true)
    );
  }
  return false;
}

/**
 * 展平顶层逻辑连接词（`&&` 或 `||`）的子项。
 * @param {AnyNode | null | undefined} node
 * @param {"&&" | "||"} op
 * @returns {AnyNode[]}
 */
function flattenLogical(node, op) {
  const cur = unwrap(node);
  if (!cur) return [];
  if (cur.type === "LogicalExpression" && cur.operator === op) {
    return [...flattenLogical(cur.left, op), ...flattenLogical(cur.right, op)];
  }
  return [cur];
}

/** 判断语句或块是否仅包含 `preventDefault()` / `stopPropagation()` / 空 `return`（不触发业务提交）。 */
function isPureSuppression(/** @type {AnyNode | null | undefined} */ node) {
  if (!node) return true;
  const stmts = node.type === "BlockStatement" ? node.body ?? [] : [node];
  if (stmts.length === 0) return true;
  return stmts.every((/** @type {AnyNode} */ stmt) => {
    if (stmt.type === "ReturnStatement") return !stmt.argument;
    if (stmt.type !== "ExpressionStatement") return false;
    const expr = unwrap(stmt.expression);
    if (expr?.type !== "CallExpression") return false;
    const callee = unwrap(expr.callee);
    return (
      callee?.type === "MemberExpression" &&
      !callee.computed &&
      callee.property?.type === "Identifier" &&
      EVENT_SUPPRESS_METHODS.has(callee.property.name)
    );
  });
}

/** 判断语句是否必然提前 `return`。 */
function alwaysReturns(/** @type {AnyNode | null | undefined} */ node) {
  if (!node) return false;
  if (node.type === "ReturnStatement") return true;
  if (node.type === "BlockStatement") {
    return (node.body ?? []).some((/** @type {AnyNode} */ s) => s.type === "ReturnStatement");
  }
  return false;
}

/** 判断某条语句是否为“IME 合成态直接 return”守卫。 */
function isComposingEarlyReturn(/** @type {AnyNode | null | undefined} */ stmt) {
  if (!stmt || stmt.type !== "IfStatement" || stmt.alternate) return false;
  if (!alwaysReturns(stmt.consequent)) return false;
  return flattenLogical(stmt.test, "||").some((part) => isPositiveComposingCheck(part));
}

/** 检查当前节点是否位于外层 `!isComposing` 分支，或所在块之前已有 `if (isComposing) return;`。 */
function hasEnclosingOrPrecedingImeGuard(/** @type {AnyNode} */ ifNode) {
  let cur = ifNode;
  while (cur.parent) {
    const parent = cur.parent;
    if (
      parent.type === "FunctionDeclaration" ||
      parent.type === "FunctionExpression" ||
      parent.type === "ArrowFunctionExpression"
    ) {
      break;
    }
    if (parent.type === "IfStatement" && parent.consequent === cur) {
      if (flattenLogical(parent.test, "&&").some((part) => isNotComposingCheck(part))) {
        return true;
      }
    }
    if (parent.type === "BlockStatement" && Array.isArray(parent.body)) {
      const idx = parent.body.indexOf(cur);
      for (let i = 0; i < idx; i += 1) {
        if (isComposingEarlyReturn(parent.body[i])) return true;
      }
    }
    cur = parent;
  }
  return false;
}

/** @type {import("eslint").Rule.RuleModule} */
export const requireImeGuardOnEnterRule = {
  meta: {
    type: "problem",
    docs: {
      description: "监听 Enter 键触发非阻止类业务提交时必须校验 !event.nativeEvent.isComposing（H-056）",
    },
    schema: [],
    messages: {
      missingImeGuard:
        "监听 Enter 键触发操作时缺少 IME 合成态守卫（H-056）：请补充 `!event.nativeEvent.isComposing`（或在分支前加 `if (event.nativeEvent.isComposing) return;`），避免中文输入法选词回车误提交",
    },
  },
  create(context) {
    return {
      IfStatement(/** @type {AnyNode} */ node) {
        // 形式 1：`if (event.key === "Enter" && ...) { ... }`（跳过 `||` 多键 ARIA 控件激活与纯 preventDefault）
        const andParts = flattenLogical(node.test, "&&");
        if (andParts.some((part) => isEnterKeyCheck(part, "==="))) {
          if (isPureSuppression(node.consequent)) return;
          if (andParts.some((part) => isNotComposingCheck(part))) return;
          if (hasEnclosingOrPrecedingImeGuard(node)) return;
          const firstBodyStmt =
            node.consequent?.type === "BlockStatement" ? node.consequent.body?.[0] : null;
          if (isComposingEarlyReturn(firstBodyStmt)) return;
          context.report({ node: node.test, messageId: "missingImeGuard" });
          return;
        }

        // 形式 2：早返回反转守卫 `if (event.key !== "Enter" ...) return; handleSave();`
        const orParts = flattenLogical(node.test, "||");
        if (
          !node.alternate &&
          alwaysReturns(node.consequent) &&
          orParts.some((part) => isEnterKeyCheck(part, "!=="))
        ) {
          if (orParts.some((part) => isPositiveComposingCheck(part))) return;
          if (hasEnclosingOrPrecedingImeGuard(node)) return;
          const parent = node.parent;
          if (parent?.type === "BlockStatement" && Array.isArray(parent.body)) {
            const idx = parent.body.indexOf(node);
            const rest = parent.body.slice(idx + 1);
            if (rest.length === 0 || rest.every((/** @type {AnyNode} */ s) => isPureSuppression(s))) return;
            let guardedBeforeAction = false;
            for (const stmt of rest) {
              if (isComposingEarlyReturn(stmt)) {
                guardedBeforeAction = true;
                break;
              }
              if (!isPureSuppression(stmt)) break;
            }
            if (guardedBeforeAction) return;
          }
          context.report({ node: node.test, messageId: "missingImeGuard" });
        }
      },
    };
  },
};
