// @vitest-environment node
// G-06（React 组件复杂度棘轮）与 G-10（渲染期 setState 与基础 UI 全局 DOM 越界查询）结构守卫：
// 用真实 eslint.config.js 对内存片段 lintText 验证正反样例，并对全仓 src/ 断言零违规。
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
        rules: {
          [GLOBAL_DOM_RULE]: libUiCfg.rules[GLOBAL_DOM_RULE],
        },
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

describe("arch-guard：G-06 组件复杂度棘轮（useState <= 8、useRef <= 8、Props <= 15）", () => {
  it("负向样例：超 8 个 useState、超 8 个 useRef（含别名/React 命名空间/memo 包装）均被拦截", async () => {
    const nineStates = [
      'import { useState as useS } from "react";',
      "export function BloatedState() {",
      ...Array.from({ length: 9 }, (_, i) => `  const [s${i}] = useS(${i});`),
      "  return <div>{s0}</div>;",
      "}",
    ].join("\n");
    const stateErrs = await lintRule(nineStates, COMPLEXITY_RULE);
    expect(stateErrs).toHaveLength(1);
    expect(stateErrs[0]?.message).toContain("9 个 useState（上限 8");

    const nineRefsMemo = [
      'import * as R from "react";',
      "export const BloatedRef = R.memo(R.forwardRef<HTMLDivElement>((_p, _ref) => {",
      ...Array.from({ length: 9 }, (_, i) => `  const r${i} = R.useRef(${i});`),
      "  return <div data-r={Boolean(r0)} />;",
      "}));",
    ].join("\n");
    const refErrs = await lintRule(nineRefsMemo, COMPLEXITY_RULE);
    expect(refErrs).toHaveLength(1);
    expect(refErrs[0]?.message).toContain("9 个 useRef（上限 8");
  });

  it("负向样例：超过 15 个字段的 interface Props、type 交叉 Props 与未命名内联 Props 均被拦截", async () => {
    const fields16 = Array.from({ length: 16 }, (_, i) => `  f${i}: number;`).join("\n");
    const ifaceErrs = await lintRule(`export interface HugeProps {\n${fields16}\n}\n`, COMPLEXITY_RULE);
    expect(ifaceErrs).toHaveLength(1);
    expect(ifaceErrs[0]?.message).toContain("HugeProps 声明了 16 个 Props 字段（上限 15");

    const typeErrs = await lintRule(
      `type Base = { base: string };\nexport type CombinedProps = Base & {\n${fields16}\n};\n`,
      COMPLEXITY_RULE,
    );
    expect(typeErrs).toHaveLength(1);
    expect(typeErrs[0]?.message).toContain("CombinedProps 声明了 16 个 Props 字段（上限 15");

    const inlineErrs = await lintRule(
      `export function InlineComp(props: {\n${fields16}\n}) { return <div>{props.f0}</div>; }\n`,
      COMPLEXITY_RULE,
    );
    expect(inlineErrs).toHaveLength(1);
    expect(inlineErrs[0]?.message).toContain("InlineComp 内联 Props");

    // 带 = {} 默认值的解构内联 Props（AssignmentPattern）同样受检
    const optFields16 = Array.from({ length: 16 }, (_, i) => `  f${i}?: number;`).join("\n");
    const defaultInlineErrs = await lintRule(
      `export function DefaultInlineComp({ f0 = 0 }: {\n${optFields16}\n} = {}) { return <div>{f0}</div>; }\n`,
      COMPLEXITY_RULE,
    );
    expect(defaultInlineErrs).toHaveLength(1);
    expect(defaultInlineErrs[0]?.message).toContain("DefaultInlineComp 内联 Props");
  });

  it("正向样例：单组件 8 state + 8 ref + 15 props 及多独立组件不误报", async () => {
    const fields15 = Array.from({ length: 15 }, (_, i) => `  f${i}: number;`).join("\n");
    const okCode = [
      'import { useRef, useState } from "react";',
      `export interface OkProps {\n${fields15}\n}`,
      "export function CompA(p: OkProps) {",
      ...Array.from({ length: 8 }, (_, i) => `  const [s${i}] = useState(${i});`),
      ...Array.from({ length: 8 }, (_, i) => `  const r${i} = useRef(${i});`),
      "  const helper = () => { const [nested] = useState(0); return nested; };",
      "  return <div>{p.f0}{s0}{String(Boolean(r0))}{helper()}</div>;",
      "}",
      "export function CompB() {",
      ...Array.from({ length: 8 }, (_, i) => `  const [b${i}] = useState(${i});`),
      "  return <div>{b0}</div>;",
      "}",
    ].join("\n");
    expect(await lintRule(okCode, COMPLEXITY_RULE)).toEqual([]);
  });

  it("棘轮基线：存量登记上限允许持平，超出基线 1 项即报硬错", async () => {
    const customEslint = new ESLint({
      overrideConfigFile: true,
      overrideConfig: [
        {
          files: ["src/**/*.{ts,tsx}"],
          languageOptions: resolvedLanguageOptions,
          plugins: { arch: archPlugin },
          rules: {
            [COMPLEXITY_RULE]: [
              "error",
              { baseline: { "src/features/sample/Legacy.tsx#Legacy": { useState: 10 } } },
            ],
          },
        },
      ],
    });
    const build = (count: number) =>
      [
        'import { useState } from "react";',
        "export function Legacy() {",
        ...Array.from({ length: count }, (_, i) => `  const [s${i}] = useState(${i});`),
        "  return <div>{s0}</div>;",
        "}",
      ].join("\n");

    const [atLimit] = await customEslint.lintText(build(10), {
      filePath: "src/features/sample/Legacy.tsx",
    });
    expect(atLimit?.messages.filter((m) => m.ruleId === COMPLEXITY_RULE)).toEqual([]);

    const [overLimit] = await customEslint.lintText(build(11), {
      filePath: "src/features/sample/Legacy.tsx",
    });
    const errs = overLimit?.messages.filter((m) => m.ruleId === COMPLEXITY_RULE) ?? [];
    expect(errs).toHaveLength(1);
    expect(errs[0]?.message).toContain("11 个 useState（上限 10");
  });
});

describe("arch-guard：G-10 渲染期 setState 与基础 UI 全局 DOM 越界查询", () => {
  it("负向样例：src/lib/ui/ 中多种全局 DOM 查询与绕过写法均被拦截", async () => {
    const badSamples = [
      'export const f = () => document.querySelector(".chat-root");',
      'export const f = () => document.querySelectorAll("button");',
      'export const f = () => document.getElementById("sidebar");',
      'export const f = () => document.getElementsByClassName("row");',
      'export const f = () => window.document.querySelector("#app");',
      'export const f = () => globalThis.document.body.querySelector("[data-x]");',
      'export const f = (el: HTMLElement) => el.ownerDocument.querySelector(".leak");',
      'export const f = () => document["querySelector"](".bracket");',
      'export const f = () => { const doc = document; return doc.querySelector(".alias"); };',
      'export const f = () => { const { querySelector } = document; return querySelector(".destruct"); };',
      // 伪造 label[for=...] 拼接后代或逗号选择器不得绕过白名单
      'export const f = (id: string) => document.querySelector(`label[for="${id}"] .descendant`);',
      'export const f = () => document.querySelector(\'label[for="x"], #other\');',
      'export const f = (id: string) => document.querySelectorAll(`label[for="${id}"]`);',
    ];
    for (const sample of badSamples) {
      const errs = await lintRule(`${sample}\n`, GLOBAL_DOM_RULE, LIB_UI_FILE);
      expect(errs, sample).toHaveLength(1);
      expect(errs[0]?.message).toContain("G-10");
    }
  });

  it("正向样例：label[for=...] 无障碍关联白名单、ref.current 局部查询与 Portal 挂 document.body 放行", async () => {
    const okCode = [
      'import { createPortal } from "react-dom";',
      "export function OkPrimitive({ el, id }: { el: HTMLElement | null; id: string }) {",
      "  const lbl1 = document.querySelector(`label[for=\"${id}\"]`);",
      '  const lbl2 = document.querySelector(\'label[for="field-id"]\');',
      '  const local = el?.querySelector("[role=option]");',
      '  const allLocal = el?.querySelectorAll("button");',
      "  const active = document.activeElement;",
      "  return createPortal(<div>{String(Boolean(lbl1 || lbl2 || local || allLocal || active))}</div>, document.body);",
      "}",
    ].join("\n");
    expect(await lintRule(okCode, GLOBAL_DOM_RULE, LIB_UI_FILE)).toEqual([]);
  });

  it("G-10 渲染期 setState：无守卫同步 setState 被拦截，条件派生重置模式放行", async () => {
    const badRender = [
      'import { useState } from "react";',
      "export function BadRender() {",
      "  const [count, setCount] = useState(0);",
      "  setCount(count + 1);",
      "  return <div>{count}</div>;",
      "}",
    ].join("\n");
    const errs = await lintRule(badRender, SET_STATE_IN_RENDER_RULE);
    expect(errs.length).toBeGreaterThanOrEqual(1);

    const derivedReset = [
      'import { useState } from "react";',
      "export function DerivedReset({ value }: { value: string }) {",
      "  const [prev, setPrev] = useState(value);",
      "  const [draft, setDraft] = useState(value);",
      "  if (value !== prev) {",
      "    setPrev(value);",
      "    setDraft(value);",
      "  }",
      "  return <div>{draft}</div>;",
      "}",
    ].join("\n");
    expect(await lintRule(derivedReset, SET_STATE_IN_RENDER_RULE)).toEqual([]);
  });
});

describe("arch-guard：H-056 Enter 提交 IME 合成态守卫", () => {
  it("负向样例：未校验 !isComposing、布尔取反写错及早返回漏守卫均被拦截", async () => {
    const badSamples = [
      'export const f = (e: KeyboardEvent, save: () => void) => { if (e.key === "Enter") { e.preventDefault(); save(); } };',
      'export const f = (e: KeyboardEvent, send: () => void) => { if ("Enter" === e.key && !e.shiftKey) { send(); } };',
      'export const f = (e: { key: string; nativeEvent: { isComposing: boolean } }, save: () => void) => { if (e.key === "Enter" && e.nativeEvent.isComposing) { save(); } };',
      'export const f = (e: KeyboardEvent, save: () => void) => { if (e.key !== "Enter") return; save(); };',
      'export const f = (e: { key: string; nativeEvent: { isComposing: boolean } }, save: () => void) => { if (e.key !== "Enter") return; save(); if (e.nativeEvent.isComposing) return; };',
    ];
    for (const sample of badSamples) {
      const errs = await lintRule(`${sample}\n`, IME_ENTER_RULE);
      expect(errs, sample).toHaveLength(1);
      expect(errs[0]?.message).toContain("H-056");
    }
  });

  it("正向样例：inline/前置/早返回 isComposing 守卫、纯 preventDefault 阻止与 ARIA 多键触发均放行", async () => {
    const okCode = [
      'export const inlineGuard = (e: { key: string; nativeEvent: { isComposing: boolean } }, save: () => void) => {',
      '  if (e.key === "Enter" && !e.nativeEvent.isComposing) save();',
      '};',
      'export const earlyReturnGuard = (e: { key: string; nativeEvent: { isComposing: boolean } }, save: () => void) => {',
      '  if (e.nativeEvent.isComposing) return;',
      '  if (e.key === "Enter") save();',
      '};',
      'export const invertedEarlyReturn = (e: { key: string; nativeEvent: { isComposing: boolean } }, save: () => void) => {',
      '  if (e.key !== "Enter" || e.nativeEvent.isComposing) return;',
      '  save();',
      '};',
      'export const innerGuard = (e: { key: string; nativeEvent: { isComposing: boolean } }, save: () => void) => {',
      '  if (e.key === "Enter") { if (e.nativeEvent.isComposing) return; save(); }',
      '};',
      'export const suppressOnly = (prevent: boolean, e: KeyboardEvent) => {',
      '  if (prevent && e.key === "Enter") { e.preventDefault(); }',
      '};',
      'export const ariaButton = (e: KeyboardEvent, open: () => void) => {',
      '  if (e.key === "ArrowDown" || e.key === "Enter" || e.key === " ") { e.preventDefault(); open(); }',
      '};',
    ].join("\n");
    expect(await lintRule(`${okCode}\n`, IME_ENTER_RULE)).toEqual([]);
  });
});

describe("arch-guard：真实 eslint.config.js 配置与全仓生产源码断言", () => {
  it("真实配置在 src/ 开启 G-06 / H-056、在 src/lib/ui/ 开启 G-10 且排除测试文件", async () => {
    const featCfg = (await realEslint.calculateConfigForFile(FEATURE_FILE)) as {
      rules?: Record<string, unknown>;
    };
    const uiCfg = (await realEslint.calculateConfigForFile(LIB_UI_FILE)) as {
      rules?: Record<string, unknown>;
    };
    const testCfg = (await realEslint.calculateConfigForFile("src/lib/ui/select.test.tsx")) as {
      rules?: Record<string, unknown>;
    };
    expect(featCfg.rules?.[COMPLEXITY_RULE]).toEqual([2]);
    expect(featCfg.rules?.[IME_ENTER_RULE]).toEqual([2]);
    expect(featCfg.rules?.[GLOBAL_DOM_RULE]).toBeUndefined();
    expect(uiCfg.rules?.[COMPLEXITY_RULE]).toEqual([2]);
    expect(uiCfg.rules?.[IME_ENTER_RULE]).toEqual([2]);
    expect(uiCfg.rules?.[GLOBAL_DOM_RULE]).toEqual([2]);
    expect(testCfg.rules?.[COMPLEXITY_RULE]).toBeUndefined();
    expect(testCfg.rules?.[IME_ENTER_RULE]).toBeUndefined();
    expect(testCfg.rules?.[GLOBAL_DOM_RULE]).toBeUndefined();
  });

  it("全仓 src/ 生产源码零 G-06 / G-10 / H-056 违规，且 arch-baseline.json 仅登记真实超标存量", async () => {
    const results = await fastEslint.lintFiles(["src/**/*.{ts,tsx}"]);
    expect(results.length).toBeGreaterThan(20);
    const errors = results.flatMap((r) =>
      r.messages
        .filter((m) => m.ruleId === COMPLEXITY_RULE || m.ruleId === GLOBAL_DOM_RULE || m.ruleId === IME_ENTER_RULE)
        .map((m) => `${r.filePath}:${m.line}: [${m.ruleId}] ${m.message}`),
    );
    expect(errors).toEqual([]);

    // 反向核验：去掉 baseline 后，arch-baseline.json#component_complexity 里每条存量确实超默认上限，防止僵尸基线滞留。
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
    const baselineEntries = Object.keys(BASELINE.component_complexity ?? {});
    for (const entry of baselineEntries) {
      const [relFile, symbol] = entry.split("#");
      if (!relFile || !symbol) continue;
      const [res] = await strictEslint.lintFiles([relFile]);
      const hits = res?.messages.filter((m) => m.ruleId === COMPLEXITY_RULE && m.message.includes(symbol)) ?? [];
      expect(hits.length, `${entry} 已达标 G-06，请从 harness/arch-baseline.json 移除`).toBeGreaterThan(0);
    }
  }, 30_000);
});
