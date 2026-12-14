// control-rhythm-guard（G-15 / H-069）：
// 机械守卫控件尺寸档位与宽度体系，防止业务代码绕过原语尺寸造成同屏按钮高矮参差、输入框魔法宽度漂移：
// 1) missingButtonSize：来自 src/lib/ui/button 的 <Button> 须显式传 size 档位（圆形悬浮钮 rounded-full 与窗口三键 rounded-none 除外）；
// 2) buttonSizeOverride：已传 size（或含属性展开）的 <Button> / <SegmentedControl> 禁止通过 className 覆写高度/纵向内边距/字号；
// 3) magicControlWidth：禁止在受控输入/选择/搜索原语外层套单子魔法宽度包装盒（如 max-w-[260px]），宽度须走 CONTROL_WIDTH_CLASS 档位或流式填满。
// 存量违规登记在 harness/arch-baseline.json#control_rhythm 棘轮只减不增，任何新增违规立即阻断。
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const BASELINE_PATH = path.join(REPO_ROOT, "harness", "arch-baseline.json");
const DOC = "docs/design/anti-patterns.md 第 1 节与 docs/quality/mechanical-guards.md（G-15）";

const BUTTON_MODULE = "src/lib/ui/button";
const SEGMENTED_MODULE = "src/lib/ui/segmented-control";
const CONTROLLED_INPUT_MODULES = new Map([
  ["src/lib/ui/search-field", new Set(["SearchField"])],
  ["src/lib/ui/select", new Set(["Select"])],
  ["src/lib/ui/text-field", new Set(["TextField", "FieldCluster"])],
  ["src/features/settings/DefaultModelPicker", new Set(["DefaultModelPicker"])],
]);

// 圆形悬浮按钮（发送/停止/回底）与 Windows/Linux 窗口三键（rounded-none）不属于常规按钮尺寸档位。
const SPECIAL_BUTTON_GEOMETRY = new Set(["rounded-full", "rounded-none"]);

// 已声明 size（或透传展开）的 <Button> / <SegmentedControl> 禁止通过 className 覆盖高度、纵向内边距或字号档位。
const SIZE_OVERRIDE_CLASS =
  /^(?:(?:h|min-h|max-h|size)-(?:\d|\[|px$|full$|auto$|fit$|min$|max$|screen$|svh$|dvh$|lvh$)|(?:p|py|pt|pb)-(?:\d|\[|px$)|text-(?:meta|ui|body|heading|title|code)$)/;

// 单子包裹受控输入/选择/搜索框的容器禁止手写非档位宽度；放行 w-full / w-auto / max-w-full / min-w-0 与 CONTROL_WIDTH_CLASS（w-60 / w-24）。
const WIDTH_CLASS = /^(?:w|min-w|max-w)-/;
const ALLOWED_WRAPPER_WIDTH = new Set(["w-full", "w-auto", "w-60", "w-24", "max-w-full", "min-w-0"]);

/** @typedef {{ type: string, [key: string]: any }} AnyNode */

/** @returns {Record<string, number>} */
function loadDefaultControlRhythmBaseline() {
  try {
    const raw = JSON.parse(readFileSync(BASELINE_PATH, "utf8"));
    return raw && typeof raw.control_rhythm === "object" && raw.control_rhythm
      ? raw.control_rhythm
      : {};
  } catch {
    return {};
  }
}

const DEFAULT_BASELINE = loadDefaultControlRhythmBaseline();

function normalizeRepoRelPath(/** @type {string} */ filename) {
  const norm = filename.replaceAll("\\", "/");
  const rootNorm = REPO_ROOT.replaceAll("\\", "/").replace(/\/$/, "");
  if (norm.toLowerCase().startsWith(`${rootNorm.toLowerCase()}/`)) {
    return norm.slice(rootNorm.length + 1);
  }
  return norm.replace(/^\.?\//, "");
}

/** 将 import 源路径解析为相对仓库根且不含扩展名的 posix 路径（支持 @/ 别名与相对路径）。 */
function resolveImportModulePath(/** @type {string} */ importerRelPath, /** @type {string} */ source) {
  let target;
  if (source.startsWith("@/")) {
    target = `src/${source.slice(2)}`;
  } else if (source.startsWith(".")) {
    target = path.posix.normalize(path.posix.join(path.posix.dirname(importerRelPath), source));
  } else {
    return null;
  }
  return target.replace(/\.(?:[cm]?[jt]sx?)$/, "");
}

function stripVariantAndImportant(/** @type {string} */ token) {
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
function resolveScopedConstInit(/** @type {AnyNode} */ idNode, /** @type {any} */ startScope) {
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
  if (node.type === "JSXExpressionContainer") {
    collectClassStrings(node.expression, sourceCode, out, unconditionalOnly, visited);
    return;
  }
  if (node.type === "TemplateLiteral") {
    for (const q of node.quasis ?? []) {
      if (typeof q?.value?.cooked === "string") out.push(q.value.cooked);
    }
    if (!unconditionalOnly) {
      for (const expr of node.expressions ?? []) {
        collectClassStrings(expr, sourceCode, out, false, visited);
      }
    }
    return;
  }
  if (node.type === "Identifier") {
    const scope = sourceCode.getScope(node);
    const init = resolveScopedConstInit(node, scope);
    if (init) {
      collectClassStrings(init, sourceCode, out, unconditionalOnly, visited);
    }
    return;
  }
  if (
    node.type === "TSAsExpression" ||
    node.type === "TSSatisfiesExpression" ||
    node.type === "ParenthesizedExpression"
  ) {
    collectClassStrings(node.expression, sourceCode, out, unconditionalOnly, visited);
    return;
  }
  if (node.type === "CallExpression") {
    for (const arg of node.arguments ?? []) {
      collectClassStrings(arg, sourceCode, out, unconditionalOnly, visited);
    }
    return;
  }
  if (node.type === "ArrayExpression") {
    for (const el of node.elements ?? []) {
      collectClassStrings(el, sourceCode, out, unconditionalOnly, visited);
    }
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

function getClassTokens(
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

function inspectSizeProp(/** @type {AnyNode} */ opening) {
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
function collectSingleChildWrappers(/** @type {AnyNode | null | undefined} */ childEl) {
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

/** @type {import("eslint").Rule.RuleModule} */
export const controlRhythmRule = {
  meta: {
    type: "problem",
    docs: {
      description: "守卫 Button 尺寸档位与受控输入原语宽度体系，存量按 arch-baseline.json#control_rhythm 棘轮收紧（G-15）",
    },
    schema: [
      {
        type: "object",
        properties: {
          baseline: {
            type: "object",
            additionalProperties: { type: "integer", minimum: 0 },
          },
        },
        additionalProperties: false,
      },
    ],
    messages: {
      missingButtonSize: `Button 必须显式传入 size 档位（xs / sm / md / icon-xs / icon-sm / icon-md），禁止省略后靠 className 手写高度（圆形悬浮钮 rounded-full 与窗口三键 rounded-none 除外）{{budgetNote}}，见 ${DOC}`,
      buttonSizeOverride: `<{{component}}> 已走尺寸档位，禁止在 className 中覆写高度/纵向内边距/字号（命中 "{{tokens}}"），请直接切换对应 size 档位{{budgetNote}}，见 ${DOC}`,
      magicControlWidth: `受控输入/选择/搜索组件 <{{component}}> 外层容器禁止手写非档位魔法宽度 "{{tokens}}"：请改用 CONTROL_WIDTH_CLASS（w-60 field / w-24 compact / w-full fill）或流式布局{{budgetNote}}，见 ${DOC}`,
    },
  },
  create(context) {
    const options = context.options[0] ?? {};
    const baseline = options.baseline ?? DEFAULT_BASELINE;
    const relPath = normalizeRepoRelPath(context.filename ?? "");
    const sourceCode = context.sourceCode;

    /** @type {Set<string>} */
    const buttonLocalNames = new Set();
    /** @type {Set<string>} */
    const segmentedLocalNames = new Set();
    /** @type {Map<string, string>} */
    const controlledInputLocalNames = new Map();

    /** @type {AnyNode[]} */
    const candidateOpenings = [];

    return {
      ImportDeclaration(/** @type {AnyNode} */ node) {
        if (node.importKind === "type") return;
        const source = node.source?.value;
        if (typeof source !== "string") return;
        const resolved = resolveImportModulePath(relPath, source);
        if (!resolved) return;

        for (const spec of node.specifiers ?? []) {
          if (spec.type !== "ImportSpecifier" || spec.importKind === "type") continue;
          const imported = spec.imported?.name ?? spec.imported?.value;
          const local = spec.local?.name;
          if (typeof imported !== "string" || typeof local !== "string") continue;

          if (resolved === BUTTON_MODULE && imported === "Button") {
            buttonLocalNames.add(local);
          } else if (resolved === SEGMENTED_MODULE && imported === "SegmentedControl") {
            segmentedLocalNames.add(local);
          } else {
            const allowedExports = CONTROLLED_INPUT_MODULES.get(resolved);
            if (allowedExports?.has(imported)) {
              controlledInputLocalNames.set(local, imported);
            }
          }
        }
      },

      JSXOpeningElement(/** @type {AnyNode} */ opening) {
        if (opening.name?.type !== "JSXIdentifier") return;
        candidateOpenings.push(opening);
      },

      "Program:exit"() {
        /** @type {Array<{ node: AnyNode, messageId: string, data: Record<string, string> }>} */
        const violations = [];
        /** @type {Set<AnyNode>} */
        const reportedWrappers = new Set();

        for (const opening of candidateOpenings) {
          const tag = opening.name.name;

          if (buttonLocalNames.has(tag)) {
            const { hasSpread, hasDefinedSize } = inspectSizeProp(opening);
            const unconditionalTokens = getClassTokens(opening, sourceCode, true);
            const isSpecialGeometry = unconditionalTokens.some((tok) => {
              const { base, hasVariant } = stripVariantAndImportant(tok);
              return !hasVariant && SPECIAL_BUTTON_GEOMETRY.has(base);
            });

            if (isSpecialGeometry) continue;
            if (!hasDefinedSize && !hasSpread) {
              violations.push({
                node: opening.name,
                messageId: "missingButtonSize",
                data: {},
              });
              continue;
            }

            // 已显式传 size 或经 {...props} 透传时，仍须拦截 className 覆写高度/纵向内边距/字号。
            const allTokens = getClassTokens(opening, sourceCode, false);
            const badOverrides = allTokens.filter((tok) => {
              const { base } = stripVariantAndImportant(tok);
              return SIZE_OVERRIDE_CLASS.test(base);
            });
            if (badOverrides.length > 0) {
              violations.push({
                node: opening.name,
                messageId: "buttonSizeOverride",
                data: { component: "Button", tokens: [...new Set(badOverrides)].join(" ") },
              });
            }
            continue;
          }

          if (segmentedLocalNames.has(tag)) {
            const allTokens = getClassTokens(opening, sourceCode, false);
            const badOverrides = allTokens.filter((tok) => {
              const { base } = stripVariantAndImportant(tok);
              return SIZE_OVERRIDE_CLASS.test(base);
            });
            if (badOverrides.length > 0) {
              violations.push({
                node: opening.name,
                messageId: "buttonSizeOverride",
                data: { component: "SegmentedControl", tokens: [...new Set(badOverrides)].join(" ") },
              });
              continue;
            }
            const badSelfWidths = allTokens.filter((tok) => {
              const { base } = stripVariantAndImportant(tok);
              return WIDTH_CLASS.test(base) && !ALLOWED_WRAPPER_WIDTH.has(base);
            });
            if (badSelfWidths.length > 0) {
              violations.push({
                node: opening.name,
                messageId: "magicControlWidth",
                data: { component: "SegmentedControl", tokens: [...new Set(badSelfWidths)].join(" ") },
              });
            }
            continue;
          }

          const canonicalInputName = controlledInputLocalNames.get(tag);
          if (canonicalInputName) {
            const wrappers = collectSingleChildWrappers(opening.parent);
            for (const wrapperEl of wrappers) {
              if (reportedWrappers.has(wrapperEl)) continue;
              const parentTokens = getClassTokens(wrapperEl.openingElement, sourceCode, false);
              const badWidths = parentTokens.filter((tok) => {
                const { base } = stripVariantAndImportant(tok);
                return WIDTH_CLASS.test(base) && !ALLOWED_WRAPPER_WIDTH.has(base);
              });
              if (badWidths.length > 0) {
                reportedWrappers.add(wrapperEl);
                violations.push({
                  node: wrapperEl.openingElement,
                  messageId: "magicControlWidth",
                  data: {
                    component: canonicalInputName,
                    tokens: [...new Set(badWidths)].join(" "),
                  },
                });
              }
            }
          }
        }

        const limit = Object.prototype.hasOwnProperty.call(baseline, relPath)
          ? Number(baseline[relPath])
          : 0;
        if (violations.length <= limit) return;
        const budgetNote =
          limit > 0 ? `（当前文件共 ${violations.length} 处，基线上限 ${limit}，禁止新增）` : "";
        for (const item of violations) {
          context.report({
            node: item.node,
            messageId: item.messageId,
            data: { ...item.data, budgetNote },
          });
        }
      },
    };
  },
};
