// arch-guard：前端架构复杂度棘轮（G-06）与基础 UI 全局 DOM 越界查询守卫（G-10）。
// 规则边界见 docs/quality/mechanical-guards.md，正反样例锁在 src/test/arch-guard.test.ts。
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { requireImeGuardOnEnterRule } from "./ime-enter-guard.js";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const BASELINE_PATH = path.join(REPO_ROOT, "harness", "arch-baseline.json");

const DEFAULT_MAX_STATES = 8;
const DEFAULT_MAX_REFS = 8;
const DEFAULT_MAX_PROPS = 15;

/** @returns {Record<string, { useState?: number, useRef?: number, props?: number }>} */
function loadDefaultComplexityBaseline() {
  try {
    const raw = JSON.parse(readFileSync(BASELINE_PATH, "utf8"));
    return raw && typeof raw.component_complexity === "object" && raw.component_complexity
      ? raw.component_complexity
      : {};
  } catch {
    return {};
  }
}

const DEFAULT_COMPLEXITY_BASELINE = loadDefaultComplexityBaseline();

/** 将绝对或相对文件路径规范化为相对仓库根的 posix 路径，用于命中 arch-baseline.json 键。 */
function normalizeRepoRelPath(/** @type {string} */ filename) {
  const norm = filename.replaceAll("\\", "/");
  const rootNorm = REPO_ROOT.replaceAll("\\", "/").replace(/\/$/, "");
  if (norm.toLowerCase().startsWith(`${rootNorm.toLowerCase()}/`)) {
    return norm.slice(rootNorm.length + 1);
  }
  return norm.replace(/^\.?\//, "");
}

/** @typedef {{ type: string, [key: string]: any }} AnyNode */

/** 递归解包 memo(...) / forwardRef(...) / React.memo(...) 等组件高阶包装，取内部函数节点。 */
function unwrapComponentFunction(/** @type {AnyNode | null | undefined} */ node) {
  if (!node) return null;
  if (node.type === "ArrowFunctionExpression" || node.type === "FunctionExpression") {
    return node;
  }
  if (node.type === "TSAsExpression" || node.type === "TSSatisfiesExpression" || node.type === "ParenthesizedExpression") {
    return unwrapComponentFunction(node.expression);
  }
  if (node.type === "CallExpression" && Array.isArray(node.arguments) && node.arguments.length > 0) {
    return unwrapComponentFunction(node.arguments[0]);
  }
  return null;
}

/** 递归汇总 TS 类型节点中显式声明的对象字面量字段数（支持直接对象与交叉类型，不展开外部 HTML 继承接口）。 */
function countTypeLiteralFields(/** @type {AnyNode | null | undefined} */ typeNode) {
  if (!typeNode) return 0;
  if (typeNode.type === "TSTypeLiteral" && Array.isArray(typeNode.members)) {
    return typeNode.members.filter(
      (m) => m.type === "TSPropertySignature" || m.type === "TSMethodSignature",
    ).length;
  }
  if (typeNode.type === "TSIntersectionType" && Array.isArray(typeNode.types)) {
    return typeNode.types.reduce((sum, item) => sum + countTypeLiteralFields(item), 0);
  }
  if (typeNode.type === "TSParenthesizedType") {
    return countTypeLiteralFields(typeNode.typeAnnotation);
  }
  return 0;
}

/** 统计单组件函数体直接调用的 useState / useRef 数量（不进入内部嵌套函数体）。 */
function countDirectHooks(
  /** @type {AnyNode} */ fnNode,
  /** @type {Set<string>} */ stateAliases,
  /** @type {Set<string>} */ refAliases,
  /** @type {Set<string>} */ reactNamespaces,
) {
  let states = 0;
  let refs = 0;
  if (!fnNode.body) return { states, refs };

  /** @param {AnyNode | null | undefined} node */
  function visit(node) {
    if (!node || typeof node !== "object") return;
    if (
      node.type === "FunctionDeclaration" ||
      node.type === "FunctionExpression" ||
      node.type === "ArrowFunctionExpression"
    ) {
      return;
    }
    if (node.type === "CallExpression" && node.callee) {
      const callee = node.callee;
      if (callee.type === "Identifier") {
        if (stateAliases.has(callee.name)) states += 1;
        else if (refAliases.has(callee.name)) refs += 1;
      } else if (
        callee.type === "MemberExpression" &&
        !callee.computed &&
        callee.object?.type === "Identifier" &&
        reactNamespaces.has(callee.object.name) &&
        callee.property?.type === "Identifier"
      ) {
        if (callee.property.name === "useState") states += 1;
        else if (callee.property.name === "useRef") refs += 1;
      }
    }
    for (const [key, value] of Object.entries(node)) {
      if (key === "parent" || key === "loc" || key === "range" || key === "tokens" || key === "comments") {
        continue;
      }
      if (Array.isArray(value)) {
        for (const item of value) {
          if (item && typeof item === "object" && typeof item.type === "string") visit(item);
        }
      } else if (value && typeof value === "object" && typeof value.type === "string") {
        visit(value);
      }
    }
  }

  if (fnNode.body.type === "BlockStatement" && Array.isArray(fnNode.body.body)) {
    for (const stmt of fnNode.body.body) visit(stmt);
  } else {
    visit(fnNode.body);
  }
  return { states, refs };
}

/** @type {import("eslint").Rule.RuleModule} */
const componentComplexityRule = {
  meta: {
    type: "problem",
    docs: {
      description: "限制 React 组件直接 useState/useRef 数量与 Props 字段数，存量按 arch-baseline.json 棘轮收紧（G-06）",
    },
    schema: [
      {
        type: "object",
        properties: {
          maxStates: { type: "integer", minimum: 1 },
          maxRefs: { type: "integer", minimum: 1 },
          maxProps: { type: "integer", minimum: 1 },
          baseline: { type: "object" },
        },
        additionalProperties: false,
      },
    ],
    messages: {
      tooManyStates:
        "组件 {{name}} 直接调用了 {{count}} 个 useState（上限 {{limit}}，G-06）：请将关联状态抽离到自定义 hook 或 reducer，避免组件状态爆炸",
      tooManyRefs:
        "组件 {{name}} 直接调用了 {{count}} 个 useRef（上限 {{limit}}，G-06）：请将 DOM/计时器引用收拢到自定义 hook 或单一状态 ref",
      tooManyProps:
        "{{name}} 声明了 {{count}} 个 Props 字段（上限 {{limit}}，G-06）：请按领域语义分组为子对象或拆分组件",
    },
  },
  create(context) {
    const opts = context.options[0] ?? {};
    const maxStates = opts.maxStates ?? DEFAULT_MAX_STATES;
    const maxRefs = opts.maxRefs ?? DEFAULT_MAX_REFS;
    const maxProps = opts.maxProps ?? DEFAULT_MAX_PROPS;
    const baseline = opts.baseline ?? DEFAULT_COMPLEXITY_BASELINE;
    const relPath = normalizeRepoRelPath(context.filename);

    const stateAliases = new Set(["useState"]);
    const refAliases = new Set(["useRef"]);
    const reactNamespaces = new Set(["React"]);

    /** @param {string} symbol @param {"useState" | "useRef" | "props"} metric @param {number} defaultMax */
    function limitFor(symbol, metric, defaultMax) {
      const entry = baseline[`${relPath}#${symbol}`];
      const override = entry?.[metric];
      return typeof override === "number" && override > defaultMax ? override : defaultMax;
    }

    /** @param {AnyNode} reportNode @param {string} name @param {AnyNode} fnNode */
    function checkComponent(reportNode, name, fnNode) {
      const { states, refs } = countDirectHooks(fnNode, stateAliases, refAliases, reactNamespaces);
      const stateLimit = limitFor(name, "useState", maxStates);
      if (states > stateLimit) {
        context.report({
          node: reportNode,
          messageId: "tooManyStates",
          data: { name, count: String(states), limit: String(stateLimit) },
        });
      }
      const refLimit = limitFor(name, "useRef", maxRefs);
      if (refs > refLimit) {
        context.report({
          node: reportNode,
          messageId: "tooManyRefs",
          data: { name, count: String(refs), limit: String(refLimit) },
        });
      }
      // 同步拦截未命名内联对象类型 Props（含带 `= {}` 默认值的解构参数），防止通过省去 interface FooProps 绕过 G-06。
      const firstParam = Array.isArray(fnNode.params) ? fnNode.params[0] : null;
      const paramTarget = firstParam?.type === "AssignmentPattern" ? firstParam.left : firstParam;
      const paramType = paramTarget?.typeAnnotation?.typeAnnotation;
      const inlineCount = countTypeLiteralFields(paramType);
      const propsLimit = limitFor(name, "props", maxProps);
      if (inlineCount > propsLimit) {
        context.report({
          node: firstParam,
          messageId: "tooManyProps",
          data: { name: `${name} 内联 Props`, count: String(inlineCount), limit: String(propsLimit) },
        });
      }
    }

    /** @param {AnyNode} node @param {string} name @param {number} count */
    function checkPropsType(node, name, count) {
      const limit = limitFor(name, "props", maxProps);
      if (count > limit) {
        context.report({
          node,
          messageId: "tooManyProps",
          data: { name, count: String(count), limit: String(limit) },
        });
      }
    }

    return {
      "Program:exit"(/** @type {AnyNode} */ program) {
        for (const stmt of program.body ?? []) {
          if (stmt.type !== "ImportDeclaration" || stmt.source?.value !== "react") continue;
          for (const spec of stmt.specifiers ?? []) {
            if (spec.type === "ImportNamespaceSpecifier" || spec.type === "ImportDefaultSpecifier") {
              reactNamespaces.add(spec.local.name);
            } else if (spec.type === "ImportSpecifier") {
              const imported = spec.imported?.name ?? spec.imported?.value;
              if (imported === "useState") stateAliases.add(spec.local.name);
              if (imported === "useRef") refAliases.add(spec.local.name);
            }
          }
        }

        for (const rawStmt of program.body ?? []) {
          const stmt =
            rawStmt.type === "ExportNamedDeclaration" && rawStmt.declaration
              ? rawStmt.declaration
              : rawStmt;

          if (stmt.type === "FunctionDeclaration" && stmt.id?.name && /^[A-Z]/.test(stmt.id.name)) {
            checkComponent(stmt.id, stmt.id.name, stmt);
            continue;
          }
          if (stmt.type === "ExportDefaultDeclaration" && stmt.declaration) {
            const decl = stmt.declaration;
            if (decl.type === "FunctionDeclaration") {
              const name = decl.id?.name ?? "default";
              if (name === "default" || /^[A-Z]/.test(name)) checkComponent(decl.id ?? decl, name, decl);
            } else {
              const unwrapped = unwrapComponentFunction(decl);
              if (unwrapped) {
                const name = unwrapped.id?.name ?? "default";
                checkComponent(decl, name, unwrapped);
              }
            }
            continue;
          }
          if (stmt.type === "VariableDeclaration") {
            for (const decl of stmt.declarations ?? []) {
              if (decl.id?.type === "Identifier" && /^[A-Z]/.test(decl.id.name) && decl.init) {
                const unwrapped = unwrapComponentFunction(decl.init);
                if (unwrapped) checkComponent(decl.id, decl.id.name, unwrapped);
              }
            }
            continue;
          }
          if (stmt.type === "TSInterfaceDeclaration" && stmt.id?.name && /Props$/.test(stmt.id.name)) {
            const members = stmt.body?.body ?? [];
            const count = members.filter(
              (/** @type {AnyNode} */ m) => m.type === "TSPropertySignature" || m.type === "TSMethodSignature",
            ).length;
            checkPropsType(stmt.id, stmt.id.name, count);
            continue;
          }
          if (stmt.type === "TSTypeAliasDeclaration" && stmt.id?.name && /Props$/.test(stmt.id.name)) {
            const count = countTypeLiteralFields(stmt.typeAnnotation);
            checkPropsType(stmt.id, stmt.id.name, count);
          }
        }
      },
    };
  },
};

// ---- G-10：src/lib/ui/ 禁止全局 DOM 查询（仅放行 label[for=...] 无障碍标签关联） ----

const GLOBAL_DOM_QUERY_METHODS = new Set([
  "querySelector",
  "querySelectorAll",
  "getElementById",
  "getElementsByClassName",
  "getElementsByTagName",
  "getElementsByTagNameNS",
  "getElementsByName",
]);
const WINDOW_ROOTS = new Set(["window", "globalThis", "self"]);
const DOC_ROOT_PROPS = new Set(["body", "documentElement", "head"]);
const LABEL_FOR_LITERAL = /^label\[for=(?:"[^"\s,]+"|'[^'\s,]+'|[A-Za-z0-9_:\\-]+)\]$/;

/** 判断成员访问属性名（支持点访问与静态字面量下标访问）。 */
function staticPropertyName(/** @type {AnyNode} */ member) {
  if (!member || member.type !== "MemberExpression") return null;
  if (!member.computed) {
    return member.property?.type === "Identifier" ? member.property.name : null;
  }
  if (member.property?.type === "Literal" && typeof member.property.value === "string") {
    return member.property.value;
  }
  if (
    member.property?.type === "TemplateLiteral" &&
    member.property.expressions?.length === 0 &&
    member.property.quasis?.length === 1
  ) {
    return member.property.quasis[0]?.value?.cooked ?? null;
  }
  return null;
}

/** 剥离 ChainExpression / 括号，判断表达式是否指向全局 document 或 document.{body,documentElement,head} 或 *.ownerDocument。 */
function isGlobalDocumentTarget(/** @type {AnyNode | null | undefined} */ rawNode, /** @type {Set<string>} */ docAliases) {
  const node = rawNode?.type === "ChainExpression" ? rawNode.expression : rawNode;
  if (!node) return false;
  if (node.type === "Identifier") {
    return node.name === "document" || docAliases.has(node.name);
  }
  if (node.type === "MemberExpression") {
    const prop = staticPropertyName(node);
    if (!prop) return false;
    if (prop === "ownerDocument") return true;
    if (prop === "document" && node.object?.type === "Identifier" && WINDOW_ROOTS.has(node.object.name)) {
      return true;
    }
    if (DOC_ROOT_PROPS.has(prop) && isGlobalDocumentTarget(node.object, docAliases)) {
      return true;
    }
  }
  return false;
}

/** 唯一白名单：querySelector(`label[for="${...}"]`) 或 querySelector('label[for="..."]') 无障碍标签关联。 */
function isWhitelistedLabelForQuery(/** @type {string} */ method, /** @type {AnyNode | undefined} */ firstArg) {
  if (method !== "querySelector" || !firstArg) return false;
  if (firstArg.type === "Literal" && typeof firstArg.value === "string") {
    return LABEL_FOR_LITERAL.test(firstArg.value.trim());
  }
  if (firstArg.type === "TemplateLiteral") {
    const quasis = firstArg.quasis ?? [];
    const exprs = firstArg.expressions ?? [];
    if (exprs.length === 0 && quasis.length === 1) {
      return LABEL_FOR_LITERAL.test((quasis[0]?.value?.cooked ?? "").trim());
    }
    if (exprs.length === 1 && quasis.length === 2) {
      const head = quasis[0]?.value?.cooked ?? "";
      const tail = quasis[1]?.value?.cooked ?? "";
      return (
        (head === 'label[for="' && tail === '"]') ||
        (head === "label[for='" && tail === "']") ||
        (head === "label[for=" && tail === "]")
      );
    }
  }
  return false;
}

/** @type {import("eslint").Rule.RuleModule} */
const noGlobalDomQueryRule = {
  meta: {
    type: "problem",
    docs: {
      description: "禁止 src/lib/ui/ 通过全局 document 查询外部业务 DOM，仅放行 label[for=...] 无障碍关联（G-10）",
    },
    schema: [],
    messages: {
      globalDomQuery:
        "基础 UI 原语（src/lib/ui/）禁止全局 DOM 查询 `{{method}}(...)`（G-10）：请限定在组件自身 ref.current 内查询或通过 props 传入关联目标（仅 label[for=...] 无障碍关联放行）",
    },
  },
  create(context) {
    /** @type {Set<string>} */
    const docAliases = new Set();
    /** @type {Map<string, string>} */
    const destructuredQueryFns = new Map();

    return {
      VariableDeclarator(/** @type {AnyNode} */ node) {
        if (!node.init) return;
        if (node.id?.type === "Identifier" && isGlobalDocumentTarget(node.init, docAliases)) {
          docAliases.add(node.id.name);
        } else if (node.id?.type === "ObjectPattern" && isGlobalDocumentTarget(node.init, docAliases)) {
          for (const prop of node.id.properties ?? []) {
            if (prop.type !== "Property" || prop.computed) continue;
            const key = prop.key?.name ?? (typeof prop.key?.value === "string" ? prop.key.value : null);
            const local = prop.value?.type === "Identifier" ? prop.value.name : null;
            if (key && local && GLOBAL_DOM_QUERY_METHODS.has(key)) {
              destructuredQueryFns.set(local, key);
            }
          }
        }
      },
      CallExpression(/** @type {AnyNode} */ node) {
        const callee = node.callee?.type === "ChainExpression" ? node.callee.expression : node.callee;
        if (!callee) return;
        if (callee.type === "Identifier") {
          const origMethod = destructuredQueryFns.get(callee.name);
          if (origMethod && !isWhitelistedLabelForQuery(origMethod, node.arguments?.[0])) {
            context.report({ node, messageId: "globalDomQuery", data: { method: origMethod } });
          }
          return;
        }
        if (callee.type !== "MemberExpression") return;
        const method = staticPropertyName(callee);
        if (!method || !GLOBAL_DOM_QUERY_METHODS.has(method)) return;
        if (!isGlobalDocumentTarget(callee.object, docAliases)) return;
        if (isWhitelistedLabelForQuery(method, node.arguments?.[0])) return;
        context.report({ node, messageId: "globalDomQuery", data: { method } });
      },
    };
  },
};

export default {
  meta: { name: "arch-guard" },
  rules: {
    "component-complexity": componentComplexityRule,
    "no-global-dom-query": noGlobalDomQueryRule,
    "require-ime-guard-on-enter": requireImeGuardOnEnterRule,
  },
};
