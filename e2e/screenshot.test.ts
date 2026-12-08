// @vitest-environment node
import { execFile } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

import type { Page, TestInfo } from "@playwright/test";
import ts from "typescript";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  DUAL_SCHEMES,
  saveAcceptanceScreenshot,
  shouldRunFunctionalScheme,
} from "./screenshot";

const execFileAsync = promisify(execFile);
const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const PLAYWRIGHT_CLI = path.join(REPO_ROOT, "node_modules", "@playwright", "test", "cli.js");

interface PwJsonTest {
  projectName?: string;
}

interface PwJsonSpec {
  title: string;
  file: string;
  tests?: PwJsonTest[];
}

interface PwJsonSuite {
  title?: string;
  file?: string;
  specs?: PwJsonSpec[];
  suites?: PwJsonSuite[];
}

interface PwJsonReport {
  errors?: unknown[];
  suites?: PwJsonSuite[];
}

interface ListedTest {
  file: string;
  suites: string[];
  title: string;
  scheme: "light" | "dark" | "neutral";
  normalizedKey: string;
  fullKey: string;
}

interface ListedResult {
  errors: unknown[];
  tests: ListedTest[];
}

function parseScheme(suites: string[]): "light" | "dark" | "neutral" {
  for (const title of suites) {
    if (title.endsWith("（light）")) return "light";
    if (title.endsWith("（dark）")) return "dark";
  }
  return "neutral";
}

function collectSuites(suites: PwJsonSuite[] | undefined, ancestors: string[], out: ListedTest[]): void {
  if (!suites) return;
  for (const suite of suites) {
    const nextAncestors = suite.title ? [...ancestors, suite.title] : ancestors;
    for (const spec of suite.specs ?? []) {
      const copies = Math.max(1, spec.tests?.length ?? 1);
      const scheme = parseScheme(nextAncestors);
      const normalizedSuites = nextAncestors.map((title) => title.replace(/（(?:light|dark)）$/, ""));
      const normalizedKey = `${spec.file} :: ${normalizedSuites.join(" > ")} :: ${spec.title}`;
      const fullKey = `${spec.file} :: ${nextAncestors.join(" > ")} :: ${spec.title}`;
      for (let i = 0; i < copies; i += 1) {
        out.push({
          file: spec.file,
          suites: nextAncestors,
          title: spec.title,
          scheme,
          normalizedKey,
          fullKey,
        });
      }
    }
    collectSuites(suite.suites, nextAncestors, out);
  }
}

async function listPlaywrightTests(overrides: Record<string, string>): Promise<ListedResult> {
  const env: NodeJS.ProcessEnv = { ...process.env, NO_COLOR: "1" };
  delete env.E2E_ALL_SCHEMES;
  delete env.E2E_SCREENSHOTS;
  Object.assign(env, overrides);

  const { stdout } = await execFileAsync(
    process.execPath,
    [PLAYWRIGHT_CLI, "test", "--list", "--reporter=json"],
    { cwd: REPO_ROOT, env, maxBuffer: 10 * 1024 * 1024 },
  );
  const report = JSON.parse(stdout) as PwJsonReport;
  const tests: ListedTest[] = [];
  collectSuites(report.suites, [], tests);
  return { errors: report.errors ?? [], tests };
}

function unwrapCalleeRoot(expr: ts.Expression): ts.Identifier | null {
  let cur: ts.Expression = expr;
  while (true) {
    if (ts.isIdentifier(cur)) return cur;
    if (ts.isPropertyAccessExpression(cur)) {
      cur = cur.expression;
      continue;
    }
    if (ts.isCallExpression(cur)) {
      cur = cur.expression;
      continue;
    }
    return null;
  }
}

function isDescribeCall(expr: ts.Expression): boolean {
  if (ts.isIdentifier(expr) && expr.text === "describe") return true;
  if (ts.isPropertyAccessExpression(expr)) {
    if (expr.name.text === "describe") {
      const root = unwrapCalleeRoot(expr.expression);
      return root !== null && root.text === "test";
    }
    return isDescribeCall(expr.expression);
  }
  if (ts.isCallExpression(expr)) {
    return isDescribeCall(expr.expression);
  }
  return false;
}

function isTestRegistrationCall(node: ts.CallExpression): "describe" | "case" | null {
  const root = unwrapCalleeRoot(node.expression);
  if (!root) return null;
  if (root.text !== "test" && root.text !== "it" && root.text !== "describe") {
    return null;
  }
  return isDescribeCall(node.expression) ? "describe" : "case";
}

function isWhitelistedFunctionalSchemeGuard(relPath: string, condition: ts.Expression): boolean {
  const normalized = relPath.replace(/\\/g, "/");
  if (!normalized.startsWith("e2e/") || !normalized.endsWith(".spec.ts")) {
    return false;
  }
  return (
    ts.isCallExpression(condition) &&
    ts.isIdentifier(condition.expression) &&
    condition.expression.text === "shouldRunFunctionalScheme" &&
    condition.arguments.length === 1
  );
}

/**
 * AST 守卫：禁止在测试文件里用非白名单条件（if / 三元 / 短路 / switch）绕过 test/it/describe 注册。
 * 仅允许 e2e/*.spec.ts 中 `if (shouldRunFunctionalScheme(...))` 的 then 分支，且不得附带 else。
 */
function findDisallowedConditionalTests(relPath: string, sourceText: string): string[] {
  const scriptKind = relPath.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const sf = ts.createSourceFile(relPath, sourceText, ts.ScriptTarget.ESNext, true, scriptKind);
  const violations: string[] = [];

  function record(node: ts.Node, reason: string): void {
    const { line } = sf.getLineAndCharacterOfPosition(node.getStart(sf));
    violations.push(`${relPath}:${line + 1}: ${reason}`);
  }

  function visit(node: ts.Node, blockedBy: string | null): void {
    if (ts.isCallExpression(node)) {
      const kind = isTestRegistrationCall(node);
      if (kind !== null) {
        if (blockedBy !== null) {
          record(node, `禁止在非白名单条件（${blockedBy}）内注册测试`);
        }
        if (kind === "case") {
          // 测试回调体内的运行时 if 属于断言逻辑，不再下钻。
          return;
        }
      }
    }

    if (ts.isIfStatement(node)) {
      visit(node.expression, blockedBy);
      const allowedThen = isWhitelistedFunctionalSchemeGuard(relPath, node.expression);
      visit(node.thenStatement, allowedThen ? blockedBy : (blockedBy ?? "if"));
      if (node.elseStatement) {
        visit(node.elseStatement, blockedBy ?? "else");
      }
      return;
    }

    if (ts.isConditionalExpression(node)) {
      visit(node.condition, blockedBy);
      visit(node.whenTrue, blockedBy ?? "三元条件");
      visit(node.whenFalse, blockedBy ?? "三元条件");
      return;
    }

    if (
      ts.isBinaryExpression(node) &&
      (node.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken ||
        node.operatorToken.kind === ts.SyntaxKind.BarBarToken ||
        node.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken)
    ) {
      visit(node.left, blockedBy);
      visit(node.right, blockedBy ?? `短路条件 ${node.operatorToken.getText(sf)}`);
      return;
    }

    if (ts.isSwitchStatement(node)) {
      visit(node.expression, blockedBy);
      visit(node.caseBlock, blockedBy ?? "switch");
      return;
    }

    ts.forEachChild(node, (child) => visit(child, blockedBy));
  }

  visit(sf, null);
  return violations;
}

function collectTestFiles(dir: string, predicate: (relPath: string) => boolean, out: string[]): void {
  if (!fs.existsSync(dir)) return;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const abs = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      collectTestFiles(abs, predicate, out);
      continue;
    }
    const rel = path.relative(REPO_ROOT, abs).replace(/\\/g, "/");
    if (predicate(rel)) {
      out.push(rel);
    }
  }
}

describe("e2e/screenshot.ts 配色分流与截图开关契约", () => {
  const savedEnv: Record<string, string | undefined> = {};

  beforeEach(() => {
    savedEnv.E2E_SCREENSHOTS = process.env.E2E_SCREENSHOTS;
    savedEnv.E2E_ALL_SCHEMES = process.env.E2E_ALL_SCHEMES;
    delete process.env.E2E_SCREENSHOTS;
    delete process.env.E2E_ALL_SCHEMES;
  });

  afterEach(() => {
    if (savedEnv.E2E_SCREENSHOTS === undefined) {
      delete process.env.E2E_SCREENSHOTS;
    } else {
      process.env.E2E_SCREENSHOTS = savedEnv.E2E_SCREENSHOTS;
    }
    if (savedEnv.E2E_ALL_SCHEMES === undefined) {
      delete process.env.E2E_ALL_SCHEMES;
    } else {
      process.env.E2E_ALL_SCHEMES = savedEnv.E2E_ALL_SCHEMES;
    }
  });

  it("DUAL_SCHEMES 固定覆盖亮/暗双模式", () => {
    expect(DUAL_SCHEMES).toEqual(["light", "dark"]);
  });

  it("shouldRunFunctionalScheme 默认只放行 light，严格匹配 === \"1\" 后恢复 dark", () => {
    expect(shouldRunFunctionalScheme("light")).toBe(true);
    expect(shouldRunFunctionalScheme("dark")).toBe(false);

    // 误传入空串、0 或布尔字符串 "true"（例如 CI 表达式缺括号时）都不得误触发暗色全量
    for (const invalid of ["", "0", "true", "yes"]) {
      process.env.E2E_SCREENSHOTS = invalid;
      process.env.E2E_ALL_SCHEMES = invalid;
      expect(shouldRunFunctionalScheme("light")).toBe(true);
      expect(shouldRunFunctionalScheme("dark")).toBe(false);
    }

    delete process.env.E2E_ALL_SCHEMES;
    process.env.E2E_SCREENSHOTS = "1";
    expect(shouldRunFunctionalScheme("light")).toBe(true);
    expect(shouldRunFunctionalScheme("dark")).toBe(true);

    delete process.env.E2E_SCREENSHOTS;
    process.env.E2E_ALL_SCHEMES = "1";
    expect(shouldRunFunctionalScheme("light")).toBe(true);
    expect(shouldRunFunctionalScheme("dark")).toBe(true);

    process.env.E2E_SCREENSHOTS = "1";
    process.env.E2E_ALL_SCHEMES = "1";
    expect(shouldRunFunctionalScheme("dark")).toBe(true);
  });

  it("saveAcceptanceScreenshot 仅在 E2E_SCREENSHOTS === \"1\" 时落盘截图", async () => {
    const screenshot = vi.fn().mockResolvedValue(Buffer.alloc(0));
    const outputPath = vi.fn((fileName: string) => `/tmp/out/${fileName}`);
    const page = { screenshot } as unknown as Page;
    const testInfo = { outputPath } as unknown as TestInfo;

    for (const value of [undefined, "", "0", "true"]) {
      if (value === undefined) {
        delete process.env.E2E_SCREENSHOTS;
      } else {
        process.env.E2E_SCREENSHOTS = value;
      }
      await saveAcceptanceScreenshot(page, testInfo, "demo.png", { fullPage: true });
    }
    expect(screenshot).not.toHaveBeenCalled();
    expect(outputPath).not.toHaveBeenCalled();

    process.env.E2E_SCREENSHOTS = "1";
    await saveAcceptanceScreenshot(page, testInfo, "demo.png", { fullPage: true });
    expect(outputPath).toHaveBeenCalledWith("demo.png");
    expect(screenshot).toHaveBeenCalledWith({ fullPage: true, path: "/tmp/out/demo.png" });
  });
});

describe("Playwright E2E 注册清单不变量（日常单模式 vs 全量双模式恢复）", () => {
  it(
    "默认保留全部 light 与视觉 dark 用例，E2E_ALL_SCHEMES=1 与 E2E_SCREENSHOTS=1 均恢复 1:1 全双模式",
    async () => {
      const [defaultMode, allSchemes, screenshots] = await Promise.all([
        listPlaywrightTests({}),
        listPlaywrightTests({ E2E_ALL_SCHEMES: "1" }),
        listPlaywrightTests({ E2E_SCREENSHOTS: "1" }),
      ]);

      expect(defaultMode.errors).toEqual([]);
      expect(allSchemes.errors).toEqual([]);
      expect(screenshots.errors).toEqual([]);

      // playwright.config.ts 的 testMatch 必须排除同目录 Vitest 单测文件
      expect(allSchemes.tests.some((t) => t.file.includes("screenshot.test.ts"))).toBe(false);

      // E2E_ALL_SCHEMES=1 与 E2E_SCREENSHOTS=1 必须注册完全一致的全量清单
      const allFullKeys = allSchemes.tests.map((t) => t.fullKey);
      const shotFullKeys = screenshots.tests.map((t) => t.fullKey);
      expect(allFullKeys).toEqual(shotFullKeys);
      expect(allSchemes.tests.length).toBeGreaterThan(0);

      // 全量模式下，每一条（light）用例都必须有严格 1:1 对应的（dark）孪生用例
      const allLightKeys = allSchemes.tests
        .filter((t) => t.scheme === "light")
        .map((t) => t.normalizedKey)
        .sort();
      const allDarkKeys = allSchemes.tests
        .filter((t) => t.scheme === "dark")
        .map((t) => t.normalizedKey)
        .sort();
      const allNeutralKeys = allSchemes.tests
        .filter((t) => t.scheme === "neutral")
        .map((t) => t.normalizedKey)
        .sort();
      expect(allLightKeys.length).toBeGreaterThan(0);
      expect(allDarkKeys).toEqual(allLightKeys);

      // 日常默认模式不得丢弃任何 light 用例或无主题用例
      const defaultLightKeys = defaultMode.tests
        .filter((t) => t.scheme === "light")
        .map((t) => t.normalizedKey)
        .sort();
      const defaultDarkKeys = defaultMode.tests
        .filter((t) => t.scheme === "dark")
        .map((t) => t.normalizedKey)
        .sort();
      const defaultNeutralKeys = defaultMode.tests
        .filter((t) => t.scheme === "neutral")
        .map((t) => t.normalizedKey)
        .sort();
      expect(defaultLightKeys).toEqual(allLightKeys);
      expect(defaultNeutralKeys).toEqual(allNeutralKeys);

      // 日常默认模式应把纯功能 dark 用例收敛到定时/手动全量，仅缩减 dark 分流差额并保留全部视觉 dark 用例
      expect(defaultDarkKeys.length).toBeGreaterThan(0);
      expect(defaultDarkKeys.length).toBeLessThan(allDarkKeys.length);
      expect(allSchemes.tests.length - defaultMode.tests.length).toBe(
        allDarkKeys.length - defaultDarkKeys.length,
      );

      const requiredVisualDarkAnchors: ReadonlyArray<{ file: string; titlePart: string }> = [
        { file: "approval-workspace.spec.ts", titlePart: "流内审批卡：普通/高风险形态" },
        { file: "chat-scroll.spec.ts", titlePart: "T-044 滚动中的正文不从输入舱下方底缝露出半截字" },
        { file: "markdown-message.spec.ts", titlePart: "标题、表格、任务列表、代码块与链接" },
        { file: "settings-providers-policy.spec.ts", titlePart: "同协议多配置管理" },
        { file: "settings-providers-policy.spec.ts", titlePart: "T-060 服务商预设新建自动同步" },
        { file: "step-timeline.spec.ts", titlePart: "历史步骤：完成态胶囊" },
        { file: "step-timeline.spec.ts", titlePart: "内置工具：file_edit 灰阶差异" },
        { file: "step-timeline.spec.ts", titlePart: "T-040 三档视口" },
        { file: "step-timeline.spec.ts", titlePart: "T-052 双模式展示" },
      ];
      for (const anchor of requiredVisualDarkAnchors) {
        const present = defaultMode.tests.some(
          (t) => t.scheme === "dark" && t.file === anchor.file && t.title.includes(anchor.titlePart),
        );
        expect(present, `默认模式缺少 dark 视觉锚点：${anchor.file} / ${anchor.titlePart}`).toBe(true);
      }
    },
    30_000,
  );
});

describe("测试注册 AST 守卫：禁止非白名单条件跳过用例", () => {
  it("合成样例：拦截任意非白名单条件包裹 test/it/describe，放行白名单与用例体内常规 if", () => {
    const disallowedSamples: ReadonlyArray<[string, string]> = [
      ["e2e/bad.spec.ts", 'if (false) { test("x", () => {}); }'],
      ["e2e/bad.spec.ts", 'if (process.env.CI) { test.describe("x", () => {}); }'],
      ["e2e/bad.spec.ts", 'if (!shouldRunFunctionalScheme(scheme)) { test("x", () => {}); }'],
      ["e2e/bad.spec.ts", 'if (shouldRunFunctionalScheme(scheme) && ok) { test("x", () => {}); }'],
      [
        "e2e/bad.spec.ts",
        'if (shouldRunFunctionalScheme(scheme)) { test("a", () => {}); } else { test("b", () => {}); }',
      ],
      ["e2e/bad.spec.ts", 'flag && test("x", () => {});'],
      ["e2e/bad.spec.ts", 'flag ? test("x", () => {}) : undefined;'],
      ["src/a.test.ts", 'if (shouldRunFunctionalScheme("light")) { it("x", () => {}); }'],
      ["src/a.test.ts", 'if (cond) { describe("x", () => { it("y", () => {}); }); }'],
    ];
    for (const [file, code] of disallowedSamples) {
      expect(findDisallowedConditionalTests(file, code).length, `${file}: ${code}`).toBeGreaterThan(0);
    }

    const allowedSamples: ReadonlyArray<[string, string]> = [
      [
        "e2e/good.spec.ts",
        'for (const scheme of DUAL_SCHEMES) { test.describe("d", () => { if (shouldRunFunctionalScheme(scheme)) { test("x", () => {}); } }); }',
      ],
      [
        "src/good.test.ts",
        'describe("d", () => { it("ok", () => { if (flag) { expect(/a/.test("a")).toBe(true); } }); });',
      ],
    ];
    for (const [file, code] of allowedSamples) {
      expect(findDisallowedConditionalTests(file, code), `${file}: ${code}`).toEqual([]);
    }
  });

  it("仓库全部测试与 E2E 文件均无非白名单条件注册", () => {
    const e2eFiles: string[] = [];
    const srcFiles: string[] = [];
    const piFiles: string[] = [];
    collectTestFiles(path.join(REPO_ROOT, "e2e"), (rel) => rel.endsWith(".spec.ts"), e2eFiles);
    collectTestFiles(
      path.join(REPO_ROOT, "src"),
      (rel) => /\.test\.tsx?$/.test(rel),
      srcFiles,
    );
    collectTestFiles(
      path.join(REPO_ROOT, ".pi"),
      (rel) => rel.endsWith(".test.ts"),
      piFiles,
    );

    expect(e2eFiles.length).toBeGreaterThan(0);
    expect(srcFiles.length).toBeGreaterThan(0);
    expect(piFiles.length).toBeGreaterThan(0);

    const files = [...e2eFiles, ...srcFiles, ...piFiles];
    const violations: string[] = [];
    for (const rel of files.sort()) {
      const text = fs.readFileSync(path.join(REPO_ROOT, rel), "utf-8");
      violations.push(...findDisallowedConditionalTests(rel, text));
    }
    expect(violations).toEqual([]);
  });
});
