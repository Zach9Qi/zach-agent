// control-rhythm-helpers（G-15 / H-069 / H-070）：
// 承载 control-rhythm-guard.js 的 Tailwind 类名拆解、静态属性读取与 JSX 树遍历纯辅助函数。

// 圆形悬浮按钮（发送/停止/回底）与 Windows/Linux 窗口三键（rounded-none）不属于常规按钮尺寸档位。
const SPECIAL_BUTTON_GEOMETRY = new Set(["rounded-full", "rounded-none"]);
const WRAPPED_EXPR_TYPES = new Set([
  "JSXExpressionContainer",
  "ParenthesizedExpression",
  "TSAsExpression",
  "TSSatisfiesExpression",
]);
const MAX_BRANCH_COMBINATIONS = 32;

/** @typedef {{ type: string, [key: string]: any }} AnyNode */

export function stripVariantAndImportant(/** @type {string} */ token) {
  const cleaned = token.replace(/^!|!$/g, "");
  let depth = 0;
  let lastColon = -1;
  for (let i = 0; i < cleaned.length; i += 1) {
    const ch = cleaned[i];
    if (ch === "[" || ch === "(") depth += 1;
    else if (ch === "]" || ch === ")") depth -= 1;
    else if (ch === ":" && depth === 0) lastColon = i;
  }
  const hasVariant = lastColon >= 0;
  const rawUtility = hasVariant ? cleaned.slice(lastColon + 1) : cleaned;
  const base = rawUtility.replace(/^[!-]/, "");
  return { base, hasVariant };
}

/** 沿 ESLint 词法作用域链查找同名 const 声明的初始化表达式（忽略参数 prop 与非 const 变量，消除跨作用域串扰与声明顺序依赖）。 */
export function resolveScopedConstInit(/** @type {AnyNode} */ idNode, /** @type {any} */ startScope) {
  for (let scope = startScope; scope; scope = scope.upper) {
    const variable = scope.set?.get(idNode.name);
    if (!variable) continue;
    if (variable.defs.length !== 1) return null;
    const def = variable.defs[0];
    if (def?.type !== "Variable" || def.parent?.kind !== "const") return null;
    return def.node?.init ?? null;
  }
  return null;
}

function collectClassStrings(
  /** @type {AnyNode | null | undefined} */ node,
  /** @type {any} */ sourceCode,
  /** @type {string[]} */ out,
  /** @type {boolean} */ unconditionalOnly,
  /** @type {Set<AnyNode>} */ visited,
) {
  if (!node || visited.has(node)) return;
  visited.add(node);

  if (node.type === "Literal" && typeof node.value === "string") {
    out.push(node.value);
    return;
  }
  if (WRAPPED_EXPR_TYPES.has(node.type)) {
    collectClassStrings(node.expression, sourceCode, out, unconditionalOnly, visited);
    return;
  }
  if (node.type === "TemplateLiteral") {
    for (const q of node.quasis ?? []) {
      if (typeof q?.value?.cooked === "string") out.push(q.value.cooked);
    }
    if (!unconditionalOnly) {
      for (const expr of node.expressions ?? []) collectClassStrings(expr, sourceCode, out, false, visited);
    }
    return;
  }
  if (node.type === "Identifier") {
    const init = resolveScopedConstInit(node, sourceCode.getScope(node));
    if (init) collectClassStrings(init, sourceCode, out, unconditionalOnly, visited);
    return;
  }
  if (node.type === "CallExpression") {
    for (const arg of node.arguments ?? []) collectClassStrings(arg, sourceCode, out, unconditionalOnly, visited);
    return;
  }
  if (node.type === "ArrayExpression") {
    for (const el of node.elements ?? []) collectClassStrings(el, sourceCode, out, unconditionalOnly, visited);
    return;
  }
  if (node.type === "SpreadElement") {
    collectClassStrings(node.argument, sourceCode, out, unconditionalOnly, visited);
    return;
  }
  if (node.type === "ObjectExpression" && !unconditionalOnly) {
    for (const prop of node.properties ?? []) {
      if (prop.type === "Property") {
        if (!prop.computed && prop.key?.type === "Literal" && typeof prop.key.value === "string") {
          out.push(prop.key.value);
        }
        collectClassStrings(prop.value, sourceCode, out, false, visited);
      }
    }
    return;
  }
  if (!unconditionalOnly) {
    if (node.type === "ConditionalExpression") {
      collectClassStrings(node.consequent, sourceCode, out, false, visited);
      collectClassStrings(node.alternate, sourceCode, out, false, visited);
    } else if (node.type === "LogicalExpression") {
      collectClassStrings(node.left, sourceCode, out, false, visited);
      collectClassStrings(node.right, sourceCode, out, false, visited);
    }
  }
}

export function getClassTokens(
  /** @type {AnyNode} */ opening,
  /** @type {any} */ sourceCode,
  /** @type {boolean} */ unconditionalOnly,
) {
  /** @type {string[]} */
  const raw = [];
  for (const attr of opening?.attributes ?? []) {
    if (attr.type !== "JSXAttribute") continue;
    const name = attr.name?.name;
    if (name !== "className" && name !== "class") continue;
    collectClassStrings(attr.value, sourceCode, raw, unconditionalOnly, new Set());
  }
  return raw.flatMap((s) => s.split(/\s+/).filter(Boolean));
}

export function isSpecialButtonGeometry(/** @type {AnyNode} */ opening, /** @type {any} */ sourceCode) {
  return getClassTokens(opening, sourceCode, true).some((tok) => {
    const { base, hasVariant } = stripVariantAndImportant(tok);
    return !hasVariant && SPECIAL_BUTTON_GEOMETRY.has(base);
  });
}

export function isHorizontalFlexContainer(/** @type {AnyNode} */ opening, /** @type {any} */ sourceCode) {
  let hasFlex = false;
  let hasVerticalFlex = false;
  for (const tok of getClassTokens(opening, sourceCode, false)) {
    const { base } = stripVariantAndImportant(tok);
    if (base === "flex" || base === "inline-flex") hasFlex = true;
    else if (base === "flex-col" || base === "flex-col-reverse") hasVerticalFlex = true;
  }
  return hasFlex && !hasVerticalFlex;
}

export function inspectSizeProp(/** @type {AnyNode} */ opening) {
  let hasSpread = false;
  let hasDefinedSize = false;
  for (const attr of opening?.attributes ?? []) {
    if (attr.type === "JSXSpreadAttribute") {
      hasSpread = true;
      continue;
    }
    if (attr.type !== "JSXAttribute" || attr.name?.name !== "size") continue;
    if (attr.value === null || attr.value === undefined) continue;
    if (attr.value.type === "JSXExpressionContainer") {
      const expr = attr.value.expression;
      if (
        !expr ||
        (expr.type === "Identifier" && expr.name === "undefined") ||
        (expr.type === "Literal" && (expr.value === null || expr.value === ""))
      ) {
        continue;
      }
    }
    hasDefinedSize = true;
  }
  return { hasSpread, hasDefinedSize };
}

export function getJsxAttr(/** @type {AnyNode} */ opening, /** @type {string} */ propName) {
  /** @type {AnyNode | null} */
  let lastAttr = null;
  for (const attr of opening?.attributes ?? []) {
    if (attr.type === "JSXAttribute" && attr.name?.name === propName) lastAttr = attr;
  }
  return lastAttr;
}

/**
 * 静态提取字符串字面量（支持普通字面量、无插值模板字面量、类型断言包装与同作用域单定义 const）。
 * @returns {{ state: "missing" } | { state: "static", value: string } | { state: "dynamic" }}
 */
function resolveStaticStringExpr(
  /** @type {AnyNode | null | undefined} */ node,
  /** @type {any} */ sourceCode,
  /** @type {Set<AnyNode>} */ visited,
) {
  if (!node || visited.has(node)) return { state: "dynamic" };
  visited.add(node);
  try {
    if (node.type === "Literal") {
      if (node.value === null || node.value === "") return { state: "missing" };
      return typeof node.value === "string" ? { state: "static", value: node.value } : { state: "dynamic" };
    }
    if (node.type === "TemplateLiteral") {
      if ((node.expressions?.length ?? 0) === 0 && (node.quasis?.length ?? 0) === 1) {
        const cooked = node.quasis[0]?.value?.cooked;
        if (typeof cooked === "string") return cooked === "" ? { state: "missing" } : { state: "static", value: cooked };
      }
      return { state: "dynamic" };
    }
    if (WRAPPED_EXPR_TYPES.has(node.type)) return resolveStaticStringExpr(node.expression, sourceCode, visited);
    if (node.type === "Identifier") {
      if (node.name === "undefined") return { state: "missing" };
      const init = resolveScopedConstInit(node, sourceCode.getScope(node));
      return init ? resolveStaticStringExpr(init, sourceCode, visited) : { state: "dynamic" };
    }
    return { state: "dynamic" };
  } finally {
    visited.delete(node);
  }
}

/** @returns {{ state: "missing" } | { state: "static", value: string } | { state: "dynamic" }} */
export function readStaticStringAttr(
  /** @type {AnyNode} */ opening,
  /** @type {string} */ propName,
  /** @type {any} */ sourceCode,
) {
  /** @type {AnyNode | null} */
  let lastAttr = null;
  let spreadAfter = false;
  for (const attr of opening?.attributes ?? []) {
    if (attr.type === "JSXSpreadAttribute") {
      spreadAfter = true;
    } else if (attr.type === "JSXAttribute" && attr.name?.name === propName) {
      lastAttr = attr;
      spreadAfter = false;
    }
  }
  if (spreadAfter) return { state: "dynamic" };
  if (!lastAttr) return { state: "missing" };
  if (lastAttr.value === null || lastAttr.value === undefined) return { state: "dynamic" };
  if (lastAttr.value.type === "Literal") {
    if (typeof lastAttr.value.value !== "string") return { state: "dynamic" };
    return lastAttr.value.value === "" ? { state: "missing" } : { state: "static", value: lastAttr.value.value };
  }
  if (lastAttr.value.type === "JSXExpressionContainer") {
    return resolveStaticStringExpr(lastAttr.value.expression, sourceCode, new Set());
  }
  return { state: "dynamic" };
}

function isOnlyMeaningfulChild(/** @type {AnyNode} */ container, /** @type {AnyNode} */ target) {
  let meaningful = 0;
  let containsTarget = false;
  for (const child of container.children ?? []) {
    if (child.type === "JSXText") {
      if (child.value.trim().length > 0) meaningful += 1;
    } else if (child.type === "JSXExpressionContainer") {
      if (child.expression?.type !== "JSXEmptyExpression") {
        meaningful += 1;
        if (child === target) containsTarget = true;
      }
    } else {
      meaningful += 1;
      if (child === target) containsTarget = true;
    }
  }
  return meaningful === 1 && containsTarget;
}

/** 沿单子包装链向上收集全部直接包裹该控件的单子 JSXElement（穿透条件表达式与 JSXFragment，遇多子节点或非 JSX 容器停止）。 */
export function collectSingleChildWrappers(/** @type {AnyNode | null | undefined} */ childEl) {
  /** @type {AnyNode[]} */
  const wrappers = [];
  let cur = childEl;
  while (cur?.parent) {
    const p = cur.parent;
    if (
      p.type === "JSXExpressionContainer" ||
      p.type === "LogicalExpression" ||
      p.type === "ConditionalExpression" ||
      p.type === "ParenthesizedExpression"
    ) {
      cur = p;
      continue;
    }
    if (p.type === "JSXFragment") {
      if (!isOnlyMeaningfulChild(p, cur)) break;
      cur = p;
      continue;
    }
    if (p.type === "JSXElement") {
      if (!isOnlyMeaningfulChild(p, cur)) break;
      wrappers.push(p);
      cur = p;
      continue;
    }
    break;
  }
  return wrappers;
}

/** @param {AnyNode[][]} lists */
function dedupeBranches(lists) {
  let hasEmpty = false;
  /** @type {AnyNode[][]} */
  const out = [];
  for (const branch of lists) {
    if (branch.length === 0) {
      if (!hasEmpty) {
        hasEmpty = true;
        out.push(branch);
      }
    } else {
      out.push(branch);
    }
  }
  return out.length > 0 ? out : [[]];
}

/** @param {AnyNode[][]} acc @param {AnyNode[][]} next */
function combineBranchLists(acc, next) {
  if (next.every((branch) => branch.length === 0)) return acc;
  /** @type {AnyNode[][]} */
  const merged = [];
  for (const left of acc) {
    for (const right of next) {
      merged.push(right.length === 0 ? left : left.length === 0 ? right : [...left, ...right]);
      if (merged.length >= MAX_BRANCH_COMBINATIONS) return merged;
    }
  }
  return merged;
}

/**
 * 收集容器的直接 <Button> 子节点集合（按三元/回退互斥分支分组，避免误把永不同屏的互斥分支当并排）。
 * 穿透 JSXFragment / JSXExpressionContainer / LogicalExpression / ConditionalExpression / ParenthesizedExpression，
 * 遇非 Fragment 的子 JSXElement 即停止。
 * @returns {AnyNode[][]}
 */
export function collectDirectButtonBranches(
  /** @type {AnyNode | null | undefined} */ node,
  /** @type {Set<string>} */ buttonLocalNames,
  /** @type {any} */ sourceCode,
  /** @type {Set<AnyNode>} */ visited,
) {
  if (!node || visited.has(node)) return [[]];
  visited.add(node);
  try {
    if (node.type === "JSXElement") {
      const opening = node.openingElement;
      return opening?.name?.type === "JSXIdentifier" && buttonLocalNames.has(opening.name.name) ? [[opening]] : [[]];
    }
    if (node.type === "JSXFragment") {
      return collectDirectButtonBranchesFromChildren(node.children ?? [], buttonLocalNames, sourceCode, visited);
    }
    if (WRAPPED_EXPR_TYPES.has(node.type)) {
      return collectDirectButtonBranches(node.expression, buttonLocalNames, sourceCode, visited);
    }
    if (node.type === "LogicalExpression") {
      if (node.operator === "&&") return collectDirectButtonBranches(node.right, buttonLocalNames, sourceCode, visited);
      return dedupeBranches([
        ...collectDirectButtonBranches(node.left, buttonLocalNames, sourceCode, visited),
        ...collectDirectButtonBranches(node.right, buttonLocalNames, sourceCode, visited),
      ]);
    }
    if (node.type === "ConditionalExpression") {
      return dedupeBranches([
        ...collectDirectButtonBranches(node.consequent, buttonLocalNames, sourceCode, visited),
        ...collectDirectButtonBranches(node.alternate, buttonLocalNames, sourceCode, visited),
      ]);
    }
    if (node.type === "Identifier") {
      const init = resolveScopedConstInit(node, sourceCode.getScope(node));
      if (init) return collectDirectButtonBranches(init, buttonLocalNames, sourceCode, visited);
    }
    return [[]];
  } finally {
    visited.delete(node);
  }
}

/** @returns {AnyNode[][]} */
export function collectDirectButtonBranchesFromChildren(
  /** @type {AnyNode[]} */ children,
  /** @type {Set<string>} */ buttonLocalNames,
  /** @type {any} */ sourceCode,
  /** @type {Set<AnyNode>} */ visited,
) {
  /** @type {AnyNode[][]} */
  let acc = [[]];
  for (const child of children) {
    acc = combineBranchLists(acc, collectDirectButtonBranches(child, buttonLocalNames, sourceCode, visited));
  }
  return acc;
}

/** 递归收集 action 表达式 JSX 子树内的全部 <Button> 节点（不进入事件回调或非子元素属性）。 */
export function collectSubtreeButtons(
  /** @type {AnyNode | null | undefined} */ node,
  /** @type {Set<string>} */ buttonLocalNames,
  /** @type {any} */ sourceCode,
  /** @type {Set<AnyNode>} */ visited,
  /** @type {AnyNode[]} */ out,
) {
  if (!node || visited.has(node)) return;
  visited.add(node);
  try {
    if (node.type === "JSXElement") {
      const opening = node.openingElement;
      if (opening?.name?.type === "JSXIdentifier" && buttonLocalNames.has(opening.name.name)) {
        out.push(opening);
        return;
      }
      for (const child of node.children ?? []) collectSubtreeButtons(child, buttonLocalNames, sourceCode, visited, out);
      return;
    }
    if (node.type === "JSXFragment") {
      for (const child of node.children ?? []) collectSubtreeButtons(child, buttonLocalNames, sourceCode, visited, out);
      return;
    }
    if (WRAPPED_EXPR_TYPES.has(node.type)) {
      collectSubtreeButtons(node.expression, buttonLocalNames, sourceCode, visited, out);
      return;
    }
    if (node.type === "LogicalExpression") {
      collectSubtreeButtons(node.left, buttonLocalNames, sourceCode, visited, out);
      collectSubtreeButtons(node.right, buttonLocalNames, sourceCode, visited, out);
      return;
    }
    if (node.type === "ConditionalExpression") {
      collectSubtreeButtons(node.consequent, buttonLocalNames, sourceCode, visited, out);
      collectSubtreeButtons(node.alternate, buttonLocalNames, sourceCode, visited, out);
      return;
    }
    if (node.type === "ArrayExpression") {
      for (const el of node.elements ?? []) collectSubtreeButtons(el, buttonLocalNames, sourceCode, visited, out);
      return;
    }
    if (node.type === "Identifier") {
      const init = resolveScopedConstInit(node, sourceCode.getScope(node));
      if (init) collectSubtreeButtons(init, buttonLocalNames, sourceCode, visited, out);
    }
  } finally {
    visited.delete(node);
  }
}
