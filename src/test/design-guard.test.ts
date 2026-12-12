// @vitest-environment node
// design-guard 的结构测试：用真实 eslint.config.js 去 lint 内存中的违规片段，正反样例锁住
// docs/design/anti-patterns.md 第 1 节的每一类禁止模式。只看 `bun run lint` 通过证明不了规则存在，
// 规则被误删、匹配写错或误报时现有源码照样是绿的。
// 本文件以字符串保存违规样例，eslint.config.js 只对本文件关闭 design-guard。
// 代码与注释里不能直接写 emoji（hx check slop），样例中的 emoji 一律用 \u{...} 转义。
import THEME_SOURCE from "tailwindcss/theme.css?raw";
import STYLES_SOURCE from "../styles.css?raw";
import { ESLint, type Linter } from "eslint";
import { beforeAll, describe, expect, it } from "vitest";

import { readAllSrcTsFiles } from "./src-fs";

const RULE = "design/design-guard";
const DOC = "docs/design/anti-patterns.md";
// 被 lint 的片段需要落在某个分层里，否则 boundaries 会额外报 no-unknown-files；这里只看 design-guard。
const SAMPLE_FILE = "src/features/sample/Sample.tsx";

// 独立于规则实现，从 Tailwind 自带主题读取默认色族：升级 Tailwind 新增色族时，
// 规则若没跟上，下面逐个色族的用例会直接失败。
const FAMILIES = [...new Set([...String(THEME_SOURCE).matchAll(/--color-([a-z]+)-50\s*:/g)].map((m) => m[1] ?? ""))];
// 同样独立于规则实现，从全站样式真相源（src/styles.css 及 src/styles/*.css）读取全部已声明的变量名；
// 新增 Token 自动进入“不得局部覆盖”的用例。
const STYLE_PARTIALS = import.meta.glob<string>("/src/styles/*.css", {
  query: "?raw",
  import: "default",
  eager: true,
});
const ALL_STYLES_SOURCE = [
  String(STYLES_SOURCE),
  ...Object.entries(STYLE_PARTIALS)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([, content]) => content),
].join("\n");
const TOKEN_VARS = [...new Set([...ALL_STYLES_SOURCE.matchAll(/(--[a-z][\w-]*)\s*:/g)].map((m) => m[1] ?? ""))];

let realEslint: ESLint;
let eslint: ESLint;

beforeAll(async () => {
  realEslint = new ESLint();
  // 从真实 eslint.config.js 提取已装配的 parser、design 插件与规则配置，
  // 跳过 boundaries / typescript-eslint 全量解析开销，同时保留对真实配置的强断言。
  const resolved = (await realEslint.calculateConfigForFile(SAMPLE_FILE)) as {
    languageOptions?: Linter.LanguageOptions;
    plugins?: Record<string, ESLint.Plugin>;
    rules?: Linter.RulesRecord;
  };
  const designPlugin = resolved.plugins?.design;
  const resolvedRule = resolved.rules?.[RULE];
  const resolvedLanguageOptions = resolved.languageOptions;
  if (!designPlugin || !resolvedRule || !resolvedLanguageOptions) {
    throw new Error(`真实 eslint.config.js 未在 ${SAMPLE_FILE} 正确注册并启用 ${RULE}`);
  }
  eslint = new ESLint({
    overrideConfigFile: true,
    overrideConfig: [
      {
        files: ["src/**/*.{ts,tsx}"],
        languageOptions: resolvedLanguageOptions,
        plugins: { design: designPlugin },
        rules: { [RULE]: resolvedRule },
      },
      {
        files: ["src/test/design-guard.test.ts"],
        rules: { [RULE]: "off" },
      },
    ],
  });
});

async function guard(code: string, filePath = SAMPLE_FILE) {
  const [result] = await eslint.lintText(code, { filePath });
  if (!result) throw new Error(`ESLint 没有返回 ${filePath} 的结果`);
  const fatal = result.messages.filter((m) => m.fatal);
  if (fatal.length > 0) throw new Error(`样例解析失败：${fatal.map((m) => m.message).join("; ")}`);
  return result.messages.filter((m) => m.ruleId === RULE);
}

function withClass(className: string) {
  return `export const C = () => <div className="${className}" />;\n`;
}

async function expectBlocked(code: string, hint: string) {
  const errors = await guard(code);
  expect(errors, code).toHaveLength(1);
  expect(errors[0]?.message).toContain(hint);
  expect(errors[0]?.message).toContain(DOC);
}

describe("design-guard：散装调色板", () => {
  it("从 Tailwind 主题读到完整默认色族", () => {
    expect(FAMILIES.length).toBeGreaterThanOrEqual(22);
    expect(FAMILIES).toEqual(expect.arrayContaining(["blue", "gray", "slate", "zinc", "neutral", "indigo"]));
  });

  it.each(FAMILIES)("bg-%s-500 被拦截", async (family) => {
    await expectBlocked(withClass(`bg-${family}-500`), "bg-ink");
  });

  it.each([
    "bg-blue-500",
    "text-gray-400",
    "border-slate-200",
    "hover:text-zinc-600",
    "hover:text-white",
    "text-white",
    "bg-black/50",
    "dark:md:bg-neutral-950",
    "!text-red-500",
    "text-red-500!",
    "divide-stone-100",
    "fill-sky-300",
    "placeholder:text-gray-400",
  ])("%s 被拦截并给出语义类", async (token) => {
    await expectBlocked(withClass(`flex ${token} p-2`), "text-fg-secondary");
  });

  it("variants 对象里不在 className 上的字符串同样受检", async () => {
    await expectBlocked('export const variants = { danger: "hover:bg-red-500" } as const;\n', "bg-ink");
  });

  it("模板字面量里的类名同样受检", async () => {
    await expectBlocked("export const cls = (on: boolean) => `px-2 ${on ? \"x\" : \"y\"} text-gray-400`;\n", "text-fg-secondary");
  });

  it("报错落在违规类名所在的列", async () => {
    const errors = await guard(withClass("flex bg-blue-500"));
    expect(errors).toHaveLength(1);
    expect(errors[0]?.line).toBe(1);
    expect(errors[0]?.column).toBe(withClass("flex bg-blue-500").indexOf("bg-blue-500") + 1);
  });
});

describe("design-guard：视觉任意值括号", () => {
  it.each([
    "bg-[#123456]",
    "bg-[#f5f5f7]",
    "text-[rgb(0,0,0)]",
    "rounded-[14px]",
    "rounded-tl-[3px]",
    "text-[13px]",
    "shadow-[0_0_20px_rgba(0,0,0,0.3)]",
    "backdrop-blur-[8px]",
    "animate-[spin_1s]",
    "bg-(--brand)",
    "hover:border-[#ddd]",
    "font-[650]",
    "[color:red]",
    "[box-shadow:0_0_4px_red]",
    // 审查 T-005 复审：视觉属性名单的每个分支、厂商前缀与 SVG/滚动条色值属性都要锁住。
    "[opacity:0.5]",
    "[filter:drop-shadow(0_0_4px_red)]",
    "[backdrop-filter:blur(8px)]",
    "[-webkit-backdrop-filter:blur(20px)_saturate(180%)]",
    "[-webkit-text-fill-color:transparent]",
    "[-webkit-text-stroke:1px_#0ff]",
    "[background-image:linear-gradient(red,blue)]",
    "[background:red]",
    "[font-size:13px]",
    "[line-height:1.1]",
    "[letter-spacing:0.1em]",
    "[animation:spin_1s]",
    "[mask-image:none]",
    "[border-radius:14px]",
    "[outline:2px_solid_red]",
    "[text-decoration-color:red]",
    "[stop-color:red]",
    "[scrollbar-color:#f0f_transparent]",
    "[caret-color:red]",
    "[column-rule:1px_solid_red]",
  ])("%s 被拦截", async (token) => {
    await expectBlocked(withClass(token), "语义 Token 类");
  });

  it.each(['cn("p-2 [color:red]")', '{ danger: "[color:red]" } as const', 'cva("", { variants: { a: { true: "[opacity:0.5]" } } })'])(
    "类名位置上的任意属性 %s 被拦截",
    async (expr) => {
      await expectBlocked(`declare function cn(...v: unknown[]): string;\ndeclare const cva: typeof cn;\nexport const v = ${expr};\n`, "语义 Token 类");
    },
  );
});

describe("design-guard：渐变、阴影、模糊、动画、焦点透明度", () => {
  it.each(["bg-gradient-to-r", "bg-linear-to-br", "bg-linear-45", "bg-radial", "bg-conic-180", "via-accent", "to-transparent", "from-10%"])(
    "渐变 %s 被拦截",
    async (token) => {
      await expectBlocked(withClass(token), "bg-surface-canvas");
    },
  );

  // 审查 T-005 首轮：只看直接父节点时，条件类名（&&、三元、clsx 对象、cva variants）里的裸词能绕过。
  it.each([
    ['cn("drop-shadow")', "shadow-composer"],
    ['cn("shadow")', "shadow-composer"],
    ['["hover:shadow"]', "shadow-composer"],
    ['["p-2 backdrop-blur"]', "禁用裸模糊"],
    ['cn("p-2", a && "shadow")', "shadow-composer"],
    ['cn(a ? "backdrop-blur" : "")', "禁用裸模糊"],
    ['clsx({ "drop-shadow": a })', "shadow-composer"],
    ['cva("p-2", { variants: { raised: { true: "shadow" } } })', "shadow-composer"],
    ['{ raised: "inset-shadow" } as const', "shadow-composer"],
    ['cn(["text-shadow"])', "shadow-composer"],
    ["cn(`backdrop-blur`)", "禁用裸模糊"],
    // 审查 T-005 复审：与无连字符的单词类同串、TS 断言与展开里的裸词。
    ['cva("p-2", { variants: { raised: { true: "rounded shadow" } } })', "shadow-composer"],
    ['cn("border backdrop-blur")', "禁用裸模糊"],
    ['{ card: "rounded drop-shadow" } as const', "shadow-composer"],
    ['cn("flex shadow")', "shadow-composer"],
    ['cn("shadow" as string)', "shadow-composer"],
    ['cn("backdrop-blur" satisfies string)', "禁用裸模糊"],
    ['cn(...["shadow"])', "shadow-composer"],
  ])("类名位置上的裸阴影/模糊词 %s 被拦截", async (expr, hint) => {
    const decls = "declare function cn(...v: unknown[]): string;\ndeclare const clsx: typeof cn;\ndeclare const cva: typeof cn;\ndeclare const a: boolean;\n";
    await expectBlocked(`${decls}export const v = ${expr};\n`, hint);
  });

  it.each([
    ['<div className={a ? "backdrop-blur" : undefined} />', "禁用裸模糊"],
    ['<div className={"shadow"} />', "shadow-composer"],
    ['<div className="shadow" />', "shadow-composer"],
    ['<div panelClassName="drop-shadow" />', "shadow-composer"],
    // 审查 T-005 复审：classNames 一类对象属性里的值同样是类名。
    ['<div classNames={{ root: "shadow" }} />', "shadow-composer"],
    ['<div classNames={{ panel: "rounded backdrop-blur" }} />', "禁用裸模糊"],
  ])("JSX 类名属性里的裸词 %s 被拦截", async (element, hint) => {
    await expectBlocked(`declare const a: boolean;\nexport const C = () => ${element};\n`, hint);
  });

  it("单独作为数据的命名空间名不按类名误报", async () => {
    expect(await guard('export const names = ["shadow", "inset-shadow", "drop-shadow", "text-shadow", "backdrop-blur"];\n')).toEqual([]);
  });

  it("from-indigo-500 只报一次", async () => {
    expect(await guard(withClass("from-indigo-500"))).toHaveLength(1);
  });

  it.each(["shadow", "shadow-md", "shadow-xl", "shadow-2xl", "shadow-inner", "drop-shadow-lg", "inset-shadow-sm", "text-shadow-md", "shadow-accent"])(
    "阴影 %s 被拦截",
    async (token) => {
      await expectBlocked(withClass(token), "shadow-composer");
    },
  );

  it.each(["backdrop-blur", "backdrop-blur-sm", "backdrop-blur-lg", "backdrop-blur-2xl", "blur-md"])(
    "裸模糊 %s 被拦截",
    async (token) => {
      await expectBlocked(withClass(token), "禁用裸模糊");
    },
  );

  it.each(["animate-spin", "animate-bounce", "animate-ping", "animate-pulse", "motion-safe:animate-spin"])(
    "动画 %s 被拦截",
    async (token) => {
      await expectBlocked(withClass(token), "animate-breathe");
    },
  );

  it.each(["ring-accent/35", "focus-visible:outline-accent/50", "focus:ring-offset-accent/20", "ring-accent/[0.4]"])(
    "带透明度的焦点指示 %s 被拦截",
    async (token) => {
      await expectBlocked(withClass(token), "ring-accent");
    },
  );
});

describe("design-guard：硬编码色值与内联样式", () => {
  // 审查 T-005 首轮：lucide 图标的 color 与 SVG 渐变/滤镜的色值属性同样能写死颜色。
  it.each([
    'fill="#0071e3"',
    'stroke="rgb(0 0 0)"',
    'fill={"#fff"}',
    "stroke={`red`}",
    'color="#0071e3"',
    'color="red"',
    'color="rgb(0 113 227)"',
    'color="oklch(0.6 0.2 250)"',
    'stopColor="#ff00ff"',
    'floodColor="red"',
    'lightingColor="hsl(0 0% 100%)"',
  ])("%s 被拦截", async (attr) => {
    await expectBlocked(`export const I = () => <svg ${attr} />;\n`, 'fill="currentColor"');
  });

  it.each([
    'style={{ color: "#fff" }}',
    'style={{ background: "red" }}',
    'style={{ fontFamily: "serif" }}',
    'style={{ "boxShadow": "none" }}',
    "style={styles}",
    "style={{ ...styles }}",
    "style={{ [key]: 1 }}",
  ])("%s 被拦截", async (attr) => {
    await expectBlocked(
      `const styles = {};\nconst key = "w";\nexport const C = () => <div ${attr} />;\nexport const u = [styles, key];\n`,
      "--*",
    );
  });

  it("每个违规键单独报错", async () => {
    const errors = await guard('export const C = () => <div style={{ width: 1, color: "red", opacity: 0.5 }} />;\n');
    expect(errors).toHaveLength(2);
  });
});

// 审查 T-005 复审第 7 条：--* 放行时可以在局部改写语义 Token，绕开整套白名单。
describe("design-guard：不得局部覆盖语义 Token 变量", () => {
  it("从 src/styles.css 与 src/styles/*.css 读到全部 Token 变量", () => {
    expect(Object.keys(STYLE_PARTIALS).length).toBeGreaterThanOrEqual(3);
    expect(TOKEN_VARS.length).toBeGreaterThanOrEqual(40);
    expect(TOKEN_VARS).toEqual(
      expect.arrayContaining(["--accent", "--elevation-composer", "--color-accent", "--surface-canvas", "--scrollbar-thumb-color"]),
    );
  });

  it.each(TOKEN_VARS)("任意属性类 [%s:x] 被拦截", async (name) => {
    await expectBlocked(withClass(`[${name}:x]`), "不能在局部覆盖");
  });

  it.each([
    "shadow-composer [--elevation-composer:0_0_30px_#a855f7]",
    "hover:[--accent:#f0f]",
    "[--tw-shadow:0_0_8px_red]",
    "[--tw-ring-color:red]",
  ])("%s 被拦截", async (classes) => {
    await expectBlocked(withClass(classes), "不能在局部覆盖");
  });

  it.each(['style={{ "--accent": "#ff00ff" }}', 'style={{ "--surface-canvas": "red" }}', 'style={{ "--tw-shadow": "0 0 8px red" }}'])(
    "%s 被拦截",
    async (attr) => {
      await expectBlocked(`export const C = () => <div ${attr} />;\n`, "不能在局部覆盖");
    },
  );

  it("未在 Token 中声明的新变量照常放行", async () => {
    const code = [
      'export const C = () => <div className="[--gap:4px] [--accentuate:1px] [--my-shadow:x] [--icon-color:x] p-2" style={{ "--x": "1px", "--panel-w": 248 }} />;',
      'export const log = (f: (s: string) => void) => f("[--accent:debug]");',
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });
});

describe("design-guard：AI 俗套图标", () => {
  it.each([
    'import { Sparkles } from "lucide-react";',
    'import { Sparkle } from "lucide-react";',
    'import { SparklesIcon } from "lucide-react";',
    'import { LucideBot } from "lucide-react";',
    'import { LucideSparklesIcon } from "lucide-react";',
    'import { Sparkles as Shine } from "lucide-react";',
    'import { Wand, Terminal } from "lucide-react";',
    'import { Wand2 } from "lucide-react";',
    'import { BrainCircuit } from "lucide-react";',
    'import { Rocket } from "lucide-react";',
    'import { Flame } from "lucide-react";',
    'import Sparkles from "lucide-react/icons/sparkles";',
    'import Wand from "lucide-react/icons/wand-2";',
    'import Bot from "lucide-react/dist/esm/icons/bot.js";',
    'export { Rocket } from "lucide-react";',
    'export const load = () => import("lucide-react/icons/brain-circuit");',
    'export * from "lucide-react/icons/sparkles";',
    // 审查 T-005 首轮：Wand2 在 lucide 上游的现名是 WandSparkles，Stars 是 Sparkles 的弃用别名。
    'import { WandSparkles } from "lucide-react";',
    'import { LucideWandSparklesIcon } from "lucide-react";',
    'import { Stars } from "lucide-react";',
    'import W from "lucide-react/icons/wand-sparkles";',
    'import S from "lucide-react/icons/stars";',
    // 审查 T-005 首轮：命名空间导入与 icons 映射表按成员访问图标。
    'import * as L from "lucide-react";\nexport const C = () => <L.Sparkles />;',
    'import * as L from "lucide-react";\nexport const I = L.Bot;',
    'import * as L from "lucide-react";\nexport const I = L["Rocket"];',
    'import { icons } from "lucide-react";\nexport const I = icons.Bot;',
    'import { icons as all } from "lucide-react";\nexport const C = () => <all.WandSparkles />;',
    // 审查 T-005 复审：命名空间上的 icons 映射表与解构取图标。
    'import * as L from "lucide-react";\nexport const I = L.icons.Sparkles;',
    'import * as L from "lucide-react";\nexport const { Sparkles } = L;',
    'import { icons } from "lucide-react";\nexport const { Bot: B } = icons;',
    'import * as L from "lucide-react";\nexport const { Flame } = L.icons;',
  ])("%s 被拦截", async (code) => {
    await expectBlocked(`${code}\n`, "Terminal");
  });

  it.each([
    '<DynamicIcon name="sparkles" />',
    "<DynamicIcon name={\"bot\"} />",
    "<DynamicIcon name={`flame`} />",
    '<DynamicIcon name="wand-sparkles" />',
    '<DynamicIcon name="stars" />',
  ])(
    "%s 被拦截",
    async (element) => {
      await expectBlocked(`export const C = () => ${element};\n`, "Terminal");
    },
  );

  it("中性图标与其他来源的同名导入不被拦截", async () => {
    const code = [
      'import { Terminal, FileText, Search, SlidersHorizontal, Plus, BotMessageSquare } from "lucide-react";',
      'import Sparkles from "./local-sparkles";',
      'import Search2 from "lucide-react/icons/search";',
      "export const parts = [Terminal, FileText, Search, SlidersHorizontal, Plus, BotMessageSquare, Sparkles, Search2];",
      'export const C = () => <DynamicIcon name="terminal" />;',
      'import * as L from "lucide-react";',
      'import { icons } from "lucide-react";',
      "export const more = [L.Terminal, icons.Search, L.icons];",
      "export const D = () => <L.FileText />;",
      "declare const other: { Sparkles: string };",
      "export const unrelated = other.Sparkles;",
      "export const { Terminal: T2 } = L;",
      "export const { Sparkles: S2 } = other;",
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });
});

// unplugin-icons 的 ~icons/<集合>/<图标> 虚拟模块：俗套图标在任何文件都拦，品牌图标原语里也不例外。
const BRAND_ICON_FILE = "src/shared/provider-icon.tsx";
const TERMINAL_SHELL_ICON_FILE = "src/shared/terminal-shell-icon.tsx";

describe("design-guard：~icons 俗套图标与品牌彩色收口", () => {
  it.each([
    'import Sparkles from "~icons/lucide/sparkles";',
    'import S from "~icons/ph/sparkle-fill";',
    'import S from "~icons/heroicons/sparkles-solid";',
    'import R from "~icons/mdi/robot";',
    'import R from "~icons/ri/robot-2-line";',
    'import B from "~icons/tabler/bot";',
    'import W from "~icons/lucide/wand-2";',
    'import W from "~icons/fa6-solid/wand-magic-sparkles";',
    'import W from "~icons/mdi/magic-wand";',
    'import B from "~icons/lucide/brain-circuit";',
    'import R from "~icons/tabler/rocket.jsx";',
    'import F from "~icons/mdi/flame?raw";',
    'import A from "~icons/material-symbols/auto-awesome-outline-rounded";',
    'import S from "virtual:icons/lucide/stars";',
    'export { default as Bot } from "~icons/lucide/bot";',
    'export * from "~icons/mdi/rocket";',
    'export const load = () => import("~icons/ph/sparkle");',
    // 审查 T-066 首轮：unplugin-icons 还接受 /~icons/、virtual/icons/ 前缀与任意扩展名。
    'import R from "~icons/mdi/robot.svg";',
    'import S from "/~icons/ph/sparkle";',
    'import B from "virtual/icons/lucide/bot";',
  ])("%s 在品牌图标原语里同样被拦截", async (code) => {
    for (const file of [BRAND_ICON_FILE, TERMINAL_SHELL_ICON_FILE]) {
      const errors = await guard(`${code}\n`, file);
      expect(errors, `${file}: ${code}`).toHaveLength(1);
      expect(errors[0]?.message).toContain("Terminal");
      expect(errors[0]?.message).toContain(DOC);
    }
  });

  it("俗套图标在普通文件只报俗套图标一条", async () => {
    await expectBlocked('import R from "~icons/mdi/robot";\n', "Terminal");
  });

  it.each([
    'import OpenAi from "~icons/logos/openai-icon";',
    'import Zhipu from "~icons/thesvg-color/zhipu";',
    'import Pwsh from "~icons/devicon/powershell";',
    'import Home from "~icons/mdi/home";',
    'import Chat from "virtual:icons/lucide/message-square";',
    'export { default as Logo } from "~icons/logos/anthropic-icon";',
    'export const load = () => import("~icons/logos/deepseek-icon");',
    'import L from "virtual/icons/logos/openai-icon";',
    'import L from "/~icons/logos/openai-icon.jsx";',
    'import L from "~icons/logos";',
  ])("%s 在品牌图标原语之外被拦截", async (code) => {
    await expectBlocked(`${code}\n`, "src/shared/provider-icon.tsx");
  });

  it("名字近似或位于旧路径的文件不放行", async () => {
    for (const file of [
      "src/shared/provider-icon-extra.tsx",
      "src/shared/terminal-shell-icon-extra.tsx",
      "src/lib/ui/provider-icon.tsx",
      "src/lib/ui/terminal-shell-icon.tsx",
    ]) {
      const errors = await guard('import Q from "~icons/logos/qwen-icon";\nexport const q = Q;\n', file);
      expect(errors).toHaveLength(1);
    }
  });

  it("品牌图标原语里的厂商与终端 shell 官方 logo 放行", async () => {
    const providerCode = [
      'import AnthropicLogo from "~icons/logos/anthropic-icon";',
      'import OpenAiLogo from "~icons/logos/openai-icon";',
      'import KimiLogo from "~icons/logos/kimi-icon-clean";',
      'import OpenAiLogoDark from "~icons/thesvg-color/openai-legacy-dark";',
      'import ZhipuLogo from "~icons/thesvg-color/zhipu";',
      'import BotMessage from "~icons/lucide/bot-message-square";',
      'import Bottom from "~icons/mdi/arrow-collapse-bottom";',
      'import Star from "~icons/mdi/star-four-points";',
      "export const all = [AnthropicLogo, OpenAiLogo, KimiLogo, OpenAiLogoDark, ZhipuLogo, BotMessage, Bottom, Star];",
      "",
    ].join("\n");
    expect(await guard(providerCode, BRAND_ICON_FILE)).toEqual([]);

    const shellCode = [
      'import PwshLogo from "~icons/devicon/powershell";',
      'import Ps51Logo from "~icons/vscode-icons/file-type-powershell";',
      'import GitLogo from "~icons/devicon/git";',
      'import BashLogo from "~icons/logos/bash-icon";',
      'import ZshLogo from "~icons/vscode-icons/file-type-zsh";',
      "export const shells = [PwshLogo, Ps51Logo, GitLogo, BashLogo, ZshLogo];",
      "",
    ].join("\n");
    expect(await guard(shellCode, TERMINAL_SHELL_ICON_FILE)).toEqual([]);
  });
});

describe("design-guard：Emoji", () => {
  it.each([
    "export const C = () => <button>\u{1F680} 发送</button>;\n",
    'export const label = "完成 \u2705";\n',
    "export const tip = `\u2728 ${1}`;\n",
    'export const heart = "\u2764\uFE0F";\n',
  ])("界面文案中的 emoji 被拦截：%s", async (code) => {
    await expectBlocked(code, "lucide-react");
  });

  it("排版符号与标题栏控件字符不是 emoji", async () => {
    const code = [
      'export const marks = "\u2013 \u25A1 \u2715 \u00A9 \u2192 \u2026";',
      "export const C = () => <span>&#x2715; \u00B7 1/2</span>;",
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });
});

describe("design-guard：text-fg-tertiary 对比度边界（T-024 gate_gap）", () => {
  it.each([
    'export const C = () => <p className="text-meta text-fg-tertiary">暂无可用模型</p>;\n',
    'export const C = () => <span className="shrink-0 text-fg-tertiary">同步</span>;\n',
    'export const C = () => <svg aria-hidden={false} className="text-fg-tertiary" />;\n',
    'declare function cn(...v: string[]): string; export const C = () => <div className={cn("text-ui", "text-fg-tertiary")}>说明</div>;\n',
  ])("正式可见文本使用 text-fg-tertiary 被拦截：%s", async (code) => {
    await expectBlocked(code, "text-fg-secondary");
  });

  it("placeholder/disabled 变体、禁用态分支、disabled 元素与 aria-hidden 装饰图标放行", async () => {
    const code = [
      "declare function cn(...v: Array<string | false>): string;",
      'export const A = () => <input className="placeholder:text-fg-tertiary" />;',
      'export const B = () => <button className="disabled:text-fg-tertiary">禁用</button>;',
      'export const C = () => <svg aria-hidden className="text-fg-tertiary" />;',
      'export const D = () => <button disabled className="text-fg-tertiary">禁用</button>;',
      'export const E = ({ disabled }: { disabled?: boolean }) => <span className={cn("text-meta", disabled ? "text-fg-tertiary" : "text-fg-secondary")}>提示</span>;',
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });
});

describe("design-guard：原生表单控件（行内控件宽度）", () => {
  const ROW_PRELUDE = [
    "declare function SettingsRow(p: { label: string; control: (ids: { id?: string }) => unknown }): null;",
    "declare function TextField(p: { id?: string; width?: string }): null;",
    "declare function Panel(p: { control: () => unknown }): null;",
  ].join("\n");

  it.each([
    'export const C = () => <SettingsRow label="名称" control={(ids) => <input {...ids} />} />;',
    'export const C = () => <SettingsRow label="名称" control={(ids) => <input {...ids} type="password" />} />;',
    'export const C = ({ t }: { t: string }) => <SettingsRow label="名称" control={(ids) => <input {...ids} type={t} />} />;',
    'export const C = () => <SettingsRow label="说明" control={(ids) => <textarea {...ids} />} />;',
    'export const C = () => <SettingsRow label="日期" control={(ids) => <input {...ids} type="date" />} />;',
    'export const C = () => <SettingsRow label="时间" control={(ids) => <input {...ids} type="time" />} />;',
    'export const C = () => <SettingsRow label="模型" control={(ids) => (<div className="flex gap-1.5"><input {...ids} className="w-44" /></div>)} />;',
  ])("SettingsRow 控件槽里的原生文本输入被拦截：%s", async (code) => {
    await expectBlocked(`${ROW_PRELUDE}\n${code}\n`, "TextField");
  });

  it("原生 select 在任何位置都被拦截", async () => {
    await expectBlocked('export const C = () => <select aria-label="主题" />;\n', "src/lib/ui/select.tsx");
  });

  it("TextField、非文本 input、控件槽外的原生输入与其他组件的 control 属性放行", async () => {
    const code = [
      ROW_PRELUDE,
      'export const A = () => <SettingsRow label="名称" control={(ids) => <TextField {...ids} />} />;',
      'export const B = () => <SettingsRow label="开关" control={(ids) => <input {...ids} type="checkbox" />} />;',
      'export const F = () => <SettingsRow label="音量" control={(ids) => <input {...ids} type="range" />} />;',
      'export const D = () => <input type="text" role="searchbox" aria-label="搜索" />;',
      'export const E = () => <Panel control={() => <input aria-label="其他" />} />;',
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });
});

describe("design-guard：侧栏表面禁用 bg-danger-soft（H-036）", () => {
  it.each([
    'export const C = () => <nav className="bg-surface-sidebar bg-danger-soft">错误</nav>;',
    'export const C = () => <nav className="bg-surface-sidebar"><div className="bg-danger-soft">错误</div></nav>;',
    'export const C = () => <nav className="bg-surface-sidebar"><div><span className="hover:bg-danger-soft">删除</span></div></nav>;',
    'declare function cn(...v: unknown[]): string; declare const err: boolean; export const C = () => <aside className={cn("w-60", "bg-surface-sidebar")}><div className={cn(err && "bg-danger-soft")} /></aside>;',
    'const SIDEBAR = "flex bg-surface-sidebar"; export const C = () => <nav className={SIDEBAR}><p className="bg-danger-soft">失败</p></nav>;',
  ])("bg-surface-sidebar 子树内使用 bg-danger-soft 被拦截：%s", async (code) => {
    await expectBlocked(`${code}\n`, "bg-surface-sidebar");
  });

  it("非侧栏表面及侧栏内经不透明表面（bg-surface-raised / bg-surface-canvas）隔断的 bg-danger-soft 放行", async () => {
    const code = [
      'export const A = () => <main className="bg-surface-canvas"><div className="bg-danger-soft text-danger">错误</div></main>;',
      'export const B = () => <nav className="bg-surface-sidebar"><div className="bg-surface-raised"><div className="bg-danger-soft text-danger">弹层警告</div></div></nav>;',
      'export const C = () => <nav className="bg-surface-sidebar"><span className="text-danger">纯文字错误</span></nav>;',
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });
});

describe("design-guard：深底与次级浅底子树禁用半透明 bg-accent-soft + text-accent（H-060 / H-064）", () => {
  it.each([
    [
      'export const C = () => <nav className="bg-surface-sidebar bg-accent-soft text-accent">工作区</nav>;',
      "bg-surface-sidebar",
    ],
    [
      'export const C = () => <div className="bg-terminal-bg bg-accent-soft text-accent">Agent</div>;',
      "bg-terminal-bg",
    ],
    [
      'export const C = () => <button className="bg-surface-subtle bg-accent-soft text-accent">推理</button>;',
      "bg-surface-subtle",
    ],
    [
      'export const C = () => <nav className="bg-surface-sidebar"><div><span className="bg-accent-soft text-accent">徽标</span></div></nav>;',
      "bg-surface-sidebar",
    ],
    [
      'export const C = () => <div className="bg-terminal-bg"><header><span className="bg-accent-soft text-accent">Agent</span></header></div>;',
      "bg-terminal-bg",
    ],
    [
      'export const C = () => <button className="bg-surface-subtle"><span className="bg-accent-soft text-accent">高</span></button>;',
      "bg-surface-subtle",
    ],
    [
      'const TERM = "flex bg-terminal-bg"; export const C = () => <div className={TERM}><span className="hover:bg-accent-soft text-accent">Agent</span></div>;',
      "bg-terminal-bg",
    ],
    [
      'const SUBTLE = "rounded-sm bg-surface-subtle"; export const C = () => <div className={SUBTLE}><span className="bg-accent-soft text-accent">思考</span></div>;',
      "bg-surface-subtle",
    ],
    [
      'declare function cn(...v: unknown[]): string; declare const active: boolean; export const C = () => <aside className={cn("w-60", "bg-surface-sidebar")}><span className={cn("bg-accent-soft", active && "text-accent")}>徽标</span></aside>;',
      "bg-surface-sidebar",
    ],
    [
      'export const C = () => <div className="bg-terminal-bg"><div className="bg-accent-soft"><span className="text-accent">Agent</span></div></div>;',
      "bg-terminal-bg",
    ],
    [
      'export const C = () => <div className="bg-surface-subtle"><div className="bg-accent-soft"><span className="text-accent">推理</span></div></div>;',
      "bg-surface-subtle",
    ],
    [
      'declare const raised: boolean; export const C = () => <nav className="bg-surface-sidebar"><div className={raised ? "bg-surface-raised" : ""}><span className="bg-accent-soft text-accent">徽标</span></div></nav>;',
      "bg-surface-sidebar",
    ],
    [
      'export const C = () => <nav className="bg-surface-sidebar"><div className="bg-surface-subtle"><span className="bg-accent-soft text-accent">徽标</span></div></nav>;',
      "bg-surface-subtle",
    ],
  ])("受限底色子树内同时使用 bg-accent-soft 与 text-accent 被拦截：%s", async (code, surface) => {
    const errors = await guard(`${code}\n`);
    expect(errors, code).toHaveLength(1);
    expect(errors[0]?.message).toContain(surface);
    expect(errors[0]?.message).toContain("bg-accent-tint");
    expect(errors[0]?.message).toContain(DOC);
  });

  it("合法替代 bg-accent-tint、非受限表面（surface-raised / surface-canvas）与带原因 design-waiver 放行", async () => {
    const code = [
      'export const A = () => <nav className="bg-surface-sidebar"><span className="border border-accent-border bg-accent-tint text-accent">工作区</span></nav>;',
      'export const B = () => <div className="bg-terminal-bg"><span className="border border-accent-border bg-accent-tint text-accent">Agent</span></div>;',
      'export const B2 = () => <button className="bg-surface-subtle"><span className="bg-accent-tint text-accent">高</span></button>;',
      'export const C = () => <main className="bg-surface-canvas"><span className="bg-accent-soft text-accent">使用中</span></main>;',
      'export const D = () => <nav className="bg-surface-sidebar"><div className="bg-surface-raised"><span className="bg-accent-soft text-accent">使用中</span></div></nav>;',
      'export const E = () => <nav className="bg-surface-sidebar"><div className="bg-surface-canvas"><span className="bg-accent-soft text-accent">使用中</span></div></nav>;',
      'export const F = () => <div className="bg-terminal-bg"><div className="bg-surface-raised"><span className="bg-accent-soft text-accent">Agent</span></div></div>;',
      'export const F2 = () => <div className="bg-surface-subtle"><div className="bg-surface-raised"><span className="bg-accent-soft text-accent">使用中</span></div></div>;',
      'export const G = () => <nav className="bg-surface-sidebar"><div className="bg-accent-soft text-fg">普通文本</div><span className="text-accent">纯文字</span></nav>;',
      'export const G2 = () => <div className="bg-surface-subtle"><div className="bg-accent-soft text-fg">普通文本</div><span className="text-accent">纯文字</span></div>;',
      "export const H = () => (",
      '  <div className="bg-terminal-bg">',
      "    {/* design-waiver: 仅作演示色卡 */}",
      '    <span className="bg-accent-soft text-accent">演示</span>',
      "  </div>",
      ");",
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });
});

describe("design-guard：data-tauri-drag-region 非交互后代透传（H-043）", () => {
  it.each([
    'export const C = () => <div data-tauri-drag-region><span>85%</span></div>;',
    'export const C = () => <header data-tauri-drag-region><div data-tauri-drag-region><span>标题</span></div></header>;',
    'export const C = () => <div data-tauri-drag-region><div className="flex"><span data-tauri-drag-region>标题</span></div></div>;',
    'export const C = () => <div data-tauri-drag-region><svg aria-hidden /></div>;',
    // 条件 pointer-events-none（无论内联三元还是经变量抽离）都不能保证稳定穿透，须拦截
    'declare const off: boolean; export const C = () => <div data-tauri-drag-region><span className={off ? "pointer-events-none" : ""}>文本</span></div>;',
    'declare const off: boolean; const cls = off ? "pointer-events-none" : ""; export const C = () => <div data-tauri-drag-region><span className={cls}>标题</span></div>;',
  ])("drag-region 内漏挂属性的非交互后代被拦截：%s", async (code) => {
    await expectBlocked(`${code}\n`, "data-tauri-drag-region");
  });

  it("后代同步挂 data-tauri-drag-region、无条件 pointer-events-none 子树、交互控件及纯交互控件组容器放行", async () => {
    const code = [
      "declare function Button(p: { children?: unknown; onClick?: () => void }): null;",
      'const STATIC_PASS = "pointer-events-none inline-flex";',
      'export const A = () => <header data-tauri-drag-region><div data-tauri-drag-region><span data-tauri-drag-region>标题</span></div></header>;',
      'export const B = () => <div data-tauri-drag-region><span className="pointer-events-none inline-flex"><span>zach-agent</span><svg aria-hidden /></span><span className={STATIC_PASS}><span>静态透传</span></span><Button>收起</Button></div>;',
      'export const C = () => <header data-tauri-drag-region><button type="button"><span>关闭</span></button><div className="flex"><Button>最小化</Button><Button>关闭</Button></div></header>;',
      'export const D = () => <div data-tauri-drag-region><div role="button" tabIndex={0}><span>操作</span></div></div>;',
      'export const E = () => <div><span>普通非拖动区域</span></div>;',
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });
});

describe("design-guard：合法写法不被误伤", () => {
  it("布局括号、语义类、动画与实色焦点环", async () => {
    const classes = [
      "max-w-[740px] w-[248px] grid-cols-[1fr_auto] h-[calc(100vh-40px)] translate-x-[3px] w-1/2",
      "bg-ink text-fg-secondary border-hairline text-on-ink bg-surface-canvas hover:bg-fill-hover",
      "shadow-composer shadow-popover shadow-none composer-fade animate-breathe animate-none",
      "ring-accent focus-visible:ring-2 focus-visible:ring-accent outline-accent bg-accent/10",
      "rounded-md rounded-none text-ui text-meta duration-140 ease-apple [--gap:4px] [width:12px]",
      "bg-transparent text-current border-current disabled:opacity-50",
    ].join(" ");
    expect(await guard(withClass(classes))).toEqual([]);
  });

  it("style 字面量对象中的白名单键与 CSS 变量", async () => {
    const code =
      'export const C = () => <div style={{ width: 248, height: "100%", minWidth: 0, maxHeight: 400, inset: 0, top: 1, right: 2, bottom: 3, left: 4, transform: "none", translate: "1px", flexBasis: 0, gridTemplateColumns: "1fr auto", gridTemplateRows: "auto", "--x": "1px" }} />;\n';
    expect(await guard(code)).toEqual([]);
  });

  it("fill/stroke 使用 currentColor、none 或引用", async () => {
    const code =
      'export const I = () => <svg fill="none" stroke="currentColor"><path fill="url(#g)" stroke="var(--fg)" /></svg>;\n';
    expect(await guard(code)).toEqual([]);
  });

  // 审查 T-005 复审：组件的 color prop 常接收语义色名，只有像色值字面量时才算硬编码。
  it.each([
    'fill="transparent"',
    'fill="inherit"',
    'stroke="context-stroke"',
    'color="currentColor"',
    'stopColor="var(--accent)"',
    'color="danger"',
    'color="accent"',
    'color="fg-secondary"',
  ])(
    "色值属性 %s 放行",
    async (attr) => {
      expect(await guard(`export const I = () => <svg ${attr} />;\n`)).toEqual([]);
    },
  );

  it("普通文案与 DOM 事件名不按类名误报", async () => {
    const code = [
      'export const words = ["to-do", "from-scratch", "shadow-root", "blur", "animate-me-not", "red-500"];',
      'export const bind = (el: HTMLElement) => el.addEventListener("blur", () => undefined);',
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });

  // 审查 T-005 首轮：多 token 字符串一律当类名时，英文文案里的 shadow 与 [模块:动作] 日志前缀被误报。
  it("英文文案里的阴影词与日志前缀不按类名误报", async () => {
    const code = [
      "declare function log(...v: unknown[]): void;",
      "declare function t(key: string): string;",
      'export const C = () => <button aria-label="Toggle window shadow" title="add a drop shadow" />;',
      'export const hints = ["Add a drop shadow", t("toggle backdrop blur"), "inner text shadow"];',
      'log("[agent:init] ready");',
      'log("[chat:send] failed", "[agent:init]");',
      // 审查 T-005 复审：模块名恰好是 CSS 属性名的日志前缀，以及以类名为键的文案映射表。
      'log("[background:sync] start");',
      'log("[font:load] done");',
      'log("[animation:frame]", 1);',
      'export const labels = { "drop-shadow": "投影", "backdrop-blur": "背景模糊" };',
      'export const toggle = "toggle window shadow";',
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });

  it("真实 eslint.config.js 在 src/**/*.tsx 开启 design-guard 且仅对本测试文件关闭", async () => {
    const sampleCfg = (await realEslint.calculateConfigForFile(SAMPLE_FILE)) as { rules?: Record<string, unknown> };
    const selfCfg = (await realEslint.calculateConfigForFile("src/test/design-guard.test.ts")) as {
      rules?: Record<string, unknown>;
    };
    expect(sampleCfg.rules?.[RULE]).toEqual([2]);
    expect(selfCfg.rules?.[RULE]).toEqual([0]);
    const [realResult] = await realEslint.lintText(withClass("bg-red-500"), { filePath: SAMPLE_FILE });
    expect(realResult?.messages.filter((m) => m.ruleId === RULE)).toHaveLength(1);
  });

  // 全仓 ESLint 校验已由 `bun run lint` 强制执行；此处直接通过 ts.sys 轻量读取 src/ 原文确保零 design-waiver 豁免。
  it("当前 src 全部源码零 design-waiver 豁免（全仓 ESLint 由 bun run lint 承担）", () => {
    const sources = readAllSrcTsFiles();
    expect(sources.size).toBeGreaterThan(20);
    const waived = [...sources.entries()]
      .filter(([filePath, content]) => filePath !== "src/test/design-guard.test.ts" && content.includes("design-waiver"))
      .map(([filePath]) => filePath);
    expect(waived).toEqual([]);
  });
});

describe("design-guard：design-waiver 豁免", () => {
  it("行尾注释写明原因时放行该行", async () => {
    expect(await guard('export const swatch = "bg-blue-500"; // design-waiver: 展示原始色卡\n')).toEqual([]);
  });

  it("上一行单独的注释写明原因时放行下一行", async () => {
    const code = [
      "// design-waiver: 展示原始色卡",
      'export const swatch = "bg-blue-500";',
      "export const C = () => (",
      "  <div>",
      "    {/* design-waiver: 动态图表配色 */}",
      '    <svg fill="#0071e3" />',
      "  </div>",
      ");",
      "",
    ].join("\n");
    expect(await guard(code)).toEqual([]);
  });

  it.each(["// design-waiver", "// design-waiver:", "// design-waiver:   "])("无原因的 %s 不放行且额外报错", async (comment) => {
    const errors = await guard(`export const swatch = "bg-blue-500"; ${comment}\n`);
    expect(errors).toHaveLength(2);
    expect(errors.map((e) => e.message).join("\n")).toContain("design-waiver 必须写明原因");
  });

  it("豁免只作用于紧邻的一行", async () => {
    const code = [
      "// design-waiver: 展示原始色卡",
      "",
      'export const a = "bg-blue-500";',
      'export const b = "bg-red-500"; // design-waiver: 展示原始色卡',
      'export const c = "bg-green-500";',
      "",
    ].join("\n");
    const errors = await guard(code);
    expect(errors.map((e) => e.line)).toEqual([3, 5]);
  });
});
