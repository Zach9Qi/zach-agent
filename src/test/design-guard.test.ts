// @vitest-environment node
// design-guard 的代表性正反冒烟：用真实 eslint.config.js 配置校验规则在场与关键边界。
// 本文件以字符串保存违规样例，eslint.config.js 只对本文件关闭 design-guard。
// 代码与注释里不能直接写 emoji（hx check slop），样例中的 emoji 一律用 \u{...} 转义。
import { ESLint, type Linter } from "eslint";
import { beforeAll, describe, expect, it } from "vitest";

import { readAllSrcTsFiles } from "./src-fs";

const RULE = "design/design-guard";
const DOC = "docs/design/anti-patterns.md";
// 被 lint 的片段需要落在某个分层里，否则 boundaries 会额外报 no-unknown-files；这里只看 design-guard。
const SAMPLE_FILE = "src/features/sample/Sample.tsx";
const BRAND_ICON_FILE = "src/shared/provider-icon.tsx";
const TERMINAL_SHELL_ICON_FILE = "src/shared/terminal-shell-icon.tsx";

let realEslint: ESLint;
let eslint: ESLint;

beforeAll(async () => {
  realEslint = new ESLint();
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

async function expectBlocked(code: string, hint: string, filePath = SAMPLE_FILE) {
  const errors = await guard(code, filePath);
  expect(errors, code).toHaveLength(1);
  expect(errors[0]?.message).toContain(hint);
  expect(errors[0]?.message).toContain(DOC);
}

describe("design-guard：代表性反模式与边界冒烟", () => {
  it("散装调色板与任意视觉括号（含 variants / 模板字面量 / cn）均被拦截且精确定位列号", async () => {
    await expectBlocked(withClass("bg-blue-500"), "bg-ink");
    await expectBlocked(withClass("text-slate-400"), "text-fg-secondary");
    await expectBlocked('export const variants = { danger: "hover:bg-red-500" } as const;\n', "bg-ink");
    await expectBlocked(
      "export const cls = (on: boolean) => `px-2 ${on ? \"x\" : \"y\"} text-gray-400`;\n",
      "text-fg-secondary",
    );
    await expectBlocked(withClass("bg-[#123456]"), "语义 Token 类");
    await expectBlocked(withClass("rounded-[14px]"), "语义 Token 类");
    await expectBlocked(
      'declare function cn(...v: unknown[]): string;\nexport const v = cn("p-2 [color:red]");\n',
      "语义 Token 类",
    );
  });

  it("裸渐变、阴影、模糊、动画与半透明焦点环（含条件表达式）均被拦截，纯数据数组不误报", async () => {
    await expectBlocked(withClass("bg-gradient-to-r"), "bg-surface-canvas");
    expect(await guard(withClass("from-indigo-500"))).toHaveLength(1);
    await expectBlocked(withClass("shadow-md"), "shadow-composer");
    await expectBlocked(withClass("backdrop-blur-sm"), "禁用裸模糊");
    await expectBlocked(withClass("animate-spin"), "animate-breathe");
    await expectBlocked(withClass("ring-accent/35"), "ring-accent");
    await expectBlocked(
      'declare function cn(...v: unknown[]): string;\ndeclare const a: boolean;\nexport const v = cn("p-2", a && "shadow");\n',
      "shadow-composer",
    );
    await expectBlocked(
      'declare const a: boolean;\nexport const C = () => <div classNames={{ panel: a ? "backdrop-blur" : "" }} />;\n',
      "禁用裸模糊",
    );
    expect(
      await guard('export const names = ["shadow", "inset-shadow", "drop-shadow", "text-shadow", "backdrop-blur"];\n'),
    ).toEqual([]);
  });

  it("SVG 硬编码色值、非法 style 键与局部覆写语义 Token 被拦截，未申报 CSS 变量放行", async () => {
    await expectBlocked('export const I = () => <svg fill="#0071e3" />;\n', 'fill="currentColor"');
    await expectBlocked('export const I = () => <svg stopColor="#ff00ff" />;\n', 'fill="currentColor"');
    await expectBlocked('export const C = () => <div style={{ color: "#fff" }} />;\n', "--*");
    expect(await guard('export const C = () => <div style={{ width: 1, color: "red", opacity: 0.5 }} />;\n')).toHaveLength(2);
    await expectBlocked(withClass("[--accent:#f0f]"), "不能在局部覆盖");
    await expectBlocked(withClass("shadow-composer [--elevation-composer:none]"), "不能在局部覆盖");
    await expectBlocked('export const C = () => <div style={{ "--surface-canvas": "red" }} />;\n', "不能在局部覆盖");
    expect(
      await guard(
        'export const C = () => <div className="[--gap:4px] p-2" style={{ "--panel-w": 248 }} />;\n',
      ),
    ).toEqual([]);
  });

  it("AI 俗套图标、~icons 非原语导入与 Emoji 被拦截，中性图标、品牌原语与排版符号放行", async () => {
    await expectBlocked('import { Sparkles } from "lucide-react";\nexport const C = Sparkles;\n', "Terminal");
    await expectBlocked('import * as L from "lucide-react";\nexport const I = L.Bot;\n', "Terminal");
    await expectBlocked('export const C = () => <DynamicIcon name="sparkles" />;\n', "Terminal");
    await expectBlocked('import R from "~icons/mdi/robot";\nexport const r = R;\n', "Terminal", BRAND_ICON_FILE);
    await expectBlocked('import OpenAi from "~icons/logos/openai-icon";\nexport const o = OpenAi;\n', BRAND_ICON_FILE);
    await expectBlocked(
      'import Q from "~icons/logos/qwen-icon";\nexport const q = Q;\n',
      BRAND_ICON_FILE,
      "src/shared/provider-icon-extra.tsx",
    );
    await expectBlocked("export const C = () => <button>\u{1F680} 发送</button>;\n", "lucide-react");

    const legal = [
      'import { Terminal, Search } from "lucide-react";',
      'export const marks = "\u2013 \u25A1 \u2715 \u00A9 \u2192 \u2026";',
      "export const parts = [Terminal, Search];",
      "",
    ].join("\n");
    expect(await guard(legal)).toEqual([]);
    expect(await guard('import OpenAi from "~icons/logos/openai-icon";\nexport const o = OpenAi;\n', BRAND_ICON_FILE)).toEqual([]);
    expect(
      await guard('import Pwsh from "~icons/devicon/powershell";\nexport const p = Pwsh;\n', TERMINAL_SHELL_ICON_FILE),
    ).toEqual([]);
  });

  it("text-fg-tertiary 对比度边界与原生表单控件规则", async () => {
    await expectBlocked('export const C = () => <p className="text-meta text-fg-tertiary">暂无可用模型</p>;\n', "text-fg-secondary");
    await expectBlocked('export const C = () => <svg aria-hidden={false} className="text-fg-tertiary" />;\n', "text-fg-secondary");

    const rowPrelude = [
      "declare function SettingsRow(p: { label: string; control: (ids: { id?: string }) => unknown }): null;",
      "declare function TextField(p: { id?: string }): null;",
    ].join("\n");
    await expectBlocked(`${rowPrelude}\nexport const C = () => <SettingsRow label="名称" control={(ids) => <input {...ids} />} />;\n`, "TextField");
    await expectBlocked(`${rowPrelude}\nexport const C = () => <SettingsRow label="说明" control={(ids) => <textarea {...ids} />} />;\n`, "TextField");
    await expectBlocked('export const C = () => <select aria-label="主题" />;\n', "src/lib/ui/select.tsx");

    const legal = [
      rowPrelude,
      'export const A = () => <input className="placeholder:text-fg-tertiary" />;',
      'export const B = () => <svg aria-hidden className="text-fg-tertiary" />;',
      'export const C = () => <SettingsRow label="名称" control={(ids) => <TextField {...ids} />} />;',
      'export const D = () => <SettingsRow label="开关" control={(ids) => <input {...ids} type="checkbox" />} />;',
      "",
    ].join("\n");
    expect(await guard(legal)).toEqual([]);
  });

  it("H-036 侧栏禁 bg-danger-soft、H-060/H-064 受限底禁 bg-accent-soft+text-accent、H-043 drag-region 透传", async () => {
    await expectBlocked(
      'export const C = () => <nav className="bg-surface-sidebar"><div className="bg-danger-soft">错误</div></nav>;\n',
      "bg-surface-sidebar",
    );
    await expectBlocked(
      'export const C = () => <div className="bg-terminal-bg"><div className="bg-accent-soft"><span className="text-accent">Agent</span></div></div>;\n',
      "bg-accent-tint",
    );
    await expectBlocked(
      'export const C = () => <button className="bg-surface-subtle"><span className="bg-accent-soft text-accent">高</span></button>;\n',
      "bg-accent-tint",
    );
    await expectBlocked('export const C = () => <div data-tauri-drag-region><span>85%</span></div>;\n', "data-tauri-drag-region");
    await expectBlocked(
      'declare const off: boolean; export const C = () => <div data-tauri-drag-region><span className={off ? "pointer-events-none" : ""}>文本</span></div>;\n',
      "data-tauri-drag-region",
    );

    const legal = [
      'export const A = () => <nav className="bg-surface-sidebar"><div className="bg-surface-raised"><span className="bg-danger-soft text-danger">弹层</span><span className="bg-accent-soft text-accent">标签</span></div></nav>;',
      'export const B = () => <div className="bg-terminal-bg"><span className="border border-accent-border bg-accent-tint text-accent">Agent</span></div>;',
      'export const C = () => <header data-tauri-drag-region><span className="pointer-events-none">zach-agent</span><button type="button">关闭</button></header>;',
      "",
    ].join("\n");
    expect(await guard(legal)).toEqual([]);
  });

  it("合法布局类、白名单 style、currentColor 与英文文案/日志前缀不被误报", async () => {
    const classes =
      "max-w-[740px] w-[248px] grid-cols-[1fr_auto] bg-ink text-fg-secondary border-hairline bg-surface-canvas shadow-composer composer-fade animate-breathe ring-accent bg-accent/10";
    const legal = [
      `export const A = () => <div className="${classes}" style={{ width: 248, minWidth: 0, transform: "none" }} />;`,
      'export const B = () => <svg fill="none" stroke="currentColor" color="accent" />;',
      'declare function log(...v: unknown[]): void; log("[background:sync] start", "toggle window shadow");',
      "",
    ].join("\n");
    expect(await guard(legal)).toEqual([]);
  });

  it("真实 eslint.config.js 启用配置正确，且 src 全部源码零 design-waiver 豁免", async () => {
    const sampleCfg = (await realEslint.calculateConfigForFile(SAMPLE_FILE)) as { rules?: Record<string, unknown> };
    const selfCfg = (await realEslint.calculateConfigForFile("src/test/design-guard.test.ts")) as {
      rules?: Record<string, unknown>;
    };
    expect(sampleCfg.rules?.[RULE]).toEqual([2]);
    expect(selfCfg.rules?.[RULE]).toEqual([0]);
    const [realResult] = await realEslint.lintText(withClass("bg-red-500"), { filePath: SAMPLE_FILE });
    expect(realResult?.messages.filter((m) => m.ruleId === RULE)).toHaveLength(1);

    const sources = readAllSrcTsFiles();
    expect(sources.size).toBeGreaterThan(20);
    const waived = [...sources.entries()]
      .filter(([filePath, content]) => filePath !== "src/test/design-guard.test.ts" && content.includes("design-waiver"))
      .map(([filePath]) => filePath);
    expect(waived).toEqual([]);
  });

  it("design-waiver 豁免语义：有原因放行紧邻下一行，无原因额外报错", async () => {
    expect(await guard('export const swatch = "bg-blue-500"; // design-waiver: 展示原始色卡\n')).toEqual([]);
    const missingReason = await guard('export const swatch = "bg-blue-500"; // design-waiver:\n');
    expect(missingReason).toHaveLength(2);
    expect(missingReason.map((e) => e.message).join("\n")).toContain("design-waiver 必须写明原因");

    const scoped = await guard(
      [
        "// design-waiver: 展示原始色卡",
        "",
        'export const a = "bg-blue-500";',
        'export const b = "bg-red-500"; // design-waiver: 展示原始色卡',
        'export const c = "bg-green-500";',
        "",
      ].join("\n"),
    );
    expect(scoped.map((e) => e.line)).toEqual([3, 5]);
  });
});
