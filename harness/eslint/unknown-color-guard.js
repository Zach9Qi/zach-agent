// H-071：拦截未在 src/styles.css @theme 声明的语义颜色或字号类（如 bg-surface-muted、border-border、text-sm）。
// src/styles.css 清空了 Tailwind 默认 --color-* 与 --text-* 命名空间，误写未声明类名时 TS/ESLint 均不报错，
// 编译期静默失效（透明背景或暗色模式下退回 currentColor 刺眼边框）。

const COLOR_KEYWORDS = new Set(["transparent", "current", "inherit"]);

// 长前缀排在短前缀之前，避免 border-t-hairline 被拆成 prefix="border" + suffix="t-hairline"。
const COLOR_CLASS_PREFIXES = [
  "border-x",
  "border-y",
  "border-t",
  "border-r",
  "border-b",
  "border-l",
  "border-s",
  "border-e",
  "ring-offset",
  "inset-ring",
  "bg",
  "text",
  "border",
  "divide",
  "outline",
  "ring",
  "fill",
  "stroke",
  "decoration",
  "accent",
  "caret",
  "placeholder",
];

const BORDER_SIDE_PREFIXES = new Set([
  "border-x",
  "border-y",
  "border-t",
  "border-r",
  "border-b",
  "border-l",
  "border-s",
  "border-e",
]);

const BG_NON_COLOR_EXACT = new Set([
  "none",
  "auto",
  "cover",
  "contain",
  "fixed",
  "local",
  "scroll",
  "top",
  "bottom",
  "left",
  "right",
  "center",
  "top-left",
  "top-right",
  "bottom-left",
  "bottom-right",
  "left-top",
  "left-bottom",
  "right-top",
  "right-bottom",
  "repeat",
  "no-repeat",
  "repeat-x",
  "repeat-y",
  "repeat-round",
  "repeat-space",
  "origin-border",
  "origin-padding",
  "origin-content",
  "clip-border",
  "clip-padding",
  "clip-content",
  "clip-text",
  "radial",
  "conic",
]);
const BG_NON_COLOR_PREFIX = /^(?:blend|linear|radial|conic|gradient|position|size)-/;

const TEXT_NON_COLOR_EXACT = new Set([
  "left",
  "center",
  "right",
  "justify",
  "start",
  "end",
  "wrap",
  "nowrap",
  "balance",
  "pretty",
  "ellipsis",
  "clip",
]);

const BORDER_NON_COLOR_EXACT = new Set([
  "x",
  "y",
  "t",
  "r",
  "b",
  "l",
  "s",
  "e",
  "solid",
  "dashed",
  "dotted",
  "double",
  "hidden",
  "none",
  "collapse",
  "separate",
]);

const DIVIDE_NON_COLOR_EXACT = new Set([
  "x",
  "y",
  "x-reverse",
  "y-reverse",
  "solid",
  "dashed",
  "dotted",
  "double",
  "none",
]);

const OUTLINE_NON_COLOR_EXACT = new Set(["none", "solid", "dashed", "dotted", "double", "hidden"]);
const DECORATION_NON_COLOR_EXACT = new Set([
  "solid",
  "double",
  "dotted",
  "dashed",
  "wavy",
  "auto",
  "from-font",
  "clone",
  "slice",
]);

const CLASS_HELPER_CALLS = new Set(["cn", "clsx", "cva", "twMerge", "classNames"]);
const LOWER_KEBAB = /^[a-z0-9-]+$/;

/**
 * 提取 CSS 源码中全部 `@theme { ... }` 块里声明的有效颜色名与字号名（忽略 `initial` 复位项与配套属性）。
 * @param {string} cssSource
 */
export function extractDeclaredThemeSets(cssSource) {
  const stripped = cssSource.replace(/\/\*[\s\S]*?\*\//g, "");
  /** @type {Set<string>} */
  const colors = new Set();
  /** @type {Set<string>} */
  const texts = new Set();

  const headerRe = /(?:^|[\s}])@theme\s*\{/g;
  let match;
  while ((match = headerRe.exec(stripped)) !== null) {
    const bodyStart = match.index + match[0].length;
    let depth = 1;
    let end = bodyStart;
    for (; end < stripped.length; end += 1) {
      if (stripped[end] === "{") depth += 1;
      else if (stripped[end] === "}") depth -= 1;
      if (depth === 0) break;
    }
    if (depth !== 0) continue;
    // 剔除内嵌块（如 @keyframes { ... }），避免误扫子规则声明。
    const body = stripNestedBlocks(stripped.slice(bodyStart, end));
    for (const m of body.matchAll(/--color-([a-z][a-z0-9-]*)\s*:\s*([^;]+);/g)) {
      const name = m[1];
      const val = m[2]?.trim();
      if (name && val && val !== "initial") colors.add(name);
    }
    for (const m of body.matchAll(/--text-([a-z][a-z0-9-]*)\s*:\s*([^;]+);/g)) {
      const name = m[1];
      const val = m[2]?.trim();
      if (name && !name.includes("--") && val && val !== "initial") texts.add(name);
    }
    headerRe.lastIndex = end + 1;
  }

  return { colors, texts };
}

/** @param {string} text */
function stripNestedBlocks(text) {
  let out = "";
  let depth = 0;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (ch === "{") depth += 1;
    else if (ch === "}") depth = Math.max(0, depth - 1);
    else if (depth === 0) out += ch;
  }
  return out;
}

/**
 * 判断某个前缀的后缀是否属于 Tailwind 内置非颜色工具类。
 * @param {string} prefix
 * @param {string} suffix
 * @param {ReadonlySet<string>} themeTexts
 */
function isAllowedNonColorSuffix(prefix, suffix, themeTexts) {
  if (BORDER_SIDE_PREFIXES.has(prefix)) return /^\d+$/.test(suffix);
  switch (prefix) {
    case "bg":
      return BG_NON_COLOR_EXACT.has(suffix) || BG_NON_COLOR_PREFIX.test(suffix);
    case "text":
      return (
        themeTexts.has(suffix) ||
        TEXT_NON_COLOR_EXACT.has(suffix) ||
        suffix === "shadow" ||
        suffix.startsWith("shadow-")
      );
    case "border":
      return (
        /^\d+$/.test(suffix) ||
        BORDER_NON_COLOR_EXACT.has(suffix) ||
        /^spacing-(?:[xy]-)?(?:\d+|px)$/.test(suffix)
      );
    case "divide":
      return DIVIDE_NON_COLOR_EXACT.has(suffix) || /^[xy]-\d+$/.test(suffix);
    case "outline":
      return /^\d+$/.test(suffix) || OUTLINE_NON_COLOR_EXACT.has(suffix) || /^offset-\d+$/.test(suffix);
    case "ring":
      return /^\d+$/.test(suffix) || suffix === "inset";
    case "ring-offset":
    case "inset-ring":
      return /^\d+$/.test(suffix);
    case "fill":
      return suffix === "none";
    case "stroke":
      return suffix === "none" || /^\d+(?:\.\d+)?$/.test(suffix);
    case "decoration":
      return /^\d+$/.test(suffix) || DECORATION_NON_COLOR_EXACT.has(suffix);
    case "accent":
    case "caret":
      return suffix === "auto";
    default:
      return false;
  }
}

/** @typedef {{ type: string, parent?: AnyNode | null, callee?: AnyNode, name?: unknown, quasis?: AnyNode[], tail?: boolean, value?: { raw?: string, cooked?: string } }} AnyNode */

/**
 * 判断节点是否位于明确的 Tailwind 类名上下文中（排除业务对象里的单 token 枚举如 `{ type: "text-delta" }`）。
 * @param {AnyNode} node
 * @param {string[]} tokens
 * @param {number} index
 * @param {{
 *   classSlot: (node: AnyNode) => string | null,
 *   classPassThrough: ReadonlySet<string>,
 *   classTokenRe: RegExp,
 *   classMarkerRe: RegExp,
 *   wordClassRe: RegExp,
 * }} helpers
 */
export function isDeclaredColorClassContext(node, tokens, index, helpers) {
  if (helpers.classSlot(node) === "class") return true;
  if (isInsideClassHelperCall(node, helpers.classPassThrough)) return true;
  if (tokens.length < 2) return false;
  const plain = tokens.map((t) => t.replace(/\[[^\]]*\]/g, ""));
  return (
    plain.every((t) => helpers.classTokenRe.test(t)) &&
    tokens.some((t, i) => i !== index && (helpers.classMarkerRe.test(t) || helpers.wordClassRe.test(t)))
  );
}

/** @param {AnyNode} node @param {ReadonlySet<string>} passThrough */
function isInsideClassHelperCall(node, passThrough) {
  for (let parent = node.parent; parent; parent = parent.parent) {
    if (parent.type === "CallExpression") {
      const callee = parent.callee;
      if (callee?.type === "Identifier" && typeof callee.name === "string" && CLASS_HELPER_CALLS.has(callee.name)) {
        return true;
      }
      return false;
    }
    if (!passThrough.has(parent.type)) return false;
  }
  return false;
}

/**
 * 模板字符串插值紧邻的残缺 token（如 `` `bg-${tone}` `` 里的 `bg-`）不能按完整类名判错。
 * @param {AnyNode} node
 * @param {string} text
 * @param {number} index
 * @param {number} tokenCount
 */
export function isAdjacentToTemplateInterpolation(node, text, index, tokenCount) {
  if (node.type !== "TemplateElement") return false;
  const quasis = node.parent?.type === "TemplateLiteral" ? node.parent.quasis : null;
  const isFirstQuasi = Array.isArray(quasis) ? quasis[0] === node : true;
  if (!isFirstQuasi && index === 0 && !/^\s/.test(text)) return true;
  if (!node.tail && index === tokenCount - 1 && !/\s$/.test(text)) return true;
  return false;
}

/**
 * 创建 H-071 检测器：返回未声明语义颜色/字号类时的错误信息数据，合法或非颜色类返回 null。
 * @param {string} cssSource
 */
export function createUnknownColorChecker(cssSource) {
  const { colors, texts } = extractDeclaredThemeSets(cssSource);
  if (colors.size === 0) {
    throw new Error("design-guard：没能从 src/styles.css 的 @theme 读到 --color-* 语义色，检查样式真相源");
  }

  /**
   * @param {string} base 已剥离变体、重要标记、负号与透明度修饰符的工具类本体
   * @returns {boolean} 是否为未声明的语义颜色或字号类
   */
  return function isUndeclaredColorOrTextClass(base) {
    if (!base || base.includes("[") || base.includes("(")) return false;
    for (const prefix of COLOR_CLASS_PREFIXES) {
      const head = `${prefix}-`;
      if (!base.startsWith(head)) continue;
      const suffix = base.slice(head.length);
      if (!suffix || !LOWER_KEBAB.test(suffix)) return false;
      if (colors.has(suffix) || COLOR_KEYWORDS.has(suffix)) return false;
      if (isAllowedNonColorSuffix(prefix, suffix, texts)) return false;
      return true;
    }
    return false;
  };
}
