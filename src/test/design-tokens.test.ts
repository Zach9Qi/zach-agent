// @vitest-environment node
// 语义 Token 的结构测试：直接解析 src/styles.css 文本，锁住三件事——Tailwind 默认视觉命名空间已清空、
// 亮/暗两套变量一一配对、docs/design/tokens.md 2.1 节的对比度矩阵全部达标。
// 只看页面“看起来对”证明不了这些，改错一个暗色值或漏掉一个 initial 时界面照样能渲染。
// ?raw 由 Vite 返回源文件原文，不经 Tailwind 编译；src 的 tsconfig 不含 node 类型，所以不用 node:fs。
import ANTI_PATTERNS_DOC from "../../docs/design/anti-patterns.md?raw";
import DESIGN_README_DOC from "../../docs/design/README.md?raw";
import TOKENS_DOC from "../../docs/design/tokens.md?raw";
import { DARK_SURFACE_SIDEBAR_HEX, LIGHT_SURFACE_SIDEBAR_HEX } from "../lib/theme";
import SCALES_SOURCE from "../dev/design-specimen/Scales.tsx?raw";
import STYLES_SOURCE from "../styles.css?raw";
import { describe, expect, it } from "vitest";

const CSS: string = STYLES_SOURCE;
const STYLE_PARTIALS = import.meta.glob<string>("/src/styles/*.css", {
  query: "?raw",
  import: "default",
  eager: true,
});
const SCROLLBAR_CSS: string = STYLE_PARTIALS["/src/styles/scrollbar.css"] ?? "";
const ALL_STYLES_CSS: string = [
  CSS,
  ...Object.entries(STYLE_PARTIALS)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([, content]) => content),
].join("\n");

const CLEARED_NAMESPACES = [
  "color",
  "shadow",
  "inset-shadow",
  "drop-shadow",
  "text-shadow",
  "radius",
  "text",
  "blur",
  "ease",
  "animate",
];

const THEME = "@theme";
const LIGHT = ":root";
const DARK_MEDIA = "@media (prefers-color-scheme: dark)";
const DARK_MEDIA_ROOT = ':root:not([data-theme="light"])';
const DARK_ATTR = ':root[data-theme="dark"]';

function stripComments(css: string): string {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

// 返回 header 后第一对花括号里的内容；header 必须独立成选择器（前面是行首、空白或右花括号），
// 这样 ":root" 不会误配到 ':root:not(...)' 或 ':root[data-theme=...]'。
function blockBody(css: string, header: string): string | null {
  const escaped = header.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = new RegExp(`(?:^|[\\s}])${escaped}\\s*\\{`).exec(css);
  if (!match) return null;
  const start = match.index + match[0].length;
  let depth = 1;
  for (let i = start; i < css.length; i += 1) {
    if (css[i] === "{") depth += 1;
    if (css[i] === "}") depth -= 1;
    if (depth === 0) return css.slice(start, i);
  }
  return null;
}

// 只取块内顶层的自定义属性，嵌套块（如 @keyframes）里的内容不计入。
function customProperties(body: string): Map<string, string> {
  const flat = body.replace(/\{[^{}]*\}/g, "");
  const props = new Map<string, string>();
  for (const m of flat.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) {
    const [, name, value] = m;
    if (name && value) props.set(name, value.trim().replace(/\s+/g, " ").toLowerCase());
  }
  return props;
}

interface ThemeBlocks {
  theme: string;
  light: Map<string, string>;
  darkMedia: Map<string, string>;
  darkAttr: Map<string, string>;
}

function parseBlocks(rawCss: string): ThemeBlocks {
  const css = stripComments(rawCss);
  const theme = blockBody(css, THEME);
  const light = blockBody(css, LIGHT);
  const media = blockBody(css, DARK_MEDIA);
  const darkMedia = media === null ? null : blockBody(media, DARK_MEDIA_ROOT);
  const darkAttr = blockBody(css, DARK_ATTR);
  if (theme === null || light === null || darkMedia === null || darkAttr === null) {
    throw new Error(
      `styles.css 缺少主题块：${THEME}=${theme !== null}、${LIGHT}=${light !== null}、` +
        `${DARK_MEDIA} ${DARK_MEDIA_ROOT}=${darkMedia !== null}、${DARK_ATTR}=${darkAttr !== null}`,
    );
  }
  return {
    theme,
    light: customProperties(light),
    darkMedia: customProperties(darkMedia),
    darkAttr: customProperties(darkAttr),
  };
}

function missingInitials(rawCss: string): string[] {
  const { theme } = parseBlocks(rawCss);
  return CLEARED_NAMESPACES.filter(
    (ns) => !new RegExp(`--${ns}-\\*\\s*:\\s*initial\\s*;`).test(theme),
  ).map((ns) => `--${ns}-*`);
}

function pairingIssues(rawCss: string): string[] {
  const { theme, light, darkMedia, darkAttr } = parseBlocks(rawCss);
  const issues: string[] = [];
  const keysOf = (m: Map<string, string>) => [...m.keys()];
  const groups: [string, Map<string, string>][] = [
    [LIGHT, light],
    [DARK_MEDIA_ROOT, darkMedia],
    [DARK_ATTR, darkAttr],
  ];
  for (const [nameA, a] of groups) {
    for (const [nameB, b] of groups) {
      if (nameA === nameB) continue;
      for (const key of keysOf(a)) {
        if (!b.has(key)) issues.push(`${key} 出现在 ${nameA}，缺失于 ${nameB}`);
      }
    }
  }
  for (const [key, value] of darkMedia) {
    const other = darkAttr.get(key);
    if (other !== undefined && other !== value) {
      issues.push(`${key} 两份暗色值不同：媒体查询 ${value}，属性块 ${other}`);
    }
  }
  // @theme 映射引用的运行期变量必须在主题块里定义，否则对应语义类在运行时取不到值。
  for (const m of theme.matchAll(/var\((--[\w-]+)\)/g)) {
    const ref = m[1];
    if (ref && !light.has(ref)) issues.push(`@theme 引用了未定义的 ${ref}`);
  }
  return issues;
}

// ---- 对比度计算 ----

interface Rgba {
  r: number;
  g: number;
  b: number;
  a: number;
}

function parseColor(value: string): Rgba {
  const hex = /^#([0-9a-f]{6})$/i.exec(value);
  if (hex?.[1]) {
    const n = Number.parseInt(hex[1], 16);
    return { r: (n >> 16) & 0xff, g: (n >> 8) & 0xff, b: n & 0xff, a: 1 };
  }
  const rgb = /^rgb\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)\s*(?:\/\s*([\d.]+)(%?))?\s*\)$/i.exec(value);
  if (rgb) {
    const [, r, g, b, alpha, percent] = rgb;
    const a = alpha === undefined ? 1 : Number(alpha) / (percent ? 100 : 1);
    return { r: Number(r), g: Number(g), b: Number(b), a };
  }
  throw new Error(`无法解析颜色值：${value}`);
}

// 普通 alpha 混合，结果视为不透明：c = fg·a + base·(1−a)。
function over(top: Rgba, base: Rgba): Rgba {
  const mix = (t: number, b: number) => t * top.a + b * (1 - top.a);
  return { r: mix(top.r, base.r), g: mix(top.g, base.g), b: mix(top.b, base.b), a: 1 };
}

function luminance({ r, g, b }: Rgba): number {
  const lin = (c: number) => {
    const s = c / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

function contrast(a: Rgba, b: Rgba): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

// 与 docs/design/tokens.md 2.1 节逐行对应。bg 是自下而上的叠层，第一个必须是不透明表面。
const SURFACES = ["surface-canvas", "surface-sidebar", "surface-subtle", "surface-raised"];
const PAIRS: { fg: string[]; bg: string[][]; min: number }[] = [
  { fg: ["fg", "fg-secondary", "accent", "danger", "success"], bg: SURFACES.map((s) => [s]), min: 4.5 },
  { fg: ["fg", "fg-secondary"], bg: [["control-track"], ["control-active"], ["accent-tint"]], min: 4.5 },
  {
    fg: ["accent"],
    bg: [["surface-canvas", "accent-soft"], ["surface-raised", "accent-soft"], ["accent-tint"]],
    min: 4.5,
  },
  { fg: ["success"], bg: [["surface-subtle", "success-soft"]], min: 4.5 },
  { fg: ["danger"], bg: [["surface-subtle", "danger-soft"]], min: 4.5 },
  {
    fg: ["fg-secondary"],
    bg: [
      ["surface-sidebar", "fill-hover"],
      ["surface-sidebar", "fill-selected"],
    ],
    min: 4.5,
  },
  {
    fg: ["fg", "fg-secondary", "danger", "success"],
    bg: [["surface-canvas", "fill-selected"]],
    min: 4.5,
  },
  {
    fg: ["warning"],
    bg: [
      ["surface-canvas"],
      ["surface-subtle"],
      ["surface-raised"],
      ["surface-canvas", "warning-soft"],
      ["surface-subtle", "warning-soft"],
      ["surface-raised", "warning-soft"],
    ],
    min: 4.5,
  },
  { fg: ["danger", "fg-secondary"], bg: [["surface-canvas", "danger-soft"]], min: 4.5 },
  { fg: ["fg", "fg-secondary", "accent", "warning", "danger"], bg: [["terminal-bg"]], min: 4.5 },
  { fg: ["fg", "fg-secondary"], bg: [["terminal-bg", "fill-hover"]], min: 4.5 },
  { fg: ["on-ink"], bg: [["ink"], ["ink-hover"]], min: 4.5 },
  { fg: ["on-danger"], bg: [["danger"]], min: 4.5 },
  {
    fg: [
      "syntax-keyword",
      "syntax-string",
      "syntax-number",
      "syntax-comment",
      "syntax-fn",
      "syntax-type",
      "syntax-attr",
    ],
    bg: [
      ["surface-subtle"],
      ["surface-subtle", "success-soft"],
      ["surface-subtle", "danger-soft"],
      ["surface-subtle", "success-soft", "success-soft"],
      ["surface-subtle", "danger-soft", "danger-soft"],
      ["surface-canvas", "warning-soft"],
      ["surface-raised", "warning-soft"],
    ],
    min: 4.5,
  },
  {
    fg: ["fg", "fg-secondary"],
    bg: [
      ["surface-subtle", "success-soft"],
      ["surface-subtle", "danger-soft"],
      ["surface-subtle", "warning-soft"],
      ["surface-raised", "warning-soft"],
    ],
    min: 4.5,
  },
  {
    fg: ["fg"],
    bg: [
      ["surface-subtle", "success-soft", "success-soft"],
      ["surface-subtle", "danger-soft", "danger-soft"],
    ],
    min: 4.5,
  },
  { fg: ["accent"], bg: SURFACES.map((s) => [s]), min: 3 },
];

const CASES = PAIRS.flatMap(({ fg, bg, min }) =>
  fg.flatMap((f) => bg.map((layers) => ({ fg: f, layers, min }))),
);

function tokenColor(vars: Map<string, string>, token: string, theme: string): Rgba {
  const value = vars.get(`--${token}`);
  if (value === undefined) throw new Error(`${theme} 主题缺少 --${token}`);
  return parseColor(value);
}

function measure(vars: Map<string, string>, theme: string, fg: string, layers: string[]): number {
  const [first, ...rest] = layers;
  if (first === undefined) throw new Error("配对矩阵的底不能为空");
  let base = tokenColor(vars, first, theme);
  if (base.a !== 1) throw new Error(`${theme} 主题 --${first} 不是不透明表面，不能作为最底层`);
  for (const layer of rest) base = over(tokenColor(vars, layer, theme), base);
  return contrast(over(tokenColor(vars, fg, theme), base), base);
}

// ---- 测试 ----

describe("styles.css 语义 Token 结构", () => {
  it("@theme 开头清空 tokens.md 第 0 节的 10 个命名空间", () => {
    expect(missingInitials(CSS)).toEqual([]);
  });

  it("亮色、媒体查询暗色、属性暗色三组键一致，两份暗色值相同", () => {
    expect(pairingIssues(CSS)).toEqual([]);
  });

  it.each(CLEARED_NAMESPACES)("删掉 --%s-* 的 initial 声明会被发现", (ns) => {
    const mutated = CSS.replace(new RegExp(`--${ns}-\\*\\s*:\\s*initial\\s*;`), "");
    expect(missingInitials(mutated)).toEqual([`--${ns}-*`]);
  });

  it("删掉属性块里的一个暗色变量会被发现", () => {
    const { darkAttr } = parseBlocks(CSS);
    const [key] = darkAttr.keys();
    expect(key).toBeDefined();
    const body = blockBody(stripComments(CSS), DARK_ATTR) ?? "";
    const mutated = stripComments(CSS).replace(
      body,
      body.replace(new RegExp(`${key}\\s*:[^;]+;`), ""),
    );
    expect(pairingIssues(mutated)).toContain(`${key} 出现在 ${LIGHT}，缺失于 ${DARK_ATTR}`);
  });

  it("两份暗色值不一致会被发现", () => {
    const body = blockBody(stripComments(CSS), DARK_ATTR) ?? "";
    const mutated = stripComments(CSS).replace(
      body,
      body.replace(/--fg\s*:[^;]+;/, "--fg: #000000;"),
    );
    expect(pairingIssues(mutated).some((issue) => issue.startsWith("--fg 两份暗色值不同"))).toBe(true);
  });
  it("src/styles/ 子样式模块均非空且在 styles.css 顶层紧随 tailwindcss 之后显式 @import", () => {
    const partialPaths = Object.keys(STYLE_PARTIALS).sort();
    expect(partialPaths).toEqual([
      "/src/styles/scrollbar.css",
      "/src/styles/syntax.css",
      "/src/styles/terminal.css",
    ]);
    for (const [path, content] of Object.entries(STYLE_PARTIALS)) {
      expect(content.trim().length, `${path} 源码不应为空`).toBeGreaterThan(20);
    }
    const header = stripComments(CSS).split("@theme")[0] ?? "";
    const twIdx = header.indexOf('@import "tailwindcss";');
    expect(twIdx).toBeGreaterThanOrEqual(0);
    for (const path of partialPaths) {
      const name = path.slice("/src/styles/".length);
      const stmt = `@import "./styles/${name}";`;
      const idx = header.indexOf(stmt);
      expect(idx, `styles.css 顶层缺少 ${stmt}`).toBeGreaterThan(twIdx);
    }
  });
});

describe("tokens.md 2.1 对比度配对矩阵", () => {
  const blocks = parseBlocks(CSS);
  const themes: [string, Map<string, string>][] = [
    ["亮色", blocks.light],
    ["暗色", blocks.darkAttr],
  ];

  for (const [theme, vars] of themes) {
    it.each(CASES)(`${theme}：$fg 在 $layers 上 ≥ $min`, ({ fg, layers, min }) => {
      const ratio = measure(vars, theme, fg, layers);
      expect(
        ratio,
        `${theme} 前景 ${fg}，底 ${layers.join(" + ")}，实测 ${ratio.toFixed(2)}:1，下限 ${min}:1`,
      ).toBeGreaterThanOrEqual(min);
    });
  }

  it("对比度公式与 WCAG 参考值一致（黑白 21:1，#767676 在白底 4.54:1）", () => {
    const white = parseColor("#FFFFFF");
    expect(contrast(parseColor("#000000"), white)).toBeCloseTo(21, 5);
    expect(contrast(parseColor("#767676"), white)).toBeCloseTo(4.54, 2);
    expect(over(parseColor("rgb(0 0 0 / 0.5)"), white).r).toBeCloseTo(127.5, 5);
  });
});

// T-006 样板页校准（tokens.md 交互填充层）：填充层之间差异太小时界面照样渲染，对比度矩阵也全过，
// 只有并排看才发现悬停和选中分不开。阈值取校准后实测的下限，按 0–255 通道的最大差值算。
const MIN_FILL_STEP = 7;

function layered(vars: Map<string, string>, theme: string, layers: string[]): Rgba {
  const [first, ...rest] = layers;
  if (first === undefined) throw new Error("叠层不能为空");
  return rest.reduce((base, layer) => over(tokenColor(vars, layer, theme), base), tokenColor(vars, first, theme));
}

function channelStep(vars: Map<string, string>, theme: string, a: string[], b: string[]): number {
  const x = layered(vars, theme, a);
  const y = layered(vars, theme, b);
  return Math.max(Math.abs(x.r - y.r), Math.abs(x.g - y.g), Math.abs(x.b - y.b));
}

function fillStepIssues(vars: Map<string, string>, theme: string): string[] {
  const pairs: [string[], string[]][] = [
    [["surface-sidebar", "fill-hover"], ["surface-sidebar", "fill-selected"]],
    [["surface-sidebar"], ["surface-sidebar", "fill-hover"]],
    [["surface-canvas"], ["surface-canvas", "fill-hover"]],
    [["surface-raised"], ["surface-raised", "fill-hover"]],
  ];
  return pairs.flatMap(([a, b]) => {
    const step = channelStep(vars, theme, a, b);
    return step >= MIN_FILL_STEP ? [] : [`${theme} ${a.join("+")} 与 ${b.join("+")} 只差 ${step.toFixed(1)}/255`];
  });
}

describe("T-006 填充层可分辨度", () => {
  const blocks = parseBlocks(CSS);

  it("左栏悬停与选中、各表面上的悬停底，亮暗两套通道差都不低于阈值", () => {
    expect([...fillStepIssues(blocks.light, "亮色"), ...fillStepIssues(blocks.darkAttr, "暗色")]).toEqual([]);
  });

  it("亮色悬停向选中靠拢到 0.055 时会被发现", () => {
    const light = new Map(blocks.light);
    light.set("--fill-hover", "rgb(15 23 42 / 0.055)");
    const issues = fillStepIssues(light, "亮色");
    expect(issues).toHaveLength(1);
    expect(issues[0]).toMatch(/^亮色 surface-sidebar\+fill-hover 与 surface-sidebar\+fill-selected 只差 \d+\.\d\/255$/);
  });
});

describe("T-044 输入舱遮挡渐变", () => {
  const css = stripComments(CSS);

  // 全站 CSS 渐变数量上限（仅 @utility composer-fade 内允许 1 条 linear-gradient）已收口至
  // hx check arch（G-09 / H-040）；此处补充锁定 composer-fade 的语义配色内容。
  it("composer-fade 使用画布实色到透明的线性渐变", () => {
    const body = blockBody(css, "@utility composer-fade");
    expect(body).not.toBeNull();
    expect(body).toContain("linear-gradient(");
    expect(body).toContain("var(--surface-canvas)");
    expect(body).toContain("transparent");
  });

  it("composer-fade 只出现在输入舱组件与设计样板里，不被当成通用背景铺开", () => {
    // 测试文件自己会写这个类名做断言，只扫生产源码（含 .ts 样式常量模块与 .tsx 组件）。
    const sources = import.meta.glob<string>(
      ["/src/**/*.{ts,tsx}", "!/src/**/*.test.{ts,tsx}", "!/src/test/**"],
      { query: "?raw", import: "default", eager: true },
    );
    expect(Object.keys(sources).length).toBeGreaterThan(5);
    const users = Object.keys(sources).filter((path) => sources[path]?.includes("composer-fade"));
    expect(users.sort()).toEqual([
      // 样板页是 patterns.md 第 6 节的实景对照，必须与生产一致；新增第三处即视为把遮挡层铺开。
      "/src/dev/design-specimen/Workbench.tsx",
      "/src/features/chat/ChatWorkspace.tsx",
    ]);
  });
});

describe("T-042 macOS 风格滚动条", () => {
  const scrollbarCss = stripComments(SCROLLBAR_CSS);
  const allCss = stripComments(ALL_STYLES_CSS);

  it("滑块经自定义属性响应内容区悬停与滚动活跃态，悬停滑块加深，轨道透明且隐藏箭头", () => {
    expect(blockBody(scrollbarCss, "*")).toMatch(/--scrollbar-thumb-color:\s*transparent;/);
    expect(scrollbarCss).toMatch(
      /:is\([^)]+\):hover,\s*\[data-scrolling="true"\]\s*\{[^}]*--scrollbar-thumb-color:\s*var\(--scrollbar-thumb\);/,
    );
    expect(blockBody(scrollbarCss, "::-webkit-scrollbar-thumb")).toMatch(
      /background-color:\s*var\(--scrollbar-thumb-color\);/,
    );
    expect(allCss).not.toContain(":hover::-webkit-scrollbar-thumb");
    expect(scrollbarCss).toMatch(
      /::-webkit-scrollbar-thumb:hover,\s*::-webkit-scrollbar-thumb:active\s*\{[^}]*background-color:\s*var\(--scrollbar-thumb-hover\);/,
    );
    expect(blockBody(scrollbarCss, "::-webkit-scrollbar-button")).toMatch(/display:\s*none;/);
    expect(scrollbarCss).toMatch(/::-webkit-scrollbar-corner\s*\{[^}]*background-color:\s*transparent;/);
  });

  it("滚动条保持细轨道，滑块用透明边框留白而非整条轨道着色", () => {
    const bar = blockBody(scrollbarCss, "::-webkit-scrollbar");
    const width = /width:\s*(\d+)px;/.exec(bar ?? "")?.[1];
    expect(Number(width)).toBeLessThanOrEqual(12);
    expect(blockBody(scrollbarCss, "::-webkit-scrollbar-thumb")).toMatch(/background-clip:\s*padding-box;/);
  });

  it("不出现标准 scrollbar-width/scrollbar-color，否则 Chromium 121+ 会忽略伪元素样式", () => {
    expect(allCss).not.toMatch(/scrollbar-(?:width|color)\s*:/);
  });
});

describe("T-062 局部主题预览作用域", () => {
  const css = stripComments(CSS);
  const blocks = parseBlocks(CSS);

  it("亮/暗局部预览作用域的每一项变量值均与全局亮/暗主题块逐项一致", () => {
    const lightPreviewBody = blockBody(css, '[data-theme-preview="light"]');
    const darkPreviewBody = blockBody(css, '[data-theme-preview="dark"]');
    expect(lightPreviewBody).not.toBeNull();
    expect(darkPreviewBody).not.toBeNull();

    const lightPreview = customProperties(lightPreviewBody ?? "");
    const darkPreview = customProperties(darkPreviewBody ?? "");
    expect(lightPreview.size).toBeGreaterThanOrEqual(8);
    expect([...lightPreview.keys()].sort()).toEqual([...darkPreview.keys()].sort());

    for (const [key, value] of lightPreview) {
      expect(value, `light preview ${key}`).toBe(blocks.light.get(key));
    }
    for (const [key, value] of darkPreview) {
      expect(value, `dark preview ${key}`).toBe(blocks.darkAttr.get(key));
    }

    // 局部作用域须把所有覆写变量重绑到 Tailwind --color-*，否则 descendant 会继续继承 :root 求值后的全局颜色。
    const previewRebindBody = blockBody(css, "[data-theme-preview]");
    expect(previewRebindBody).not.toBeNull();
    const previewRebinds = customProperties(previewRebindBody ?? "");
    for (const key of lightPreview.keys()) {
      const tokenName = key.slice(2);
      expect(previewRebinds.get(`--color-${tokenName}`)).toBe(`var(${key})`);
    }
  });
});

describe("物理控件凹凸质感与主动作/呼吸点深度工具类", () => {
  const css = stripComments(CSS);
  const blocks = parseBlocks(CSS);

  it("亮/暗主题均定义控件凹槽、滑块深度、主动作高光与呼吸点光晕变量，并由语义 @utility 绑定", () => {
    expect(blocks.light.has("--control-track-depth")).toBe(true);
    expect(blocks.light.has("--control-thumb-depth")).toBe(true);
    expect(blocks.light.has("--btn-primary-highlight")).toBe(true);
    expect(blocks.light.has("--dot-accent-ring")).toBe(true);
    expect(blockBody(css, "@utility control-track-inset")).toContain("var(--control-track-depth)");
    expect(blockBody(css, "@utility control-thumb-raised")).toContain("var(--control-thumb-depth)");
    expect(blockBody(css, "@utility btn-primary-depth")).toContain("var(--btn-primary-highlight)");
    expect(blockBody(css, "@utility dot-accent-halo")).toContain("var(--dot-accent-ring)");
  });
});

describe("全局可交互控件手型指针", () => {
  const css = stripComments(CSS);

  it("在 @layer base 中为可用态按钮与常见交互角色设置 cursor: pointer，排除禁用态且允许工具类覆盖", () => {
    const baseLayer = blockBody(css, "@layer base");
    expect(baseLayer).not.toBeNull();
    expect(baseLayer).toContain('button:not(:disabled):not([aria-disabled="true"])');
    expect(baseLayer).toContain('[role="button"]:not(:disabled):not([aria-disabled="true"])');
    expect(baseLayer).toMatch(/cursor\s*:\s*pointer\s*;/);
  });
});

describe("设计文档与 styles.css 阴影档位一致性", () => {
  const { theme } = parseBlocks(CSS);
  const shadowClasses = [...theme.matchAll(/--shadow-([a-z][a-z-]*)\s*:\s*var\(/g)].map(
    (m) => `shadow-${m[1]}`,
  );

  it("docs/design/anti-patterns.md 第 1 节阴影白名单覆盖 styles.css 全部语义阴影类", () => {
    expect(shadowClasses.length).toBeGreaterThanOrEqual(2);
    const shadowRow = ANTI_PATTERNS_DOC.split(/\r?\n/).find((line) => line.includes("超标阴影与发光阴影"));
    expect(shadowRow).toBeDefined();
    for (const cls of shadowClasses) {
      expect(shadowRow, `anti-patterns.md 阴影白名单缺少 ${cls}`).toContain(`\`${cls}\``);
    }
  });

  it("docs/design/README.md 中声明的阴影档位数量与 styles.css 一致", () => {
    const matches = [...DESIGN_README_DOC.matchAll(/(\d+)\s*档(?:语义立体)?阴影/g)];
    expect(matches.length).toBeGreaterThanOrEqual(2);
    for (const match of matches) {
      expect(Number(match[1]), `README.md 阴影档位数字过期：${match[0]}`).toBe(shadowClasses.length);
    }
  });
});

function missingSwatchTokens(scalesSrc: string, cssSrc: string): string[] {
  const { theme } = parseBlocks(cssSrc);
  const declaredColors = new Set(
    [...theme.matchAll(/--color-([a-z][a-z0-9-]*)\s*:/g)].map((m) => m[1] ?? ""),
  );
  const blockMatch = /const\s+SWATCHES\b[\s\S]*?=\s*\[([\s\S]*?)\];/.exec(scalesSrc);
  if (!blockMatch?.[1]) throw new Error("Scales.tsx 中未找到 SWATCHES 定义");
  const missing: string[] = [];
  for (const boxMatch of blockMatch[1].matchAll(/\bbox\s*:\s*"([^"]+)"/g)) {
    for (const token of (boxMatch[1] ?? "").split(/\s+/)) {
      const m = /^(?:bg|text|border)-([a-z][a-z0-9-]*)$/.exec(token);
      const name = m?.[1];
      if (!name || /^\d+$/.test(name)) continue;
      if (!declaredColors.has(name)) {
        missing.push(token);
      }
    }
  }
  return missing;
}

describe("Scales.tsx 色卡与 styles.css @theme 同步", () => {
  it("Scales.tsx SWATCHES 中所有语义色类均已在 styles.css @theme 声明", () => {
    expect(missingSwatchTokens(SCALES_SOURCE, CSS)).toEqual([]);
  });

  it("负向样例：SWATCHES 残留已删除语义色（如 bg-surface-glass）会被拦截", () => {
    const stale = SCALES_SOURCE.replace(
      '{ token: "surface-raised", box: "bg-surface-raised" },',
      '{ token: "surface-raised", box: "bg-surface-raised" },\n  { token: "surface-glass", box: "bg-surface-glass" },',
    );
    expect(missingSwatchTokens(stale, CSS)).toEqual(["bg-surface-glass"]);
  });
});

describe("T-090 亮/暗双模式终端语义 Token 对比度（ADR-0026 第 5 节）", () => {
  const blocks = parseBlocks(CSS);
  const themes: [string, Map<string, string>][] = [
    ["亮色", blocks.light],
    ["暗色", blocks.darkAttr],
  ];
  const readableAnsiTokens = Array.from({ length: 15 }, (_, idx) => `terminal-ansi-${idx + 1}`);

  for (const [theme, vars] of themes) {
    it(`${theme}：终端正文与选区叠层达到 WCAG AA ≥ 4.5:1，光标 ≥ 3:1，ANSI 1..15 全部 ≥ 4.5:1`, () => {
      const fgRatio = measure(vars, theme, "terminal-fg", ["terminal-bg"]);
      expect(fgRatio, `${theme} terminal-fg / terminal-bg 实测 ${fgRatio.toFixed(2)}:1`).toBeGreaterThanOrEqual(4.5);

      const selectedFgRatio = measure(vars, theme, "terminal-fg", ["terminal-bg", "terminal-selection"]);
      expect(
        selectedFgRatio,
        `${theme} terminal-fg / (terminal-bg + terminal-selection) 实测 ${selectedFgRatio.toFixed(2)}:1`,
      ).toBeGreaterThanOrEqual(4.5);

      const cursorRatio = measure(vars, theme, "terminal-cursor", ["terminal-bg"]);
      expect(
        cursorRatio,
        `${theme} terminal-cursor / terminal-bg 实测 ${cursorRatio.toFixed(2)}:1`,
      ).toBeGreaterThanOrEqual(3);

      // 校验 ANSI 0 格式合法（亮色下兼顾 ≥ 4.5:1，暗色作为黑块底色只要求可解析）
      const ansi0Ratio = measure(vars, theme, "terminal-ansi-0", ["terminal-bg"]);
      if (theme === "亮色") {
        expect(ansi0Ratio, `${theme} terminal-ansi-0 实测 ${ansi0Ratio.toFixed(2)}:1`).toBeGreaterThanOrEqual(4.5);
      }

      for (const token of readableAnsiTokens) {
        const ratio = measure(vars, theme, token, ["terminal-bg"]);
        expect(ratio, `${theme} ${token} / terminal-bg 实测 ${ratio.toFixed(2)}:1`).toBeGreaterThanOrEqual(4.5);
      }

      const selectionStep = channelStep(vars, theme, ["terminal-bg"], ["terminal-bg", "terminal-selection"]);
      expect(selectionStep, `${theme} 终端选区与底色通道差 ${selectionStep.toFixed(1)}/255`).toBeGreaterThanOrEqual(
        MIN_FILL_STEP,
      );
    });
  }
});

describe("tokens.md 与 styles.css 语义色及终端 Token 同步", () => {
  it("styles.css @theme 中全部 --color-* 语义变量与核心 --terminal-* 变量均已在 docs/design/tokens.md 登记", () => {
    const themeBlock = /@theme\s*\{([\s\S]*?)\n\}/.exec(CSS)?.[1] ?? "";
    const themeColors = [...themeBlock.matchAll(/--color-([a-z0-9-]+)\s*:\s*var\((--[a-z0-9-]+)\)/g)].map(
      (match) => match[2] as string,
    );
    expect(themeColors.length).toBeGreaterThan(20);
    const missingThemeVars = themeColors.filter((name) => !TOKENS_DOC.includes(`\`${name}\``));
    expect(missingThemeVars, `docs/design/tokens.md 漏登记变量：${missingThemeVars.join(", ")}`).toEqual([]);

    const coreTerminalVars = ["--terminal-bg", "--terminal-fg", "--terminal-cursor", "--terminal-selection"];
    for (const name of coreTerminalVars) {
      expect(TOKENS_DOC, `docs/design/tokens.md 缺少 ${name}`).toContain(`\`${name}\``);
    }
    expect(TOKENS_DOC).toContain("--terminal-ansi-0");
    expect(TOKENS_DOC).toContain("--terminal-ansi-15");

    const syntaxVars = [
      "--syntax-keyword",
      "--syntax-string",
      "--syntax-number",
      "--syntax-comment",
      "--syntax-fn",
      "--syntax-type",
      "--syntax-attr",
    ];
    for (const name of syntaxVars) {
      expect(TOKENS_DOC, `docs/design/tokens.md 缺少 ${name}`).toContain(`\`${name}\``);
    }
  });

  it("theme.ts 亮/暗外壳底座底色常量与 styles.css --surface-sidebar 及根容器底色声明保持同步", () => {
    const blocks = parseBlocks(CSS);
    expect(LIGHT_SURFACE_SIDEBAR_HEX.toLowerCase()).toBe(blocks.light.get("--surface-sidebar"));
    expect(DARK_SURFACE_SIDEBAR_HEX.toLowerCase()).toBe(blocks.darkAttr.get("--surface-sidebar"));
    const css = stripComments(CSS);
    expect(css).toMatch(/html,\s*body,\s*#root\s*\{[^}]*background-color:\s*var\(--surface-sidebar\);/);
  });
});
