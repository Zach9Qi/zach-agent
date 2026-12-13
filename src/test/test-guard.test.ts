// @vitest-environment node
// 测试反模式 AST 守卫（no-brittle-selectors / no-raw-glob-source-scan / no-trivial-e2e-css）的 ESLint 启用与正反冒烟。
import { ESLint, type Linter } from "eslint";
import { beforeAll, describe, expect, it } from "vitest";

const BRITTLE_RULE = "test-guard/no-brittle-selectors";
const RAW_GLOB_RULE = "test-guard/no-raw-glob-source-scan";
const TRIVIAL_E2E_CSS_RULE = "test-guard/no-trivial-e2e-css";

const TSX_TEST_FILE = "src/features/demo/Demo.test.tsx";
const SRC_TEST_FILE = "src/test/demo-guard.test.ts";
const E2E_SPEC_FILE = "e2e/demo.spec.ts";

let realEslint: ESLint;
let fastEslint: ESLint;

beforeAll(async () => {
  realEslint = new ESLint();
  const tsxCfg = (await realEslint.calculateConfigForFile(TSX_TEST_FILE)) as {
    languageOptions?: Linter.LanguageOptions;
    plugins?: Record<string, ESLint.Plugin>;
    rules?: Linter.RulesRecord;
  };
  const srcTestCfg = (await realEslint.calculateConfigForFile(SRC_TEST_FILE)) as {
    languageOptions?: Linter.LanguageOptions;
    plugins?: Record<string, ESLint.Plugin>;
    rules?: Linter.RulesRecord;
  };
  const e2eCfg = (await realEslint.calculateConfigForFile(E2E_SPEC_FILE)) as {
    languageOptions?: Linter.LanguageOptions;
    plugins?: Record<string, ESLint.Plugin>;
    rules?: Linter.RulesRecord;
  };

  const plugin = tsxCfg.plugins?.["test-guard"];
  if (
    !plugin ||
    !tsxCfg.languageOptions ||
    !srcTestCfg.languageOptions ||
    !e2eCfg.languageOptions ||
    !tsxCfg.rules?.[BRITTLE_RULE] ||
    !srcTestCfg.rules?.[RAW_GLOB_RULE] ||
    !e2eCfg.rules?.[TRIVIAL_E2E_CSS_RULE]
  ) {
    throw new Error("真实 eslint.config.js 未正确启用 test-guard 规则。");
  }

  fastEslint = new ESLint({
    overrideConfigFile: true,
    overrideConfig: [
      {
        files: ["src/**/*.test.tsx"],
        languageOptions: tsxCfg.languageOptions,
        plugins: { "test-guard": plugin },
        rules: { [BRITTLE_RULE]: tsxCfg.rules[BRITTLE_RULE] },
      },
      {
        files: ["src/test/**/*.{ts,tsx}"],
        languageOptions: srcTestCfg.languageOptions,
        plugins: { "test-guard": plugin },
        rules: { [RAW_GLOB_RULE]: srcTestCfg.rules[RAW_GLOB_RULE] },
      },
      {
        files: ["e2e/**/*.{ts,mts,cts}"],
        languageOptions: e2eCfg.languageOptions,
        plugins: { "test-guard": plugin },
        rules: { [TRIVIAL_E2E_CSS_RULE]: e2eCfg.rules[TRIVIAL_E2E_CSS_RULE] },
      },
    ],
  });
});

async function lintRule(code: string, ruleId: string, filePath: string) {
  const [result] = await fastEslint.lintText(code, { filePath });
  if (!result) throw new Error(`ESLint 未返回 ${filePath} 结果`);
  const fatal = result.messages.filter((m) => m.fatal);
  if (fatal.length > 0) throw new Error(`样例解析失败：${fatal.map((m) => m.message).join("; ")}`);
  return result.messages.filter((m) => m.ruleId === ruleId);
}

describe("test-guard：测试反模式 ESLint 启用与正反冒烟", () => {
  it("真实配置按测试文件域精准挂载规则，生产源码不误触发", async () => {
    const prodCfg = (await realEslint.calculateConfigForFile("src/features/demo/Demo.tsx")) as {
      rules?: Record<string, unknown>;
    };
    const tsxCfg = (await realEslint.calculateConfigForFile(TSX_TEST_FILE)) as {
      rules?: Record<string, unknown>;
    };
    const srcTestCfg = (await realEslint.calculateConfigForFile(SRC_TEST_FILE)) as {
      rules?: Record<string, unknown>;
    };
    const e2eCfg = (await realEslint.calculateConfigForFile(E2E_SPEC_FILE)) as {
      rules?: Record<string, unknown>;
    };
    expect(prodCfg.rules?.[BRITTLE_RULE]).toBeUndefined();
    expect(tsxCfg.rules?.[BRITTLE_RULE]).toEqual([2]);
    expect(srcTestCfg.rules?.[RAW_GLOB_RULE]).toEqual([2]);
    expect(e2eCfg.rules?.[TRIVIAL_E2E_CSS_RULE]).toEqual([2]);
  });

  it("no-brittle-selectors 拦截 CSS 类选择器与非白名单 data-*，放行语义查询与白名单探针", async () => {
    const bad = [
      'document.querySelector(".step-card");',
      'document.querySelector("div.step-card");',
      'el.querySelector(".terminal-xterm-host.secret-cls");',
      'document.querySelectorAll("[data-summary-duration]");',
      'el.getAttribute("data-tool-status");',
      'expect(el).toHaveAttribute("data-internal-step", "1");',
    ].join("\n");
    const badHits = await lintRule(bad, BRITTLE_RULE, TSX_TEST_FILE);
    expect(badHits).toHaveLength(6);

    const ok = [
      'screen.getByRole("button", { name: "发送" });',
      'document.querySelector("[data-testid=\'ok\']");',
      'document.querySelector("[data-workbench-chat]");',
      'el.querySelector(".terminal-xterm-host");',
      'el.querySelector("textarea.xterm-helper-textarea");',
      'expect(el).toHaveAttribute("data-tauri-drag-region");',
    ].join("\n");
    expect(await lintRule(ok, BRITTLE_RULE, TSX_TEST_FILE)).toEqual([]);
  });

  it("no-raw-glob-source-scan 拦截 src/test/ 新增 ?raw 扫描，仅放行白名单 CSS 扫描", async () => {
    const bad = 'const s = import.meta.glob("/src/features/**/*.tsx", { query: "?raw", eager: true });';
    expect(await lintRule(bad, RAW_GLOB_RULE, SRC_TEST_FILE)).toHaveLength(1);

    const badEvenInAllowlist = 'const s = import.meta.glob("/src/dev/Scales.tsx", { query: "?raw", eager: true });';
    expect(await lintRule(badEvenInAllowlist, RAW_GLOB_RULE, "src/test/design-tokens.test.ts")).toHaveLength(1);

    const okCss = 'const s = import.meta.glob("/src/styles/*.css", { query: "?raw", import: "default", eager: true });';
    expect(await lintRule(okCss, RAW_GLOB_RULE, "src/test/design-tokens.test.ts")).toEqual([]);
  });

  it("no-trivial-e2e-css 拦截 cursor 等非物理布局琐碎样式断言，放行真实几何与主题颜色断言", async () => {
    const bad = [
      'await expect(btn).toHaveCSS("cursor", "pointer");',
      'const c = window.getComputedStyle(el).cursor;',
      'const p = window.getComputedStyle(el).getPropertyValue("cursor");',
    ].join("\n");
    expect(await lintRule(bad, TRIVIAL_E2E_CSS_RULE, E2E_SPEC_FILE)).toHaveLength(3);

    const ok = [
      'await expect(icon).toHaveCSS("color", expectedFg);',
      'const overflow = window.getComputedStyle(el).overflowY;',
      'const overflowProp = window.getComputedStyle(el).getPropertyValue("overflow-y");',
    ].join("\n");
    expect(await lintRule(ok, TRIVIAL_E2E_CSS_RULE, E2E_SPEC_FILE)).toEqual([]);
  });
});
