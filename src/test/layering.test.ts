// @vitest-environment node
// 分层规则与 G-02 静态循环依赖的结构测试：核验真实 eslint.config.js 分层启用与正反冒烟，并全仓静态扫描零环。
import { ESLint } from "eslint";
import ts from "typescript";
import { beforeAll, describe, expect, it } from "vitest";

import { readProductionSrcFiles, resolveLocalModule } from "./src-fs";

const LAYER_RULE = "boundaries/dependencies";
const UNKNOWN_FILE_RULE = "boundaries/no-unknown-files";

let eslint: ESLint;

beforeAll(() => {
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

describe("前端分层：ESLint 配置启用与核心正反冒烟", () => {
  it("负向冒烟：拦截跨 feature、反向依赖、非 services 调 IPC、types-ipc 引用 UI、未知目录及禁用 event/dragDrop", async () => {
    await expectSingleViolation(
      "src/features/app-info/Sample.ts",
      'import { TitleBar } from "@/features/window-chrome/TitleBar";\nexport const C = TitleBar;\n',
      "features 之间不能互相依赖",
    );
    await expectSingleViolation(
      "src/features/app-info/Sample.ts",
      'import { App } from "@/app/App";\nexport const C = App;\n',
      "features 不能依赖 app",
    );
    await expectSingleViolation(
      "src/shared/sample.ts",
      'import { invoke } from "@tauri-apps/api/core";\nexport const f = invoke;\n',
      "只有 services 能调用 Tauri IPC",
    );
    await expectSingleViolation(
      "src/types/ipc-sample.ts",
      'import type { TimelineStep } from "@/types/ui-chat";\nexport type S = TimelineStep;\n',
      "ipc-*.ts",
    );
    for (const source of [
      "~icons/lucide/terminal",
      "/~icons/lucide/terminal",
      "virtual:icons/lucide/terminal",
      "virtual/icons/lucide/terminal",
      "lucide-react/icons/terminal",
    ]) {
      const ipcIcon = await lint(
        "src/types/ipc-sample.ts",
        `import Terminal from "${source}";\nexport const I = Terminal;\n`,
      );
      expect(
        ipcIcon.some((m) => m.ruleId === "no-restricted-imports" && m.message.includes("types-ipc")),
        `src/types/ipc-sample.ts: ${source}`,
      ).toBe(true);
    }

    for (const snippet of [
      'export const load = () => import("~icons/lucide/terminal");\n',
      'export const load = () => import("/~icons/lucide/terminal");\n',
      "export const load = () => import(`~icons/lucide/terminal`);\n",
      "export const load = () => import(`/~icons/lucide/terminal`);\n",
    ]) {
      const ipcDynamic = await lint("src/types/ipc-sample.ts", snippet);
      expect(
        ipcDynamic.some((m) => m.ruleId === "no-restricted-syntax" && m.message.includes("types-ipc")),
        `src/types/ipc-sample.ts: ${snippet}`,
      ).toBe(true);
    }

    const ipcDynamicEvent = await lint(
      "src/types/ipc-sample.ts",
      'export const load = () => import("@tauri-apps/api/event");\n',
    );
    expect(ipcDynamicEvent.some((m) => m.ruleId === "no-restricted-syntax")).toBe(true);
    await expectSingleViolation(
      "src/app/hooks/sample.ts",
      'import { listSessions } from "@/services/chat";\nexport const f = listSessions;\n',
      "src/features/<domain>/state/",
    );
    await expectSingleViolation(
      "src/main.tsx",
      'import { fetchAppInfo } from "@/services/app-info";\nexport const f = fetchAppInfo;\n',
      "src/main.tsx 只负责挂载 src/app",
    );

    const staticEvent = await lint(
      "src/services/sample.ts",
      'import { listen } from "@tauri-apps/api/event";\nexport const f = listen;\n',
    );
    expect(staticEvent.some((m) => m.ruleId === "no-restricted-imports")).toBe(true);

    const dynamicEvent = await lint(
      "src/services/sample.ts",
      'export const load = () => import("@tauri-apps/api/event");\n',
    );
    expect(dynamicEvent.some((m) => m.ruleId === "no-restricted-syntax")).toBe(true);

    const featureDragDrop = await lint(
      "src/features/chat/sample.ts",
      'export const watch = (w: { onDragDropEvent: (cb: () => void) => void }) => w.onDragDropEvent(() => undefined);\n',
    );
    expect(featureDragDrop.some((m) => m.ruleId === "no-restricted-syntax")).toBe(true);

    const unknownMsgs = await lint("src/utils/sample.ts", "export const x = 1;\n");
    expect(unknownMsgs.filter((m) => m.ruleId === UNKNOWN_FILE_RULE)).toHaveLength(1);
    expect(await eslint.isPathIgnored(".claude/worktrees/demo/src/app/App.tsx")).toBe(true);
    expect(await eslint.isPathIgnored(".harness/worktrees/demo/src/app/App.tsx")).toBe(true);
  });

  it("正向冒烟：合法跨层引用与 App.tsx 懒加载 dev-only 不被误伤", async () => {
    expect(
      await layerErrors(
        "src/app/App.tsx",
        [
          'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";',
          'import { isTauriDesktop } from "@/services/window";',
          'export const load = () => import("@/dev/design-specimen/DesignSpecimen");',
          "export const parts = [AppInfoPanel, isTauriDesktop];",
          "",
        ].join("\n"),
      ),
    ).toEqual([]);

    expect(
      await layerErrors(
        "src/services/sample.ts",
        'import { invoke } from "@tauri-apps/api/core";\nimport type { SessionSummaryDto } from "@/types/ipc-chat";\nexport const f = invoke;\nexport type S = SessionSummaryDto;\n',
      ),
    ).toEqual([]);

    expect(
      await lint(
        "src/services/sample.ts",
        'import { getCurrentWebview } from "@tauri-apps/api/webview";\nexport const watch = () => getCurrentWebview().onDragDropEvent(() => undefined);\n',
      ),
    ).toEqual([]);
  });
});

// ---- G-02：前端静态运行时模块零循环依赖 ----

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
      if (!allNamedTypeOnly) specifiers.push(node.moduleSpecifier.text);
      return;
    }

    if (ts.isExportDeclaration(node) && node.moduleSpecifier && ts.isStringLiteral(node.moduleSpecifier)) {
      if (node.isTypeOnly) return;
      const allNamedTypeOnly =
        node.exportClause !== undefined &&
        ts.isNamedExports(node.exportClause) &&
        node.exportClause.elements.length > 0 &&
        node.exportClause.elements.every((el) => el.isTypeOnly);
      if (!allNamedTypeOnly) specifiers.push(node.moduleSpecifier.text);
    }
  });

  return specifiers;
}

function findRuntimeImportCycles(files: ReadonlyMap<string, string>): string[] {
  const knownFiles = new Set(files.keys());
  const adj = new Map<string, string[]>();
  for (const [file, content] of files) {
    const targets = new Set<string>();
    for (const spec of collectRuntimeSpecifiers(file, content)) {
      const resolved = resolveLocalModule(file, spec, knownFiles);
      if (resolved !== null) targets.add(resolved);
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
          const cycle = stack.slice(start);
          let minIdx = 0;
          for (let i = 1; i < cycle.length; i += 1) {
            if ((cycle[i] ?? "") < (cycle[minIdx] ?? "")) minIdx = i;
          }
          const rotated = [...cycle.slice(minIdx), ...cycle.slice(0, minIdx)];
          cycles.add([...rotated, rotated[0]].join(" -> "));
        }
      } else if (nextState === 0) {
        dfs(next);
      }
    }
    stack.pop();
    state.set(node, 2);
  }

  for (const file of [...knownFiles].sort()) {
    if ((state.get(file) ?? 0) === 0) dfs(file);
  }
  return [...cycles].sort();
}

function collectDynamicSpecifiers(filePath: string, source: string): string[] {
  const scriptKind = filePath.endsWith(".tsx") || filePath.endsWith(".jsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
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
      if (resolved?.startsWith("src/dev/")) violations.push(`static:${file} -> ${resolved}`);
    }
    if (file !== "src/app/App.tsx") {
      for (const spec of collectDynamicSpecifiers(file, content)) {
        const resolved = resolveLocalModule(file, spec, knownFiles);
        if (resolved?.startsWith("src/dev/")) violations.push(`dynamic:${file} -> ${resolved}`);
      }
    }
  }
  return violations;
}

describe("前端静态运行时循环依赖守卫（G-02）", () => {
  it("正反冒烟：检出直接互引环与非法 src/dev 导入，放行纯 type 导入", () => {
    expect(
      findRuntimeImportCycles(
        new Map([
          ["src/a.ts", 'import { b } from "./b";\nexport const a = () => b;\n'],
          ["src/b.ts", 'import { a } from "./a";\nexport const b = () => a;\n'],
        ]),
      ),
    ).toEqual(["src/a.ts -> src/b.ts -> src/a.ts"]);

    expect(
      findRuntimeImportCycles(
        new Map([
          ["src/a.ts", 'import { b } from "./b";\nexport interface A { v: number }\nexport const run = () => b;\n'],
          ["src/b.ts", 'import type { A } from "./a";\nexport const b = (x: A) => x;\n'],
        ]),
      ),
    ).toEqual([]);

    expect(
      findIllegalDevImports(
        new Map([
          ["src/dev/design-specimen/Scales.tsx", "export const Scales = () => null;\n"],
          ["src/app/App.tsx", 'export const load = () => import("@/dev/design-specimen/Scales");\n'],
          ["src/features/chat/Bad.ts", 'import { Scales } from "@/dev/design-specimen/Scales";\nexport const S = Scales;\n'],
        ]),
      ),
    ).toEqual(["static:src/features/chat/Bad.ts -> src/dev/design-specimen/Scales.tsx"]);
  });

  it("真仓断言：src/ 全部生产模块零静态运行时循环依赖，且除 App.tsx 动态懒加载外零静态/动态导入 src/dev/", () => {
    const files = readProductionSrcFiles();
    expect(files.size).toBeGreaterThan(20);
    expect(findRuntimeImportCycles(files)).toEqual([]);
    expect(findIllegalDevImports(files)).toEqual([]);
  });
});
