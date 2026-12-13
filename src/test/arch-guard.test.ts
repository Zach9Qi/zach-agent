// @vitest-environment node
// G-06（组件复杂度棘轮）、G-10（渲染期 setState 与基础 UI 全局 DOM 查询）与 H-056（IME Enter 守卫）的 ESLint 启用与正反冒烟。
import { ESLint, type Linter } from "eslint";
import { beforeAll, describe, expect, it } from "vitest";

import BASELINE from "../../harness/arch-baseline.json";

const COMPLEXITY_RULE = "arch/component-complexity";
const GLOBAL_DOM_RULE = "arch/no-global-dom-query";
const IME_ENTER_RULE = "arch/require-ime-guard-on-enter";
const SET_STATE_IN_RENDER_RULE = "react-hooks/set-state-in-render";

const FEATURE_FILE = "src/features/sample/Sample.tsx";
const LIB_UI_FILE = "src/lib/ui/sample-primitive.tsx";

let realEslint: ESLint;
let fastEslint: ESLint;
let archPlugin: ESLint.Plugin;
let resolvedLanguageOptions: Linter.LanguageOptions;

beforeAll(async () => {
  realEslint = new ESLint();
  const featureCfg = (await realEslint.calculateConfigForFile(FEATURE_FILE)) as {
    languageOptions?: Linter.LanguageOptions;
    plugins?: Record<string, ESLint.Plugin>;
    rules?: Linter.RulesRecord;
  };
  const libUiCfg = (await realEslint.calculateConfigForFile(LIB_UI_FILE)) as {
    plugins?: Record<string, ESLint.Plugin>;
    rules?: Linter.RulesRecord;
  };

  const resolvedArch = featureCfg.plugins?.arch ?? libUiCfg.plugins?.arch;
  const resolvedReactHooks = featureCfg.plugins?.["react-hooks"];
  if (
    !resolvedArch ||
    !resolvedReactHooks ||
    !featureCfg.languageOptions ||
    !featureCfg.rules?.[COMPLEXITY_RULE] ||
    !featureCfg.rules?.[IME_ENTER_RULE] ||
    !libUiCfg.rules?.[GLOBAL_DOM_RULE] ||
    !featureCfg.rules?.[SET_STATE_IN_RENDER_RULE]
  ) {
    throw new Error("真实 eslint.config.js 未正确启用 arch-guard（G-06 / G-10 / H-056）或 react-hooks/set-state-in-render");
  }
  archPlugin = resolvedArch;
  resolvedLanguageOptions = featureCfg.languageOptions;

  fastEslint = new ESLint({
    overrideConfigFile: true,
    overrideConfig: [
      {
        files: ["src/**/*.{ts,tsx}"],
        ignores: ["src/test/**", "src/**/*.test.*", "src/**/*.spec.*"],
        languageOptions: resolvedLanguageOptions,
        plugins: { arch: archPlugin, "react-hooks": resolvedReactHooks },
        rules: {
          [COMPLEXITY_RULE]: featureCfg.rules[COMPLEXITY_RULE],
          [IME_ENTER_RULE]: featureCfg.rules[IME_ENTER_RULE],
          [SET_STATE_IN_RENDER_RULE]: featureCfg.rules[SET_STATE_IN_RENDER_RULE],
        },
      },
      {
        files: ["src/lib/ui/**/*.{ts,tsx}"],
        ignores: ["src/lib/ui/**/*.test.*", "src/lib/ui/**/*.spec.*"],
        languageOptions: resolvedLanguageOptions,
        plugins: { arch: archPlugin },
        rules: { [GLOBAL_DOM_RULE]: libUiCfg.rules[GLOBAL_DOM_RULE] },
      },
    ],
  });
});

async function lintRule(code: string, ruleId: string, filePath = FEATURE_FILE) {
  const [result] = await fastEslint.lintText(code, { filePath });
  if (!result) throw new Error(`ESLint 未返回 ${filePath} 结果`);
  const fatal = result.messages.filter((m) => m.fatal);
  if (fatal.length > 0) throw new Error(`样例解析失败：${fatal.map((m) => m.message).join("; ")}`);
  return result.messages.filter((m) => m.ruleId === ruleId);
}

describe("arch-guard：ESLint 启用校验、核心正反冒烟与零僵尸基线", () => {
  it("真实配置在 src/ 开启 G-06 / H-056、在 src/lib/ui/ 开启 G-10 且排除测试文件", async () => {
    const featCfg = (await realEslint.calculateConfigForFile(FEATURE_FILE)) as { rules?: Record<string, unknown> };
    const uiCfg = (await realEslint.calculateConfigForFile(LIB_UI_FILE)) as { rules?: Record<string, unknown> };
    const testCfg = (await realEslint.calculateConfigForFile("src/lib/ui/select.test.tsx")) as {
      rules?: Record<string, unknown>;
    };
    expect(featCfg.rules?.[COMPLEXITY_RULE]).toEqual([2]);
    expect(featCfg.rules?.[IME_ENTER_RULE]).toEqual([2]);
    expect(featCfg.rules?.[SET_STATE_IN_RENDER_RULE]).toBeDefined();
    expect(featCfg.rules?.[GLOBAL_DOM_RULE]).toBeUndefined();
    expect(uiCfg.rules?.[GLOBAL_DOM_RULE]).toEqual([2]);
    expect(testCfg.rules?.[COMPLEXITY_RULE]).toBeUndefined();
    expect(testCfg.rules?.[IME_ENTER_RULE]).toBeUndefined();
    expect(testCfg.rules?.[GLOBAL_DOM_RULE]).toBeUndefined();
  });

  it("G-06 组件复杂度：超 8 state / 15 props 拦截，上限内放行", async () => {
    const nineStates = [
      'import { useState } from "react";',
      "export function Bloated() {",
      ...Array.from({ length: 9 }, (_, i) => `  const [s${i}] = useState(${i});`),
      "  return <div>{s0}</div>;",
      "}",
    ].join("\n");
    expect(await lintRule(nineStates, COMPLEXITY_RULE)).toHaveLength(1);

    const fields16 = Array.from({ length: 16 }, (_, i) => `  f${i}: number;`).join("\n");
    expect(await lintRule(`export interface HugeProps {\n${fields16}\n}\n`, COMPLEXITY_RULE)).toHaveLength(1);

    const okCode = [
      'import { useRef, useState } from "react";',
      "export function OkComp({ a }: { a: number }) {",
      "  const [s] = useState(a); const r = useRef(0);",
      "  return <div>{s}{String(Boolean(r))}</div>;",
      "}",
    ].join("\n");
    expect(await lintRule(okCode, COMPLEXITY_RULE)).toEqual([]);
  });

  it("G-10 与 H-056：拦截全局 DOM 查询、裸渲染 setState 与无 IME 守卫 Enter，放行合规写法", async () => {
    expect(await lintRule('export const f = () => document.querySelector(".chat-root");\n', GLOBAL_DOM_RULE, LIB_UI_FILE)).toHaveLength(1);
    expect(await lintRule('export const f = (id: string) => document.querySelector(`label[for="${id}"]`);\n', GLOBAL_DOM_RULE, LIB_UI_FILE)).toEqual([]);

    const badRender = 'import { useState } from "react";\nexport function Bad() { const [c, setC] = useState(0); setC(c + 1); return <div>{c}</div>; }\n';
    expect((await lintRule(badRender, SET_STATE_IN_RENDER_RULE)).length).toBeGreaterThanOrEqual(1);

    const badEnter = 'export const f = (e: KeyboardEvent, save: () => void) => { if (e.key === "Enter") save(); };\n';
    const okEnter = 'export const f = (e: { key: string; nativeEvent: { isComposing: boolean } }, save: () => void) => { if (e.key === "Enter" && !e.nativeEvent.isComposing) save(); };\n';
    expect(await lintRule(badEnter, IME_ENTER_RULE)).toHaveLength(1);
    expect(await lintRule(okEnter, IME_ENTER_RULE)).toEqual([]);
  });

  it("arch-baseline.json#component_complexity 零僵尸基线", async () => {
    const baselineEntries = Object.keys(BASELINE.component_complexity ?? {});
    if (baselineEntries.length === 0) {
      expect(baselineEntries).toEqual([]);
      return;
    }
    const strictEslint = new ESLint({
      overrideConfigFile: true,
      overrideConfig: [
        {
          files: ["src/**/*.{ts,tsx}"],
          languageOptions: resolvedLanguageOptions,
          plugins: { arch: archPlugin },
          rules: { [COMPLEXITY_RULE]: ["error", { baseline: {} }] },
        },
      ],
    });
    for (const entry of baselineEntries) {
      const [relFile, symbol] = entry.split("#");
      expect(Boolean(relFile && symbol), `无效的 arch-baseline 条目：${entry}`).toBe(true);
      if (!relFile || !symbol) continue;
      const [res] = await strictEslint.lintFiles([relFile]);
      const hits = res?.messages.filter((m) => m.ruleId === COMPLEXITY_RULE && m.message.includes(symbol)) ?? [];
      expect(hits.length, `${entry} 已达标 G-06，请从 harness/arch-baseline.json 移除`).toBeGreaterThan(0);
    }
  });
});
