// design-guard：拦截 docs/design/anti-patterns.md 第 1 节的视觉禁止模式（ADR-0006 第二层）。
// 扫描全部字符串与模板字面量里的类名 token、JSX 的 fill/stroke/style 属性、lucide-react 与 ~icons 导入和界面文案。
// 匹配都锚定在 Tailwind 的真实取值上（色族、尺寸档、语义色名），普通文案里的 "to-do"、DOM 事件名 "blur"
// 不会误报。发现误报时收窄这里的匹配并在 src/test/design-guard.test.ts 补反例，不靠 design-waiver 绕过。
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";

import { createJsxStructureChecks } from "./design-guard-jsx.js";

const DOC = "docs/design/anti-patterns.md 第 1 节";

// 设置行控件槽里放行的非文本 input 类型，其余（含缺省、动态 type 与 date / time / color 等）一律视为
// 需要宽度档位的输入框。与 e2e/layout-invariants.ts 的 NON_TEXT_INPUT_TYPES 保持同一份清单。
// 已知盲区：control 传入预先定义的函数引用、SettingsRow 换别名或走成员表达式时识别不到，
// 由 E2E assertSettingsControlWidths 在各设置页兜底。
const NON_TEXT_INPUT_TYPES = new Set(["checkbox", "radio", "range", "hidden", "submit", "reset", "button", "image"]);

// 色族名从当前 Tailwind 版本的默认主题读取，升级后新增色族自动进入黑名单。
const THEME_CSS = readFileSync(createRequire(import.meta.url).resolve("tailwindcss/theme.css"), "utf8");
const FAMILIES = [...new Set([...THEME_CSS.matchAll(/--color-([a-z]+)-50\s*:/g)].map((m) => m[1] ?? ""))];
if (FAMILIES.length === 0) throw new Error("design-guard：没能从 tailwindcss/theme.css 读到默认色族，检查 Tailwind 版本");

// 语义色名与已声明变量来自全站样式真相源（src/styles.css 及 src/styles/*.css 子模块），
// 用于识别 via-accent、shadow-accent 等“语义色 + 禁用用法”，并防止局部覆盖已声明变量。
function readAllStylesCss() {
  const parts = [readFileSync(new URL("../../src/styles.css", import.meta.url), "utf8")];
  const stylesDir = new URL("../../src/styles/", import.meta.url);
  const entries = readdirSync(stylesDir, { withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".css"))
    .map((entry) => entry.name)
    .sort();
  for (const name of entries) {
    parts.push(readFileSync(new URL(name, stylesDir), "utf8"));
  }
  return parts.join("\n");
}
const STYLES_CSS = readAllStylesCss();
const SEMANTIC_COLORS = [...STYLES_CSS.matchAll(/--color-([a-z][a-z-]*)\s*:/g)].map((m) => m[1] ?? "");
// Token 真相源声明的全部变量名：放行 --* 是为了布局用的新变量，局部改写这些 Token 等于绕开整套语义类。
// Tailwind 的 --tw-* 内部变量（阴影、焦点环颜色等）同理。
const TOKEN_VARS = new Set([...STYLES_CSS.matchAll(/(--[a-z][\w-]*)\s*:/g)].map((m) => m[1] ?? ""));
const overridesToken = (/** @type {string} */ name) => TOKEN_VARS.has(name) || name.startsWith("--tw-");

const COLOR_PREFIXES = [
  "bg", "text", "border", "border-x", "border-y", "border-t", "border-r", "border-b", "border-l", "border-s",
  "border-e", "divide", "outline", "ring", "ring-offset", "inset-ring", "shadow", "inset-shadow", "drop-shadow",
  "text-shadow", "fill", "stroke", "from", "via", "to", "decoration", "accent", "caret", "placeholder",
];
// 只有这些前缀的任意值括号算视觉值；w-[248px]、grid-cols-[1fr_auto] 等布局括号放行。
const VISUAL_BRACKET_PREFIXES = [
  ...COLOR_PREFIXES, "rounded(?:-[a-z]{1,2})?", "blur", "backdrop-[a-z-]+", "animate", "font", "leading", "tracking",
];

const alt = (/** @type {string[]} */ items) => [...items].sort((a, b) => b.length - a.length).join("|");
const SHADE = "(?:50|[1-9]00|950)";
const PALETTE_COLOR = `(?:(?:${alt(FAMILIES)})-${SHADE}|white|black)`;
const ANY_COLOR = `(?:${PALETTE_COLOR}|${alt(SEMANTIC_COLORS)}|transparent|current|inherit)`;
const SHADOWS = "shadow|inset-shadow|drop-shadow|text-shadow";

const PALETTE = new RegExp(`^(?:${alt(COLOR_PREFIXES)})-${PALETTE_COLOR}$`);
const VISUAL_BRACKET = new RegExp(`^(?:${VISUAL_BRACKET_PREFIXES.join("|")})-[[(]`);
const GRADIENT = new RegExp(
  `^(?:bg-(?:gradient-to-[a-z]+|linear-.+|radial(?:-.+)?|conic(?:-.+)?)|(?:from|via|to)-(?:${ANY_COLOR}|\\d+%))$`,
);
const SHADOW = new RegExp(`^(?:${SHADOWS})(?:-(?:2xs|xs|sm|md|lg|xl|2xl|inner|${ANY_COLOR}))?$`);
// 裸 "blur" 不算：它也是 DOM 事件名，误报远多于漏报。
const BLUR = /^(?:backdrop-blur(?:-(?:xs|sm|md|lg|xl|2xl|3xl))?|blur-(?:xs|sm|md|lg|xl|2xl|3xl))$/;
// --animate-* 已在 @theme 清空，除 breathe 外只有 Tailwind 内置的四个动画名仍会生成 CSS；任意值括号另由 VISUAL_BRACKET 拦。
const ANIMATION = /^animate-(?:spin|ping|pulse|bounce)$/;
// 这些类名本身也是普通单词（如 design-tokens.test.ts 列举的命名空间名、英文文案），只在确实是类名的上下文里才报，
// 判定见 isClassContext。
const BARE_WORD = /^(?:shadow|inset-shadow|drop-shadow|text-shadow|backdrop-blur)$/;
// 字面量向上穿过这些节点仍在同一个类名表达式里：cn(a && "x")、a ? "x" : ""、clsx({ "x": a })、cva 的 variants、as const。
const CLASS_PASS_THROUGH = new Set([
  "LogicalExpression", "ConditionalExpression", "ArrayExpression", "TemplateLiteral", "Property", "ObjectExpression",
  "JSXExpressionContainer", "SpreadElement", "TSAsExpression", "TSSatisfiesExpression",
]);
const CLASS_ATTR = /^(?:class|className|[a-z][A-Za-z]*ClassName)$/;
// classNames={{ root: "..." }} 一类按槽位传类名的对象属性。
const CLASS_OBJECT_ATTR = /class/i;
// 多 token 字符串像类名列表：去掉括号段后只含类名字符（英文文案有大写或标点，不满足），
// 且另有一个 token 带 -、: 或 [，或本身是常见的单词型 Tailwind 类（"rounded shadow"、"border backdrop-blur"）。
const CLASS_TOKEN = /^[!a-z0-9().:/%_@*&>-]*$/;
const CLASS_MARKER = /[-:[]/;
const WORD_CLASS =
  /^(?:flex|grid|block|inline|hidden|contents|table|relative|absolute|fixed|sticky|static|rounded|border|outline|truncate|italic|underline|uppercase|lowercase|capitalize|grow|shrink|invisible|visible|isolate|container|transition|antialiased|ring|group|peer)$/;
const FOCUS = /^(?:ring|outline|inset-ring|ring-offset)-/;
// docs/design/tokens.md 第 2.2 节：fg-tertiary 仅允许用于占位符、禁用态与 aria-hidden 装饰图标。
const FG_TERTIARY_VARIANT = /^(?:placeholder|disabled|group-disabled|peer-disabled)$/;
// 任意属性类只拦视觉属性（先剥掉 -webkit- 等厂商前缀）：布局属性（[width:12px]）与 CSS 变量放行，
// [agent:init] 这类日志前缀不是 CSS 属性名，也不会报。
const ARBITRARY_PROPERTY = /^\[([a-z-]+|--[\w-]+):.+\]$/;
const VENDOR_PREFIX = /^-(?:webkit|moz|ms|o)-/;
const VISUAL_PROPERTY =
  /^(?:opacity|line-height|letter-spacing|(?:background|border|outline|font|text-decoration|text-emphasis|animation|mask|column-rule|scrollbar)(?:-[a-z-]+)?)$|(?:^|-)(?:color|shadow|filter|stroke|fill)(?:-|$)/;

const STYLE_KEYS = new Set([
  "width", "height", "inset", "top", "right", "bottom", "left", "transform", "translate", "flexBasis",
  "gridTemplateColumns", "gridTemplateRows",
]);
const allowedStyleKey = (/** @type {string} */ key) => STYLE_KEYS.has(key) || /^(?:min|max)[A-Z]/.test(key) || key.startsWith("--");

// WandSparkles 是 Wand2 在 lucide 上游的现名，Stars 是 Sparkles 的弃用别名，同一图形一并拦。
const AI_ICON = /^(Lucide)?(Sparkles?|Stars|Wand2?|WandSparkles|Bot|BrainCircuit|Rocket|Flame)(Icon)?$/;
const AI_ICON_KEBAB = /^(?:sparkles?|stars|wand(?:-?2)?|wand-sparkles|bot|brain-circuit|rocket|flame)$/;
const LUCIDE_DEEP = /^lucide-react\/(?:dist\/esm\/)?icons\/([a-z0-9-]+?)(?:\.m?js)?$/;
// unplugin-icons 的虚拟模块 ~icons/<集合>/<图标>，与它的解析器同口径：前缀 ~icons/、/~icons/、virtual:icons/、
// virtual/icons/ 都认，图标名剥掉 ?查询 与任意扩展名后再比对。只看前缀就判定“引入了 Iconify 图标”，
// 图标名解析不出来也照样受品牌收口约束。
const ICONIFY_PREFIX = /^(?:\/?~icons|virtual[:/]icons)\//;
const iconifyName = (/** @type {string} */ path) =>
  (path.replace(ICONIFY_PREFIX, "").split("?")[0] ?? "").split("/")[1]?.replace(/\.\w+$/, "") ?? "";
// Iconify 各集合的风格后缀（ph:sparkle-fill、ri:robot-2-line、material-symbols:auto-awesome-outline-rounded），
// 剥掉后再比对俗套名单；只比整名不按分段，bot-message-square 这类中性图标不误报。
const ICONIFY_STYLE_SUFFIX =
  /(?:-(?:outline|outlined|rounded|round|sharp|fill|filled|solid|bold|duotone|light|thin|regular|line|twotone|alt|\d+))+$/;
const AI_ICON_ICONIFY =
  /^(?:sparkles?|stars|wand|wand-sparkles|magic-wand|wand-magic(?:-sparkles)?|bot|robot|brain-circuit|rocket|flame|auto-awesome)$/;
// 品牌彩色只用于厂商与终端 shell 标识（docs/design/patterns.md 第 8 节）：~icons 只能在专用品牌图标原语里引入，常规图标用 lucide-react。
const BRAND_ICON_FILE = /(?:^|\/)src\/shared\/(?:provider|terminal-shell)-icon\.tsx$/;
// lucide 图标的 color 会落到 stroke 上；stopColor/floodColor/lightingColor 是 SVG 渐变与滤镜的色值属性。
const PAINT_ATTRS = new Set(["fill", "stroke", "color", "stopColor", "floodColor", "lightingColor"]);
const PAINT_OK = /^(?:currentcolor|none|transparent|inherit|context-fill|context-stroke|url\(.*\)|var\(--.*\))$/i;
// 组件的 color prop 常接收语义色名（color="danger"），只有像色值字面量时才算硬编码。
const COLOR_LITERAL =
  /^(?:#[0-9a-f]{3,8}|(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(.*\)|red|green|blue|white|black|gr[ae]y|yellow|orange|purple|pink|cyan|magenta|fuchsia|lime|teal|navy|gold|silver|violet|indigo|maroon|olive|aqua|brown)$/i;
// 默认按 emoji 渲染的字符，或带 VS16 强制 emoji 呈现的字符；排版符号（–、□、✕、©、→）不在内。
const EMOJI = /\p{Emoji_Presentation}|\p{Extended_Pictographic}\uFE0F/u;
const WAIVER = /^\s*design-waiver(?:\s*:\s*(\S.*))?/;

/** 在方括号与圆括号外按分隔符切分，避免切开 [&>*]: 或 [0_0_4px_rgba(0,0,0,0.3)]。 */
function splitTopLevel(/** @type {string} */ text, /** @type {string} */ sep) {
  /** @type {string[]} */
  const parts = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (ch === "[" || ch === "(") depth += 1;
    else if (ch === "]" || ch === ")") depth -= 1;
    else if (ch === sep && depth === 0) {
      parts.push(text.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(text.slice(start));
  return parts;
}

/** 剥掉变体前缀、重要标记、负号与透明度后缀，返回工具类本体、变体列表、是否带变体与是否带透明度。 */
function parseClass(/** @type {string} */ token) {
  const segments = splitTopLevel(token.replace(/^!|!$/g, ""), ":");
  const utility = (segments.at(-1) ?? "").replace(/^[!-]/, "");
  const parts = splitTopLevel(utility, "/");
  const hasModifier = parts.length > 1 && (parts.at(-1) ?? "") !== "";
  return {
    base: hasModifier ? parts.slice(0, -1).join("/") : utility,
    variants: segments.slice(0, -1),
    hasVariant: segments.length > 1,
    hasModifier,
  };
}

/**
 * 返回类名 token 违反的 messageId，合法时返回 null。每个 token 只报一类。
 * @param {string} token
 * @param {(kind: "bare" | "property") => boolean} classContext 惰性判定所在字符串是否确定是类名，只有裸词与任意属性需要
 */
function classViolation(token, classContext) {
  const { base, hasVariant, hasModifier } = parseClass(token);
  if (BARE_WORD.test(base) && !hasVariant && !classContext("bare")) return null;
  const property = ARBITRARY_PROPERTY.exec(base);
  if (property) {
    const raw = property[1] ?? "";
    // 新的 CSS 变量名只看是否改写 Token，不按名字里的 color/shadow 当视觉属性（[--icon-color:x] 放行）。
    const violation = raw.startsWith("--")
      ? overridesToken(raw) && "tokenOverride"
      : VISUAL_PROPERTY.test(raw.replace(VENDOR_PREFIX, "")) && "arbitrary";
    return violation && (hasVariant || classContext("property")) ? violation : null;
  }
  if (VISUAL_BRACKET.test(base)) return "arbitrary";
  if (PALETTE.test(base)) return "palette";
  if (GRADIENT.test(base)) return "gradient";
  if (SHADOW.test(base)) return "shadow";
  if (BLUR.test(base)) return "blur";
  if (ANIMATION.test(base)) return "animation";
  if (hasModifier && FOCUS.test(base)) return "focusOpacity";
  return null;
}

/** @typedef {{ type: string, parent?: TreeNode | null, name?: unknown }} TreeNode */

/**
 * 字面量所处的位置，向上穿过条件、数组、对象与类型断言，直到碰到决定性的节点：
 * - "class"：className 一类属性，或 classNames={{ root: "..." }} 这类对象属性里的值；
 * - "object"：对象的值（variants、cva），或 cn/clsx 实参对象里的键（clsx({ "x": a })）；
 * - "call"：直接作为函数实参（cn("x")、cn(a && "x")）；
 * - null：其他位置，包括顶层数组和文案映射表的键（{ "drop-shadow": "投影" }）。
 * @param {TreeNode} node
 */
function classSlot(node) {
  let viaValue = false;
  let viaKey = false;
  /** @type {TreeNode} */
  let child = node;
  for (let parent = node.parent; parent; child = parent, parent = parent.parent) {
    if (parent.type === "JSXAttribute") {
      const attrName = /** @type {{ name?: unknown } | undefined} */ (parent.name)?.name;
      if (typeof attrName !== "string") return null;
      if (CLASS_ATTR.test(attrName)) return "class";
      return viaValue && CLASS_OBJECT_ATTR.test(attrName) ? "class" : null;
    }
    if (parent.type === "CallExpression") return viaValue || viaKey ? "object" : "call";
    if (parent.type === "Property") {
      if (/** @type {TreeNode & { key?: unknown }} */ (parent).key === child) viaKey = true;
      else viaValue = true;
    }
    if (!CLASS_PASS_THROUGH.has(parent.type)) break;
  }
  return viaValue ? "object" : null;
}

/**
 * 所在字符串是否确定是类名。className 里总是；多个 token 时看是否像类名列表（见 CLASS_TOKEN / WORD_CLASS）；
 * 单个 token 看位置：裸词在函数实参、对象值与类名属性里算；任意属性类不算直接函数实参，
 * 以免 log("[animation:frame]") 这类日志前缀被当成类名。
 * @param {TreeNode} node
 * @param {string[]} tokens
 * @param {number} index
 * @param {"bare" | "property"} kind
 */
function isClassContext(node, tokens, index, kind) {
  const slot = classSlot(node);
  if (slot === "class") return true;
  if (tokens.length === 1) return slot === "object" || (slot === "call" && kind === "bare");
  const plain = tokens.map((t) => t.replace(/\[[^\]]*\]/g, ""));
  return (
    plain.every((t) => CLASS_TOKEN.test(t)) &&
    tokens.some((t, i) => i !== index && (CLASS_MARKER.test(t) || WORD_CLASS.test(t)))
  );
}

/**
 * @typedef {{ type: string, range?: [number, number], loc?: import("eslint").AST.SourceLocation | null }} AstNode
 * @typedef {AstNode & { value?: unknown, expression?: ValueNode, expressions?: AstNode[], quasis?: AstNode[], properties?: ObjectMember[] }} ValueNode
 * @typedef {AstNode & { type: "Property" | "SpreadElement", key?: AstNode & { name?: string, value?: unknown }, computed?: boolean }} ObjectMember
 * @typedef {AstNode & { name?: string, value?: unknown, computed?: boolean, object?: MemberLike, property?: MemberLike }} MemberLike
 */

/** @type {import("eslint").Rule.RuleModule} */
const rule = {
  meta: {
    type: "problem",
    docs: { description: "拦截 docs/design/anti-patterns.md 第 1 节的视觉禁止模式" },
    schema: [],
    messages: {
      palette: `散装调色板类 "{{token}}"：改用语义类（bg-ink、text-fg-secondary、border-hairline、text-on-ink 等，见 docs/design/tokens.md），见 ${DOC}“散装 Tailwind 调色板”`,
      arbitrary: `视觉任意值 "{{token}}"：改用语义 Token 类，缺档时先在 src/styles.css 与 docs/design/tokens.md 增补，见 ${DOC}“视觉任意值括号”`,
      gradient: `渐变类 "{{token}}"：改用实体中性表面 bg-surface-canvas / bg-surface-sidebar / bg-surface-subtle，见 ${DOC}“装饰性背景渐变”`,
      shadow: `阴影类 "{{token}}"：悬浮输入舱用 shadow-composer，弹层用 shadow-popover，其余零阴影，见 ${DOC}“超标阴影与发光阴影”`,
      blur: `裸模糊类 "{{token}}"：禁用裸模糊与毛玻璃，改用实体中性表面 bg-surface-canvas / bg-surface-raised，见 ${DOC}“裸毛玻璃模糊类”`,
      animation: `动画类 "{{token}}"：改用 duration-140 / duration-180 过渡，运行态指示点只用 animate-breathe，见 ${DOC}“循环与夸张动画”`,
      focusOpacity: `焦点指示 "{{token}}" 带透明度：改用实色 ring-accent / outline-accent（对比度 ≥ 3:1），见 ${DOC}“带透明度的焦点指示”`,
      paint: `{{attr}}="{{value}}" 是硬编码色值：改用 {{attr}}="currentColor" 配语义文字色（如 fill="currentColor" + text-fg-secondary），见 ${DOC}“硬编码色值属性”`,
      brandIcon: `"{{name}}" 在品牌图标原语之外引入 Iconify 图标：品牌彩色只用于厂商与终端 shell 标识，统一收口在 src/shared/provider-icon.tsx 或 src/shared/terminal-shell-icon.tsx，常规交互图标用 lucide-react，见 ${DOC}“非品牌位置的 Iconify 图标”`,
      icon: `"{{name}}" 是 AI 俗套图标：改用中性语义图标（Terminal、FileText、Search、SlidersHorizontal、Plus），见 ${DOC}“AI 俗套图标”`,
      style: `style {{detail}}：style 只允许字面量对象，键限 width/height/min*/max*、inset/top/right/bottom/left、transform/translate、flexBasis、gridTemplateColumns/gridTemplateRows 与 --* CSS 变量，视觉样式改用语义类，见 ${DOC}“内联视觉样式”`,
      tokenOverride: `"{{token}}" 改写了语义 Token 变量（src/styles.css 已声明或 Tailwind 内部 --tw-*），不能在局部覆盖：要改值就改 src/styles.css 与 docs/design/tokens.md，布局用的新变量另起名字，见 ${DOC}“内联视觉样式”`,
      emoji: `界面文案或代码里有 emoji：统一用 lucide-react 线性图标，见 ${DOC}“界面文案与代码 Emoji”`,
      fgTertiary: `正式可见文本不能直接使用 "{{token}}"（暗色模式对比度低于 WCAG AA 4.5:1）：仅允许带 placeholder:/disabled: 变体、禁用态条件分支或 aria-hidden 装饰图标，其余改用 text-fg-secondary，见 docs/design/tokens.md 第 2.2 节与 ${DOC}`,
      nativeSelect: `原生 <select>：统一用 src/lib/ui/select.tsx 的 Select（宽度固定为 field 档），见 ${DOC}“原生表单控件”`,
      nativeField: `SettingsRow 控件槽里的原生 <{{tag}}>：改用 src/lib/ui/text-field.tsx 的 TextField（输入框 + 按钮用 FieldCluster），宽度只取 field / compact / fill 档，见 ${DOC}“原生表单控件”与 docs/design/patterns.md 第 7 节“行内控件宽度”`,
      sidebarDangerSoft: `bg-surface-sidebar 子树内禁止直接使用 "{{token}}"（H-036，侧栏表面未验证 danger-soft 对比度与层级）：请移出侧栏、改用文字色 text-danger 或置于不透明表面（bg-surface-raised / bg-surface-canvas）内，见 ${DOC}`,
      darkSurfaceAccentSoft: `{{surface}} 子树内禁止同时使用 "{{softToken}}" 与 "{{accentToken}}"（H-060 / H-064，半透明微染底在深底/次级浅底表面上亮色对比度低于 WCAG AA 4.5:1）：请改用不透明 bg-accent-tint（配 border-accent-border）、置于不透明表面（bg-surface-raised / bg-surface-canvas）内，或改用满足对比度的语义组合，见 ${DOC}`,
      missingDragRegion: `挂有 data-tauri-drag-region 的非交互容器内，非交互后代 <{{tag}}> 漏挂 data-tauri-drag-region（H-043，按住该元素会无法拖动窗口）：请同步挂 data-tauri-drag-region，或在包裹层使用 pointer-events-none，见 ${DOC}`,
      waiverReason: `design-waiver 必须写明原因，如 // design-waiver: 展示原始色卡；无原因不豁免，见 ${DOC}“豁免规则”`,
    },
  },
  create(context) {
    const source = context.sourceCode;
    /** @type {Set<number>} */
    const waivedLines = new Set();

    for (const comment of source.getAllComments()) {
      const match = WAIVER.exec(comment.value);
      if (!match || !comment.loc || !comment.range) continue;
      if (!match[1]?.trim()) {
        context.report({ loc: comment.loc, messageId: "waiverReason" });
        continue;
      }
      const { start, end } = comment.loc;
      waivedLines.add(end.line);
      // 独占一行（JSX 里允许包在 {} 中）的豁免注释同时作用于下一行。
      const before = (source.lines[start.line - 1] ?? "").slice(0, start.column).trim();
      const after = (source.lines[end.line - 1] ?? "").slice(end.column).trim();
      if ((before === "" || before === "{") && (after === "" || after === "}")) waivedLines.add(end.line + 1);
    }

    /**
     * @param {AstNode} node
     * @param {string} messageId
     * @param {Record<string, string>} [data]
     * @param {import("eslint").AST.SourceLocation} [loc]
     */
    function report(node, messageId, data = {}, loc) {
      const where = loc ?? node.loc;
      if (!where || waivedLines.has(where.start.line)) return;
      context.report({ loc: where, messageId, data });
    }

    /** 节点原文中 [offset, offset + length) 的位置；找不到（如 token 含转义）时退回整个节点。 */
    function spanLoc(/** @type {AstNode} */ node, /** @type {number} */ offset, /** @type {number} */ length) {
      if (!node.range || offset < 0) return undefined;
      return {
        start: source.getLocFromIndex(node.range[0] + offset),
        end: source.getLocFromIndex(node.range[0] + offset + length),
      };
    }

    /** 判断 text-fg-tertiary 是否位于合法上下文（placeholder/disabled 变体、禁用分支、disabled 或 aria-hidden 元素，或非 JSX className 数据表）。 */
    function isAllowedFgTertiary(/** @type {AstNode & TreeNode} */ node, /** @type {string[]} */ variants) {
      if (variants.some((v) => FG_TERTIARY_VARIANT.test(v))) return true;
      let gatedByDisabled = false;
      /** @type {TreeNode} */
      let child = node;
      /** @type {TreeNode | null | undefined} */
      let jsxAttr = null;
      for (let parent = node.parent; parent; child = parent, parent = parent.parent) {
        if (parent.type === "ConditionalExpression") {
          const cond = /** @type {{ test?: AstNode, consequent?: TreeNode }} */ (/** @type {unknown} */ (parent));
          if (cond.consequent === child && cond.test?.range) {
            const testSrc = source.text.slice(cond.test.range[0], cond.test.range[1]);
            if (/\bdisabled\b/i.test(testSrc)) gatedByDisabled = true;
          }
        } else if (parent.type === "LogicalExpression") {
          const logic = /** @type {{ operator?: string, left?: AstNode, right?: TreeNode }} */ (/** @type {unknown} */ (parent));
          if (logic.operator === "&&" && logic.right === child && logic.left?.range) {
            const testSrc = source.text.slice(logic.left.range[0], logic.left.range[1]);
            if (/\bdisabled\b/i.test(testSrc)) gatedByDisabled = true;
          }
        } else if (parent.type === "JSXAttribute") {
          const attrName = /** @type {{ name?: { name?: unknown } }} */ (parent).name?.name;
          if (typeof attrName === "string" && CLASS_ATTR.test(attrName)) {
            jsxAttr = parent;
          }
          break;
        }
        if (!CLASS_PASS_THROUGH.has(parent.type) && parent.type !== "CallExpression") break;
      }
      if (!jsxAttr) return true;
      if (gatedByDisabled) return true;

      const opening = /** @type {{ type?: string, attributes?: Array<{ type?: string, name?: { name?: string }, value?: ValueNode | null }> } | null | undefined} */ (
        jsxAttr.parent
      );
      if (opening?.type !== "JSXOpeningElement") return false;
      for (const attr of opening.attributes ?? []) {
        if (attr.type !== "JSXAttribute") continue;
        const name = attr.name?.name;
        if (name !== "aria-hidden" && name !== "disabled") continue;
        if (attr.value === null || attr.value === undefined) return true;
        if (attr.value.type === "Literal" && attr.value.value !== "false" && attr.value.value !== false) {
          return true;
        }
        if (attr.value.type === "JSXExpressionContainer") {
          const expr = attr.value.expression;
          if (expr && !(expr.type === "Literal" && (expr.value === false || expr.value === "false"))) {
            return true;
          }
        }
      }
      return false;
    }

    /** @param {AstNode & TreeNode} node @param {string} text */
    function checkText(node, text) {
      if (!node.range) return;
      const raw = source.text.slice(node.range[0], node.range[1]);
      const tokens = text.split(/\s+/).filter(Boolean);
      let cursor = 0;
      for (const [position, token] of tokens.entries()) {
        const index = raw.indexOf(token, cursor);
        if (index >= 0) cursor = index + token.length;
        const messageId = classViolation(token, (kind) => isClassContext(node, tokens, position, kind));
        if (messageId) {
          report(node, messageId, { token }, spanLoc(node, index, token.length));
          continue;
        }
        const parsed = parseClass(token);
        if (parsed.base === "text-fg-tertiary" && !isAllowedFgTertiary(node, parsed.variants)) {
          report(node, "fgTertiary", { token }, spanLoc(node, index, token.length));
        }
      }
      if (EMOJI.test(text)) report(node, "emoji", {}, spanLoc(node, raw.search(EMOJI), 1));
    }

    /** 字面量字符串或无插值模板的值；其他表达式返回 null（无法静态判断，不报）。 */
    function staticString(/** @type {ValueNode | null | undefined} */ node) {
      if (!node) return null;
      if (node.type === "Literal" && typeof node.value === "string") return node.value;
      if (node.type === "JSXExpressionContainer") return staticString(node.expression);
      if (node.type === "TemplateLiteral" && node.expressions?.length === 0) {
        const quasi = /** @type {{ value?: { cooked?: string | null } } | undefined} */ (node.quasis?.[0]);
        return quasi?.value?.cooked ?? null;
      }
      return null;
    }

    const brandIconFile = BRAND_ICON_FILE.test(context.filename.replaceAll("\\", "/"));

    function checkImportSource(/** @type {ValueNode} */ sourceNode) {
      if (typeof sourceNode.value !== "string") return;
      const deep = LUCIDE_DEEP.exec(sourceNode.value);
      if (deep && AI_ICON_KEBAB.test(deep[1] ?? "")) report(sourceNode, "icon", { name: sourceNode.value });
      if (!ICONIFY_PREFIX.test(sourceNode.value)) return;
      if (AI_ICON_ICONIFY.test(iconifyName(sourceNode.value).replace(ICONIFY_STYLE_SUFFIX, ""))) {
        report(sourceNode, "icon", { name: sourceNode.value });
      } else if (!brandIconFile) {
        report(sourceNode, "brandIcon", { name: sourceNode.value });
      }
    }

    function checkLucideNames(/** @type {ValueNode | null | undefined} */ sourceNode, /** @type {AstNode[]} */ names) {
      if (!sourceNode || sourceNode.value !== "lucide-react") return;
      for (const id of names) {
        const named = /** @type {{ name?: string, value?: unknown }} */ (id);
        const name = named.name ?? (typeof named.value === "string" ? named.value : "");
        if (AI_ICON.test(name)) report(id, "icon", { name });
      }
    }

    // 从 lucide-react 命名空间导入（import * as L）或取 icons 映射表时，记下本地名，再检查 L.Sparkles、icons["Bot"] 这类成员访问。
    /** @type {Set<string>} */
    const iconHosts = new Set();

    /** @param {MemberLike | null | undefined} object @returns {boolean} */
    function isIconHost(object) {
      if (!object) return false;
      if (object.type === "Identifier" || object.type === "JSXIdentifier") return iconHosts.has(object.name ?? "");
      // L.icons.Bot：命名空间上的 icons 映射表。
      return (
        (object.type === "MemberExpression" || object.type === "JSXMemberExpression") &&
        !object.computed &&
        object.property?.name === "icons" &&
        isIconHost(object.object)
      );
    }

    /** @param {MemberLike} member */
    function checkIconMember(member) {
      if (!isIconHost(member.object)) return;
      const property = member.property;
      const name = member.computed
        ? typeof property?.value === "string"
          ? property.value
          : null
        : (property?.name ?? null);
      if (name !== null && AI_ICON.test(name)) report(member, "icon", { name });
    }

    /** @typedef {{ type: string, name?: { type?: string, name?: string }, value: ValueNode | null }} JsxAttr */

    /** 原生 input 是否需要宽度档位：缺省 type、非放行清单里的 type 或无法静态判断的动态 type。 */
    function isTextLikeInput(/** @type {JsxAttr[]} */ attributes) {
      const typeAttr = attributes.find((attr) => attr.type === "JSXAttribute" && attr.name?.name === "type");
      if (!typeAttr) return true;
      const value = staticString(typeAttr.value);
      return value === null || !NON_TEXT_INPUT_TYPES.has(value.trim().toLowerCase());
    }

    /** 元素是否渲染在 <SettingsRow control={...}> 的渲染函数里（取最近一层 control 属性）。 */
    function insideSettingsRowControl(/** @type {TreeNode} */ node) {
      for (let parent = node.parent; parent; parent = parent.parent) {
        if (parent.type !== "JSXAttribute") continue;
        const attr = /** @type {{ name?: { name?: string }, parent?: { name?: { type?: string, name?: string } } }} */ (
          /** @type {unknown} */ (parent)
        );
        if (attr.name?.name !== "control") continue;
        const owner = attr.parent?.name;
        return owner?.type === "JSXIdentifier" && owner.name === "SettingsRow";
      }
      return false;
    }

    /** @param {ValueNode | null} value */
    function checkStyle(value) {
      if (!value) return;
      const expression = value.type === "JSXExpressionContainer" ? value.expression : value;
      if (!expression) return;
      if (expression.type !== "ObjectExpression") {
        report(expression, "style", { detail: "不是字面量对象" });
        return;
      }
      for (const member of expression.properties ?? []) {
        if (member.type === "SpreadElement") {
          report(member, "style", { detail: "不能展开对象" });
          continue;
        }
        const key = member.key;
        const name = member.computed ? null : (key?.name ?? (typeof key?.value === "string" ? key.value : null));
        if (name === null) report(member, "style", { detail: "不能用计算键" });
        else if (overridesToken(name)) report(member, "tokenOverride", { token: name });
        else if (!allowedStyleKey(name)) report(member, "style", { detail: `键 "${name}" 不在白名单` });
      }
    }

    const jsxStructure = createJsxStructureChecks({ parseClass, report });

    return {
      Literal(node) {
        if (typeof node.value === "string") checkText(node, node.value);
      },
      TemplateElement(node) {
        if (typeof node.value.cooked === "string") checkText(node, node.value.cooked);
      },
      // JSX 节点不在 estree 类型里，ESLint 的监听器签名给不出参数类型，统一按 unknown 接收再收窄。
      JSXText(/** @type {unknown} */ node) {
        const text = /** @type {ValueNode} */ (node);
        if (typeof text.value === "string" && EMOJI.test(text.value)) report(text, "emoji");
      },
      ImportDeclaration(node) {
        checkImportSource(node.source);
        checkLucideNames(node.source, node.specifiers.flatMap((s) => (s.type === "ImportSpecifier" ? [s.imported] : [])));
        if (node.source.value !== "lucide-react") return;
        for (const s of node.specifiers) {
          const imported = s.type === "ImportSpecifier" && s.imported.type === "Identifier" ? s.imported.name : null;
          if (s.type === "ImportNamespaceSpecifier" || imported === "icons") iconHosts.add(s.local.name);
        }
      },
      MemberExpression(node) {
        checkIconMember(/** @type {MemberLike} */ (/** @type {unknown} */ (node)));
      },
      // const { Sparkles } = L、const { Bot: B } = icons：解构取图标不经过成员访问。
      VariableDeclarator(node) {
        jsxStructure.VariableDeclarator(node);
        if (node.id.type !== "ObjectPattern") return;
        if (!isIconHost(/** @type {MemberLike | null} */ (/** @type {unknown} */ (node.init)))) return;
        for (const prop of node.id.properties) {
          if (prop.type !== "Property" || prop.computed) continue;
          const key = /** @type {MemberLike} */ (/** @type {unknown} */ (prop.key));
          const name = key.name ?? (typeof key.value === "string" ? key.value : "");
          if (AI_ICON.test(name)) report(key, "icon", { name });
        }
      },
      ExportNamedDeclaration(node) {
        if (!node.source) return;
        checkImportSource(node.source);
        checkLucideNames(node.source, node.specifiers.map((s) => s.local));
      },
      ExportAllDeclaration(node) {
        checkImportSource(node.source);
      },
      ImportExpression(node) {
        if (node.source.type === "Literal") checkImportSource(node.source);
      },
      JSXAttribute(/** @type {unknown} */ node) {
        const attr = /** @type {{ name: { type: string, name?: string }, value: ValueNode | null }} */ (node);
        if (attr.name.type !== "JSXIdentifier") return;
        const attrName = attr.name.name;
        if (attrName === "style") {
          checkStyle(attr.value);
          return;
        }
        if (!attrName || !PAINT_ATTRS.has(attrName)) return;
        const value = staticString(attr.value);
        if (value === null || !attr.value) return;
        const hardcoded = attrName === "color" ? COLOR_LITERAL.test(value.trim()) : !PAINT_OK.test(value.trim());
        if (hardcoded) report(attr.value, "paint", { attr: attrName, value });
      },
      JSXOpeningElement(/** @type {unknown} */ node) {
        const element = /** @type {{ type: string, name: MemberLike, attributes: Array<{ type: string, name?: { name?: string }, value: ValueNode | null }> }} */ (
          node
        );
        jsxStructure.JSXOpeningElement(element);
        // 只看开标签，<L.Sparkles></L.Sparkles> 不会重复报。
        if (element.name.type === "JSXMemberExpression") checkIconMember(element.name);
        if (element.name.type === "JSXIdentifier") {
          const tag = element.name.name;
          if (tag === "select") {
            report(element.name, "nativeSelect");
          } else if (
            (tag === "textarea" || (tag === "input" && isTextLikeInput(element.attributes))) &&
            insideSettingsRowControl(/** @type {TreeNode} */ (/** @type {unknown} */ (node)))
          ) {
            report(element.name, "nativeField", { tag });
          }
        }
        if (element.name.type !== "JSXIdentifier" || element.name.name !== "DynamicIcon") return;
        for (const attr of element.attributes) {
          if (attr.type !== "JSXAttribute" || attr.name?.name !== "name" || !attr.value) continue;
          const value = staticString(attr.value);
          if (value !== null && AI_ICON_KEBAB.test(value)) report(attr.value, "icon", { name: value });
        }
      },
    };
  },
};

export default {
  meta: { name: "design-guard" },
  rules: { "design-guard": rule },
};
