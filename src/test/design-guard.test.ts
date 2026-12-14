// @vitest-environment node
// design-guard 的配置启用与核心正反冒烟。
// 本文件以字符串保存违规样例，eslint.config.js 只对本文件关闭 design-guard。
// 代码与注释里不能直接写 emoji（hx check slop），样例中的 emoji 一律用 \u{...} 转义。
import { ESLint, type Linter } from "eslint";
import { beforeAll, describe, expect, it } from "vitest";

import { readAllSrcTsFiles } from "./src-fs";

const RULE = "design/design-guard";
const DOC = "docs/design/anti-patterns.md";
const SAMPLE_FILE = "src/features/sample/Sample.tsx";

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

async function expectBlocked(code: string, hint: string, filePath = SAMPLE_FILE) {
  const errors = await guard(code, filePath);
  expect(errors, code).toHaveLength(1);
  expect(errors[0]?.message).toContain(hint);
  expect(errors[0]?.message).toContain(DOC);
}

describe("design-guard：ESLint 启用校验与核心正反冒烟", () => {
  it("真实 eslint.config.js 启用配置正确，且 src 全部源码零 design-waiver 豁免", async () => {
    const sampleCfg = (await realEslint.calculateConfigForFile(SAMPLE_FILE)) as { rules?: Record<string, unknown> };
    const selfCfg = (await realEslint.calculateConfigForFile("src/test/design-guard.test.ts")) as {
      rules?: Record<string, unknown>;
    };
    expect(sampleCfg.rules?.[RULE]).toEqual([2]);
    expect(selfCfg.rules?.[RULE]).toEqual([0]);
    const [realResult] = await realEslint.lintText('export const C = () => <div className="bg-red-500" />;\n', {
      filePath: SAMPLE_FILE,
    });
    expect(realResult?.messages.filter((m) => m.ruleId === RULE)).toHaveLength(1);

    const sources = readAllSrcTsFiles();
    expect(sources.size).toBeGreaterThan(20);
    const waived = [...sources.entries()]
      .filter(([filePath, content]) => filePath !== "src/test/design-guard.test.ts" && content.includes("design-waiver"))
      .map(([filePath]) => filePath);
    expect(waived).toEqual([]);
  });

  it("负向冒烟：拦截散装调色板、渐变/阴影/模糊/任意值、AI 图标/Emoji、硬编码色与受限表面组合", async () => {
    await expectBlocked('export const C = () => <div className="bg-blue-500" />;\n', "bg-ink");
    await expectBlocked('export const C = () => <div className="bg-gradient-to-r" />;\n', "bg-surface-canvas");
    await expectBlocked('export const C = () => <div className="shadow-md" />;\n', "shadow-composer");
    await expectBlocked('export const C = () => <div className="backdrop-blur-sm" />;\n', "禁用裸模糊");
    await expectBlocked('export const C = () => <div className="bg-[#123456]" />;\n', "语义 Token 类");
    await expectBlocked('export const C = () => <div style={{ color: "#fff" }} />;\n', "--*");
    await expectBlocked('import Sparkles from "~icons/lucide/sparkles";\nexport const C = Sparkles;\n', "terminal");
    await expectBlocked('import Brain from "~icons/lucide/BrainCircuit";\nexport const C = Brain;\n', "terminal");
    await expectBlocked('import Wand from "~icons/lucide/wand-2";\nexport const C = Wand;\n', "terminal");
    await expectBlocked(
      'import OpenAi from "~icons/logos/openai-icon";\nexport const C = OpenAi;\n',
      "provider-icon.tsx",
    );
    await expectBlocked(
      'import BotLogo from "~icons/lobe-icons/bot";\nexport const C = BotLogo;\n',
      "terminal",
      "src/shared/provider-icon.tsx",
    );
    await expectBlocked('import { Sparkles } from "lucide-react";\nexport const C = Sparkles;\n', "terminal");
    await expectBlocked('import { Terminal } from "lucide-react";\nexport const C = Terminal;\n', "~icons/lucide/");
    await expectBlocked("export const load = () => import(`~icons/lucide/sparkles`);\n", "terminal");
    await expectBlocked("export const load = () => import(`~icons/logos/openai-icon`);\n", "provider-icon.tsx");
    await expectBlocked("export const load = () => import(`lucide-react`);\n", "~icons/lucide/");
    await expectBlocked("export const C = () => <button>\u{1F680} 发送</button>;\n", "~icons/lucide/*");
    await expectBlocked('export const C = () => <p className="text-fg-tertiary">文本</p>;\n', "text-fg-secondary");
    await expectBlocked(
      'export const C = () => <nav className="bg-surface-sidebar"><div className="bg-danger-soft">错误</div></nav>;\n',
      "bg-surface-sidebar",
    );
    await expectBlocked(
      'export const C = () => <div data-tauri-drag-region><span>85%</span></div>;\n',
      "data-tauri-drag-region",
    );
  });

  it("正向与豁免冒烟：语义 Token 类、合法图标/布局、有因 design-waiver 放行而无因报错", async () => {
    const legal = [
      'import Terminal from "~icons/lucide/terminal";',
      'export const C = () => <div className="w-[248px] bg-ink text-fg-secondary shadow-composer bg-accent/10" style={{ width: 248 }}><Terminal /></div>;',
      'export const swatch = "bg-blue-500"; // design-waiver: 展示原始色卡',
      "",
    ].join("\n");
    expect(await guard(legal)).toEqual([]);
    expect(
      await guard(
        'import ClaudeLogo from "~icons/lobe-icons/claude-color";\nexport const L = ClaudeLogo;\n',
        "src/shared/provider-icon.tsx",
      ),
    ).toEqual([]);

    const missingReason = await guard('export const swatch = "bg-blue-500"; // design-waiver:\n');
    expect(missingReason).toHaveLength(2);
    expect(missingReason.map((e) => e.message).join("\n")).toContain("design-waiver 必须写明原因");
  });
});
