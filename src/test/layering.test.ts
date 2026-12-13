// @vitest-environment node
// 分层规则与 G-02 静态循环依赖的结构测试：用真实 eslint.config.js 校验代表性分层边界，并全仓静态扫描零环。
import { ESLint } from "eslint";
import ts from "typescript";
import { beforeAll, describe, expect, it } from "vitest";

import { readProductionSrcFiles, resolveLocalModule } from "./src-fs";

const LAYER_RULE = "boundaries/dependencies";
const UNKNOWN_FILE_RULE = "boundaries/no-unknown-files";

let eslint: ESLint;

beforeAll(() => {
  // cwd 由 vitest 设为仓库根目录，eslint.config.js 和 tsconfig.json 都从这里解析。
  eslint = new ESLint();
});

async function lint(filePath: string, code: string) {
  const [result] = await eslint.lintText(code, { filePath });
  if (!result) throw new Error(`ESLint 没有返回 ${filePath} 的结果`);
  return result.messages;
}

async function layerErrors(filePath: string, code: string) {
  const messages = await lint(filePath, code);
  return messages.filter((m) => m.ruleId === LAYER_RULE).map((m) => m.message);
}

async function expectSingleViolation(filePath: string, code: string, hint: string) {
  const errors = await layerErrors(filePath, code);
  expect(errors, `${filePath}: ${code}`).toHaveLength(1);
  expect(errors[0], `${filePath}: ${code}`).toContain(hint);
}

describe("前端分层：核心边界规则代表性冒烟", () => {
  it("核心单向依赖违规（跨 feature / 反向依赖 / 非 App 访问 dev）均被拦截", async () => {
    await expectSingleViolation(
      "src/features/app-info/Sample.ts",
      'export { TitleBar } from "@/features/window-chrome/TitleBar";\n',
      "features 之间不能互相依赖",
    );
    await expectSingleViolation(
      "src/features/app-info/Sample.ts",
      'import { TitleBar } from "../window-chrome/TitleBar";\nexport const C = TitleBar;\n',
      "features 之间不能互相依赖",
    );
    await expectSingleViolation(
      "src/features/app-info/Sample.ts",
      'import { App } from "@/app/App";\nexport const C = App;\n',
      "features 不能依赖 app",
    );
    await expectSingleViolation(
      "src/services/sample.ts",
      'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";\nexport const C = AppInfoPanel;\n',
      "services 不能依赖 shared、features、app 或 dev-only",
    );
    await expectSingleViolation(
      "src/lib/sample.ts",
      'import { fetchAppInfo } from "@/services/app-info";\nexport const f = fetchAppInfo;\n',
      "lib 只放纯通用工具与无头 UI 原语",
    );
    await expectSingleViolation(
      "src/shared/sample.ts",
      'import { invoke } from "@tauri-apps/api/core";\nexport const f = invoke;\n',
      "只有 services 能调用 Tauri IPC",
    );
    await expectSingleViolation(
      "src/app/hooks/sample.ts",
      'export const load = () => import("@/dev/design-specimen/DesignSpecimen");\n',
      "非 App.tsx 的 src/app/* 不能依赖 dev-only",
    );
    await expectSingleViolation(
      "src/types/sample.ts",
      'import { cn } from "@/lib/cn";\nexport const c = cn;\n',
      "types 是最底层",
    );
  });

  it("Tauri IPC 收口、ADR-0030 event/drag-drop 禁令与非 .ts 扩展名同受约束", async () => {
    await expectSingleViolation(
      "src/features/chat/Sample.ts",
      'export const load = () => import("@tauri-apps/api/core");\n',
      "只有 services 能调用 Tauri IPC",
    );
    await expectSingleViolation(
      "src/app/Sample.ts",
      'import { listen } from "@tauri-apps/api/event";\nexport const f = listen;\n',
      "只有 services 能调用 Tauri IPC",
    );

    const staticEvent = await lint(
      "src/services/sample.ts",
      'import { listen } from "@tauri-apps/api/event";\nexport const f = listen;\n',
    );
    expect(staticEvent.some((m) => m.ruleId === "no-restricted-imports")).toBe(true);

    const memberDrop = await lint(
      "src/services/sample.ts",
      "export function bind(win: { onDragDropEvent: () => void }) { return win.onDragDropEvent(); }\n",
    );
    expect(memberDrop.some((m) => m.ruleId === "no-restricted-syntax")).toBe(true);

    const cjsErrors = await layerErrors(
      "src/features/app-info/sample.cjs",
      [
        'const { TitleBar } = require("@/features/window-chrome/TitleBar");',
        'const { invoke } = require("@tauri-apps/api/core");',
        "module.exports = [TitleBar, invoke];",
        "",
      ].join("\n"),
    );
    expect(cjsErrors).toHaveLength(2);
    expect(cjsErrors[0]).toContain("features 之间不能互相依赖");
    expect(cjsErrors[1]).toContain("只有 services 能调用 Tauri IPC");
  });

  it("D-002 入口约束、未入层文件拦截与 H-054 worktree 防护", async () => {
    const entryErrors = await layerErrors(
      "src/main.tsx",
      [
        'import { fetchAppInfo } from "@/services/app-info";',
        'import { createTauriMockCore } from "@/test/tauri-mock-core";',
        "export const parts = [fetchAppInfo, createTauriMockCore];",
        "",
      ].join("\n"),
    );
    expect(entryErrors).toHaveLength(2);
    expect(entryErrors[0]).toContain("src/main.tsx 只负责挂载 src/app");
    expect(entryErrors[1]).toContain("src/main.tsx 只负责挂载 src/app，不能 import test-support");

    await expectSingleViolation(
      "src/app/Sample.ts",
      'import "@/main";\nexport const ok = 1;\n',
      "app 不能依赖入口文件 src/main.tsx",
    );

    const unknownMsgs = await lint("src/utils/sample.ts", "export const x = 1;\n");
    expect(unknownMsgs.filter((m) => m.ruleId === UNKNOWN_FILE_RULE)).toHaveLength(1);

    expect(await eslint.isPathIgnored(".claude/worktrees/demo/src/app/App.tsx")).toBe(true);
    const cfg = (await eslint.calculateConfigForFile("src/app/App.tsx")) as {
      languageOptions?: { parserOptions?: { tsconfigRootDir?: string } };
    };
    expect(cfg.languageOptions?.parserOptions?.tsconfigRootDir).toBeTruthy();
  });

  it("G-03 类型子层隔离与 ADR-0029 app 业务 services 收口", async () => {
    await expectSingleViolation(
      "src/types/ipc-sample.ts",
      'import type { TimelineStep } from "@/types/ui-chat";\nexport type S = TimelineStep;\n',
      "ipc-*.ts",
    );
    await expectSingleViolation(
      "src/types/ipc-sample.ts",
      'import type { ReactNode } from "react";\nexport type N = ReactNode;\n',
      "UI 框架包",
    );
    await expectSingleViolation(
      "src/services/sample.ts",
      'import type { WorkbenchView } from "@/types/ui-navigation";\nexport type V = WorkbenchView;\n',
      "只能依赖纯 IPC 类型",
    );
    await expectSingleViolation(
      "src/lib/sample.ts",
      'import type { ChatMessage } from "@/types/ui-chat";\nexport type M = ChatMessage;\n',
      "src/types/ui-*.ts",
    );
    await expectSingleViolation(
      "src/app/hooks/sample.ts",
      'import { listSessions } from "@/services/chat";\nexport const f = listSessions;\n',
      "src/features/<domain>/state/",
    );
    await expectSingleViolation(
      "src/features/chat/state/sample.ts",
      'import { useRuntimeSettings } from "@/features/settings/state/use-runtime-settings";\nexport const h = useRuntimeSettings;\n',
      "features 之间不能互相依赖",
    );
    await expectSingleViolation(
      "src/lib/sample.ts",
      'import { isTauriDesktop } from "@/services/window";\nexport const f = isTauriDesktop;\n',
      "lib 只放纯通用工具与无头 UI 原语",
    );
  });

  it("合法依赖与合法同域/跨层组装不被误伤", async () => {
    expect(
      await layerErrors(
        "src/shared/sample.ts",
        [
          'import { cn } from "@/lib/cn";',
          'import { ProviderIcon } from "@/shared/provider-icon";',
          'import type { ProviderPresetId } from "@/types/ipc-provider";',
          'import type { TimelineStep } from "@/types/ui-chat";',
          "export const parts = [cn, ProviderIcon];",
          "export type T = [ProviderPresetId, TimelineStep];",
          "",
        ].join("\n"),
      ),
    ).toEqual([]);

    expect(
      await layerErrors(
        "src/app/App.tsx",
        [
          'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";',
          'import { TitleBar } from "@/features/window-chrome/TitleBar";',
          'import { isTauriDesktop } from "@/services/window";',
          'export const load = () => import("@/dev/design-specimen/DesignSpecimen");',
          "export const parts = [AppInfoPanel, TitleBar, isTauriDesktop];",
          "",
        ].join("\n"),
      ),
    ).toEqual([]);

    expect(
      await layerErrors(
        "src/features/chat/state/sample.ts",
        [
          'import { validateCompactFocus } from "@/features/chat/compaction/compaction-helpers";',
          'import { firstNonEmptyLine } from "@/lib/format";',
          'import { listSessions } from "@/services/chat";',
          'import { detectFallbackPlatform } from "@/shared/platform";',
          'import type { SessionSummaryDto } from "@/types/ipc-chat";',
          "export const parts = [validateCompactFocus, firstNonEmptyLine, listSessions, detectFallbackPlatform];",
          "export type S = SessionSummaryDto;",
          "",
        ].join("\n"),
      ),
    ).toEqual([]);

    expect(
      await layerErrors(
        "src/features/chat/timeline/Sample.ts",
        'import { ApprovalCard } from "../approval/ApprovalCard";\nexport const C = ApprovalCard;\n',
      ),
    ).toEqual([]);

    expect(
      await layerErrors(
        "src/services/sample.ts",
        'import { invoke } from "@tauri-apps/api/core";\nimport type { SessionSummaryDto } from "@/types/ipc-chat";\nexport const f = invoke;\nexport type S = SessionSummaryDto;\n',
      ),
    ).toEqual([]);
  });
});

// ---- G-02：前端静态运行时模块零循环依赖（ADR-0020 / mechanical-guards.md）----

function collectRuntimeSpecifiers(filePath: string, sourceText: string): string[] {
  const sf = ts.createSourceFile(filePath, sourceText, ts.ScriptTarget.Latest, true);
  const specifiers: string[] = [];

  sf.forEachChild((node) => {
    if (ts.isImportDeclaration(node) && ts.isStringLiteral(node.moduleSpecifier)) {
      const clause = node.importClause;
      if (!clause) {
        specifiers.push(node.moduleSpecifier.text);
        return;
      }
      if (clause.isTypeOnly) return;
      const allNamedTypeOnly =
        !clause.name &&
        clause.namedBindings !== undefined &&
        ts.isNamedImports(clause.namedBindings) &&
        clause.namedBindings.elements.length > 0 &&
        clause.namedBindings.elements.every((el) => el.isTypeOnly);
      if (!allNamedTypeOnly) {
        specifiers.push(node.moduleSpecifier.text);
      }
      return;
    }

    if (
      ts.isExportDeclaration(node) &&
      node.moduleSpecifier &&
      ts.isStringLiteral(node.moduleSpecifier)
    ) {
      if (node.isTypeOnly) return;
      const allNamedTypeOnly =
        node.exportClause !== undefined &&
        ts.isNamedExports(node.exportClause) &&
        node.exportClause.elements.length > 0 &&
        node.exportClause.elements.every((el) => el.isTypeOnly);
      if (!allNamedTypeOnly) {
        specifiers.push(node.moduleSpecifier.text);
      }
      return;
    }

    if (
      ts.isImportEqualsDeclaration(node) &&
      !node.isTypeOnly &&
      ts.isExternalModuleReference(node.moduleReference) &&
      ts.isStringLiteral(node.moduleReference.expression)
    ) {
      specifiers.push(node.moduleReference.expression.text);
    }
  });

  return specifiers;
}

function canonicalizeCycle(nodes: readonly string[]): string {
  let minIdx = 0;
  for (let i = 1; i < nodes.length; i += 1) {
    const cur = nodes[i];
    const best = nodes[minIdx];
    if (cur !== undefined && best !== undefined && cur < best) {
      minIdx = i;
    }
  }
  const rotated = [...nodes.slice(minIdx), ...nodes.slice(0, minIdx)];
  return [...rotated, rotated[0]].join(" -> ");
}

function findRuntimeImportCycles(files: ReadonlyMap<string, string>): string[] {
  const knownFiles = new Set(files.keys());
  const adj = new Map<string, string[]>();
  for (const [file, content] of files) {
    const targets = new Set<string>();
    for (const spec of collectRuntimeSpecifiers(file, content)) {
      const resolved = resolveLocalModule(file, spec, knownFiles);
      if (resolved !== null) {
        targets.add(resolved);
      }
    }
    adj.set(file, [...targets].sort());
  }

  const state = new Map<string, 0 | 1 | 2>();
  const stack: string[] = [];
  const cycles = new Set<string>();

  function dfs(node: string): void {
    state.set(node, 1);
    stack.push(node);
    for (const next of adj.get(node) ?? []) {
      const nextState = state.get(next) ?? 0;
      if (nextState === 1) {
        const start = stack.indexOf(next);
        if (start >= 0) {
          cycles.add(canonicalizeCycle(stack.slice(start)));
        }
      } else if (nextState === 0) {
        dfs(next);
      }
    }
    stack.pop();
    state.set(node, 2);
  }

  for (const file of [...knownFiles].sort()) {
    if ((state.get(file) ?? 0) === 0) {
      dfs(file);
    }
  }
  return [...cycles].sort();
}

function collectDynamicSpecifiers(filePath: string, source: string): string[] {
  const scriptKind =
    filePath.endsWith(".tsx") || filePath.endsWith(".jsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const sf = ts.createSourceFile(filePath, source, ts.ScriptTarget.Latest, false, scriptKind);
  const specifiers: string[] = [];
  const visit = (node: ts.Node): void => {
    if (
      ts.isCallExpression(node) &&
      node.expression.kind === ts.SyntaxKind.ImportKeyword &&
      node.arguments[0] &&
      ts.isStringLiteral(node.arguments[0])
    ) {
      specifiers.push(node.arguments[0].text);
    }
    ts.forEachChild(node, visit);
  };
  visit(sf);
  return specifiers;
}

function findIllegalDevImports(files: ReadonlyMap<string, string>): string[] {
  const knownFiles = new Set(files.keys());
  const violations: string[] = [];
  for (const [file, content] of [...files.entries()].sort(([a], [b]) => a.localeCompare(b))) {
    if (file.startsWith("src/dev/")) continue;
    for (const spec of collectRuntimeSpecifiers(file, content)) {
      const resolved = resolveLocalModule(file, spec, knownFiles);
      if (resolved?.startsWith("src/dev/")) {
        violations.push(`static:${file} -> ${resolved}`);
      }
    }
    if (file !== "src/app/App.tsx") {
      for (const spec of collectDynamicSpecifiers(file, content)) {
        const resolved = resolveLocalModule(file, spec, knownFiles);
        if (resolved?.startsWith("src/dev/")) {
          violations.push(`dynamic:${file} -> ${resolved}`);
        }
      }
    }
  }
  return violations;
}

describe("前端静态运行时循环依赖守卫（G-02）", () => {
  it("负向样例：能检出两节点直接互引与三节点含重导出的间接环", () => {
    const directCycle = new Map<string, string>([
      ["src/a.ts", 'import { b } from "./b";\nexport const a = () => b;\n'],
      ["src/b.ts", 'import { a } from "./a";\nexport const b = () => a;\n'],
    ]);
    expect(findRuntimeImportCycles(directCycle)).toEqual(["src/a.ts -> src/b.ts -> src/a.ts"]);

    const threeNodeCycle = new Map<string, string>([
      ["src/a.ts", 'import { b } from "@/b";\nexport const a = b;\n'],
      ["src/b.ts", 'export { c as b } from "./c";\n'],
      ["src/c.ts", 'import { a } from "./a";\nexport const c = a;\n'],
    ]);
    expect(findRuntimeImportCycles(threeNodeCycle)).toEqual([
      "src/a.ts -> src/b.ts -> src/c.ts -> src/a.ts",
    ]);
  });

  it("正向样例：纯 import type / 全 type 具名导入导出与菱形 DAG 不误报", () => {
    const typeOnlyMutual = new Map<string, string>([
      ["src/a.ts", 'import { b } from "./b";\nexport interface A { v: number }\nexport const run = () => b;\n'],
      [
        "src/b.ts",
        'import type { A } from "./a";\nimport { type A as A2 } from "./a";\nexport type { A } from "./a";\nexport { type A as A3 } from "./a";\nexport const b = (x: A | A2) => x;\n',
      ],
    ]);
    expect(findRuntimeImportCycles(typeOnlyMutual)).toEqual([]);

    const diamondDag = new Map<string, string>([
      ["src/top.ts", 'import { left } from "./left";\nimport { right } from "./right";\nexport const top = [left, right];\n'],
      ["src/left.ts", 'import { leaf } from "./leaf";\nexport const left = leaf;\n'],
      ["src/right.ts", 'import { leaf } from "./leaf";\nexport const right = leaf;\n'],
      ["src/leaf.ts", "export const leaf = 1;\n"],
    ]);
    expect(findRuntimeImportCycles(diamondDag)).toEqual([]);
  });

  it("负向样例：能检出任意生产文件静态导入 src/dev/ 及非 App.tsx 动态导入 src/dev/", () => {
    const fake = new Map<string, string>([
      ["src/dev/design-specimen/Scales.tsx", "export const Scales = () => null;\n"],
      ["src/app/App.tsx", 'export const load = () => import("@/dev/design-specimen/Scales");\n'],
      [
        "src/app/hooks/use-bad.ts",
        'export const leak = () => import("@/dev/design-specimen/Scales");\n',
      ],
      [
        "src/features/chat/Bad.ts",
        'import { Scales } from "@/dev/design-specimen/Scales";\nexport const S = Scales;\n',
      ],
    ]);
    expect(findIllegalDevImports(fake)).toEqual([
      "dynamic:src/app/hooks/use-bad.ts -> src/dev/design-specimen/Scales.tsx",
      "static:src/features/chat/Bad.ts -> src/dev/design-specimen/Scales.tsx",
    ]);
  });

  it("真仓断言：src/ 全部生产模块零静态运行时循环依赖，且除 App.tsx 动态懒加载外零静态/动态导入 src/dev/", () => {
    const files = readProductionSrcFiles();
    expect(files.size).toBeGreaterThan(20);
    expect(findRuntimeImportCycles(files)).toEqual([]);
    expect(
      findIllegalDevImports(files),
      "禁止任意生产源码静态导入 src/dev/，且禁止除 src/app/App.tsx 外的生产源码动态导入 src/dev/",
    ).toEqual([]);
  });
});
