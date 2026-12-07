// @vitest-environment node
// 分层规则的结构测试：用真实的 eslint.config.js 去 lint 故意违规的代码片段，
// 断言规则拦得住、报错里带修复方法。只看 `bun run lint` 通过证明不了规则存在，
// 规则被误删或写错时现有代码照样是绿的。
import { ESLint } from "eslint";
import ts from "typescript";
import { beforeAll, describe, expect, it } from "vitest";

const LAYER_RULE = "boundaries/dependencies";
const UNKNOWN_FILE_RULE = "boundaries/no-unknown-files";

let eslint: ESLint;

beforeAll(() => {
  // cwd 由 vitest 设为仓库根目录，eslint.config.js 和 tsconfig.json 都从这里解析。
  eslint = new ESLint();
});

// filePath 只决定被 lint 的文件属于哪一层，文件本身不需要存在；
// 被 import 的目标必须是真实文件，否则解析器认不出它属于哪一层。
async function lint(filePath: string, code: string) {
  const [result] = await eslint.lintText(code, { filePath });
  if (!result) throw new Error(`ESLint 没有返回 ${filePath} 的结果`);
  return result.messages;
}

async function layerErrors(filePath: string, code: string) {
  const messages = await lint(filePath, code);
  return messages.filter((m) => m.ruleId === LAYER_RULE).map((m) => m.message);
}

describe("前端分层：违规必须被拦截并给出修复方法", () => {
  it("features 之间用别名互相 import", async () => {
    const errors = await layerErrors(
      "src/features/app-info/Sample.ts",
      'export { TitleBar } from "@/features/window-chrome/TitleBar";\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("features 之间不能互相依赖，把共享逻辑移到 services 或 lib");
  });

  it("features 之间用相对路径互相 import", async () => {
    const errors = await layerErrors(
      "src/features/app-info/Sample.ts",
      'import { TitleBar } from "../window-chrome/TitleBar";\nexport const C = TitleBar;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("features 之间不能互相依赖");
  });

  it("feature 反向依赖 app", async () => {
    const errors = await layerErrors(
      "src/features/app-info/Sample.ts",
      'import { App } from "@/app/App";\nexport const C = App;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("features 不能依赖 app");
  });

  it("services 反向依赖 features", async () => {
    const errors = await layerErrors(
      "src/services/sample.ts",
      'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";\nexport const C = AppInfoPanel;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("services 不能依赖 features 或 app");
  });

  it("lib 反向依赖 services", async () => {
    const errors = await layerErrors(
      "src/lib/sample.ts",
      'import { fetchAppInfo } from "@/services/app-info";\nexport const f = fetchAppInfo;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("lib 只能依赖 types");
  });

  it("types 依赖 lib", async () => {
    const errors = await layerErrors(
      "src/types/sample.ts",
      'import { cn } from "@/lib/cn";\nexport const f = cn;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("types 是最底层");
  });

  it("feature 直接调用 Tauri IPC（静态 import）", async () => {
    const errors = await layerErrors(
      "src/features/app-info/Sample.ts",
      'import { invoke } from "@tauri-apps/api/core";\nexport const f = invoke;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("只有 services 能调用 Tauri IPC");
  });

  it("feature 直接调用 Tauri IPC（动态 import）", async () => {
    const errors = await layerErrors(
      "src/features/app-info/Sample.ts",
      'export const load = () => import("@tauri-apps/api/window");\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("只有 services 能调用 Tauri IPC");
  });

  it("app 和 lib 也不能直接调用 Tauri IPC", async () => {
    const code = 'import { listen } from "@tauri-apps/api/event";\nexport const f = listen;\n';
    expect(await layerErrors("src/app/Sample.ts", code)).toHaveLength(1);
    expect(await layerErrors("src/lib/sample.ts", code)).toHaveLength(1);
  });

  // 审查 T-002 首轮：规则只匹配 .ts/.tsx 时，其他脚本扩展名可以整个绕过分层检查。
  it.each(["mts", "cts", "js", "jsx", "mjs", "cjs"])(
    "%s 文件同样受分层与 Tauri IPC 约束",
    async (ext) => {
      // .cjs 按 CommonJS 解析，import 语句是语法错误，真实写法是 require。
      const code =
        ext === "cjs"
          ? [
              'const { TitleBar } = require("@/features/window-chrome/TitleBar");',
              'const { invoke } = require("@tauri-apps/api/core");',
              "module.exports = [TitleBar, invoke];",
            ]
          : [
              'import { TitleBar } from "@/features/window-chrome/TitleBar";',
              'import { invoke } from "@tauri-apps/api/core";',
              "export const parts = [TitleBar, invoke];",
            ];
      const errors = await layerErrors(`src/features/app-info/sample.${ext}`, code.join("\n") + "\n");
      expect(errors).toHaveLength(2);
      expect(errors[0]).toContain("features 之间不能互相依赖");
      expect(errors[1]).toContain("只有 services 能调用 Tauri IPC");
    },
  );

  it("入口 main.tsx 越过 app 直接依赖其他层时，报错信息完整", async () => {
    const errors = await layerErrors(
      "src/main.tsx",
      [
        'import { fetchAppInfo } from "@/services/app-info";',
        'import { invoke } from "@tauri-apps/api/core";',
        "export const parts = [fetchAppInfo, invoke];",
        "",
      ].join("\n"),
    );
    expect(errors).toHaveLength(2);
    expect(errors[0]).toContain("src/main.tsx 只负责挂载 src/app");
    expect(errors[1]).toContain("只有 services 能调用 Tauri IPC");
    // 模板变量取不到值时会留下空主语或双空格，这里一并锁住。
    for (const message of errors) {
      expect(message).not.toMatch(/^\s|\s{2}/);
    }
  });

  it("src 下不属于任何一层的文件被拦截", async () => {
    const messages = await lint("src/utils/sample.ts", "export const x = 1;\n");
    // no-unknown-files 不支持自定义信息，修复方法写在 eslint.config.js 该规则的注释里。
    expect(messages.filter((m) => m.ruleId === UNKNOWN_FILE_RULE)).toHaveLength(1);
  });

  it("types-ipc 依赖 types-ui 或 UI 框架包时被拦截（G-03）", async () => {
    const uiImportErrors = await layerErrors(
      "src/types/ipc-sample.ts",
      'import type { TimelineStep } from "@/types/ui-chat";\nexport type S = TimelineStep;\n',
    );
    expect(uiImportErrors).toHaveLength(1);
    expect(uiImportErrors[0]).toContain("ipc-*.ts");

    const reactImportErrors = await layerErrors(
      "src/types/ipc-sample.ts",
      'import type { ReactNode } from "react";\nexport type N = ReactNode;\n',
    );
    expect(reactImportErrors).toHaveLength(1);
    expect(reactImportErrors[0]).toContain("UI 框架包");

    // 非 .ts 脚本扩展名（.tsx / .mts）同样受 G-03 约束，防止扩展名绕过。
    for (const ext of ["tsx", "mts"]) {
      const extReactErrors = await layerErrors(
        `src/types/ipc-sample.${ext}`,
        'import type { ReactNode } from "react";\nexport type N = ReactNode;\n',
      );
      expect(extReactErrors).toHaveLength(1);
      expect(extReactErrors[0]).toContain("UI 框架包");

      const extUiErrors = await layerErrors(
        `src/types/ipc-sample.${ext}`,
        'import type { TimelineStep } from "@/types/ui-chat";\nexport type S = TimelineStep;\n',
      );
      expect(extUiErrors).toHaveLength(1);
      expect(extUiErrors[0]).toContain("ipc-*.ts");
    }
  });

  it("services 和 lib 依赖 types-ui 时被拦截（G-03）", async () => {
    const serviceErrors = await layerErrors(
      "src/services/sample.ts",
      'import type { WorkbenchView } from "@/types/ui-navigation";\nexport type V = WorkbenchView;\n',
    );
    expect(serviceErrors).toHaveLength(1);
    expect(serviceErrors[0]).toContain("只能依赖纯 IPC 类型");

    const libErrors = await layerErrors(
      "src/lib/sample.ts",
      'import type { ChatMessage } from "@/types/ui-chat";\nexport type M = ChatMessage;\n',
    );
    expect(libErrors).toHaveLength(1);
    expect(libErrors[0]).toContain("只能依赖纯 IPC 类型");
  });
});

describe("前端分层：合法依赖不被误伤", () => {
  it("services 依赖 types-ipc、types-ui 依赖 types-ipc 与同组 types-ui 均放行（G-03）", async () => {
    expect(
      await layerErrors(
        "src/services/sample.ts",
        'import type { SessionSummaryDto } from "@/types/ipc-chat";\nexport type S = SessionSummaryDto;\n',
      ),
    ).toEqual([]);
    expect(
      await layerErrors(
        "src/types/ui-sample.ts",
        [
          'import type { TraceStepDto } from "@/types/ipc-chat";',
          'import type { WorkbenchView } from "@/types/ui-navigation";',
          "export type Pair = [TraceStepDto, WorkbenchView];",
          "",
        ].join("\n"),
      ),
    ).toEqual([]);
  });
  it("feature 依赖 services、lib、types 与第三方库", async () => {
    const messages = await lint(
      "src/features/app-info/Sample.ts",
      [
        'import { useState } from "react";',
        'import { fetchAppInfo } from "@/services/app-info";',
        'import { cn } from "@/lib/cn";',
        'import type { AppInfo } from "@/types/app-info";',
        "export const parts: [typeof useState, typeof fetchAppInfo, typeof cn] = [useState, fetchAppInfo, cn];",
        "export type Info = AppInfo;",
        "",
      ].join("\n"),
    );
    expect(messages).toEqual([]);
  });

  it("同一 feature 内部用相对路径互相 import", async () => {
    expect(
      await layerErrors(
        "src/features/app-info/Sample.ts",
        'export { AppInfoPanel } from "./AppInfoPanel";\n',
      ),
    ).toEqual([]);
  });

  it("services 调用 Tauri IPC", async () => {
    expect(
      await layerErrors(
        "src/services/sample.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport const f = invoke;\n',
      ),
    ).toEqual([]);
  });

  it("app 组装多个 feature", async () => {
    expect(
      await layerErrors(
        "src/app/Sample.ts",
        [
          'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";',
          'import { TitleBar } from "@/features/window-chrome/TitleBar";',
          "export const parts = [AppInfoPanel, TitleBar];",
          "",
        ].join("\n"),
      ),
    ).toEqual([]);
  });
});

// ---- G-02：前端静态运行时模块零循环依赖（ADR-0020 / mechanical-guards.md）----

const MODULE_EXTS = [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];

// 与 design-tokens.test.ts / select.test.tsx 一致，用 Vite ?raw glob 读取真实源码，避免在前端 tsconfig 引入 node 类型。
const PRODUCTION_SRC_SOURCES = import.meta.glob<string>(
  [
    "/src/**/*.{ts,tsx,mts,cts,js,jsx,mjs,cjs}",
    "!/src/test/**",
    "!/src/**/*.test.*",
    "!/src/**/*.spec.*",
  ],
  { query: "?raw", import: "default", eager: true },
);

function normalizePosixPath(raw: string): string {
  const stack: string[] = [];
  for (const part of raw.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      stack.pop();
    } else {
      stack.push(part);
    }
  }
  return stack.join("/");
}

function dirnamePosix(filePath: string): string {
  const slash = filePath.lastIndexOf("/");
  return slash === -1 ? "" : filePath.slice(0, slash);
}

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

function resolveLocalModule(
  fromFile: string,
  specifier: string,
  knownFiles: ReadonlySet<string>,
): string | null {
  let base: string;
  if (specifier.startsWith("@/")) {
    base = normalizePosixPath(`src/${specifier.slice(2)}`);
  } else if (specifier.startsWith(".")) {
    base = normalizePosixPath(`${dirnamePosix(fromFile)}/${specifier}`);
  } else {
    return null;
  }

  if (knownFiles.has(base)) return base;
  for (const ext of MODULE_EXTS) {
    if (knownFiles.has(`${base}${ext}`)) return `${base}${ext}`;
  }
  for (const ext of MODULE_EXTS) {
    if (knownFiles.has(`${base}/index${ext}`)) return `${base}/index${ext}`;
  }
  return null;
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

function readProductionSrcFiles(): Map<string, string> {
  const files = new Map<string, string>();
  for (const [key, content] of Object.entries(PRODUCTION_SRC_SOURCES)) {
    files.set(key.replace(/^\//, ""), content);
  }
  return files;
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

  it("真仓断言：src/ 全部生产模块零静态运行时循环依赖", () => {
    const files = readProductionSrcFiles();
    expect(files.size).toBeGreaterThan(20);
    expect(findRuntimeImportCycles(files)).toEqual([]);
  });
});

// ---- T-049 定向体量核验（对标 mechanical-guards.md G-04：生产文件 ≤ 650 行）----

const T049_MAX_FILE_LINES = 650;
const T049_TARGET_FILES = [
  "src/types/ipc-common.ts",
  "src/types/ipc-provider.ts",
  "src/types/ipc-policy.ts",
  "src/types/ipc-chat.ts",
  "src/types/ui-chat.ts",
  "src/types/ui-navigation.ts",
  "src/features/chat/step-format.ts",
  "src/features/chat/step-reducer.ts",
  "src/features/chat/step-projection.ts",
  "src/features/chat/trace-steps.ts",
  "src/features/chat/tool-presenters.tsx",
  "src/features/chat/step-timeline-metrics.tsx",
  "src/features/chat/StepTimelineRows.tsx",
  "src/features/chat/StepGroup.tsx",
  "src/features/chat/StepTimeline.tsx",
  "src/features/chat/ModelSwitcher.tsx",
  "src/features/chat/WorkspacePicker.tsx",
  "src/lib/ui/use-dismissible-layer.ts",
  "src/lib/ui/select.tsx",
] as const;

function countEffectiveLines(sourceText: string): number {
  return sourceText
    .split(/\r?\n/)
    .filter((line) => {
      const trimmed = line.trim();
      return trimmed.length > 0 && !trimmed.startsWith("//");
    }).length;
}

function findOversizedFiles(
  entries: ReadonlyMap<string, string>,
  maxLines: number,
): string[] {
  const violations: string[] = [];
  for (const [file, content] of entries) {
    const lines = countEffectiveLines(content);
    if (lines > maxLines) {
      violations.push(`${file}: ${lines} 有效行（上限 ${maxLines}）`);
    }
  }
  return violations;
}

describe("T-049 拆分目标体量核验（单文件有效行数 ≤ 650）", () => {
  it("负向样例：超过 650 有效行的源码会被拦住", () => {
    const fake = new Map<string, string>([
      ["src/features/chat/Huge.tsx", Array.from({ length: 651 }, (_, i) => `const x${i} = ${i};`).join("\n")],
      ["src/features/chat/Ok.tsx", "export const ok = 1;\n"],
    ]);
    const violations = findOversizedFiles(fake, T049_MAX_FILE_LINES);
    expect(violations).toHaveLength(1);
    expect(violations[0]).toContain("src/features/chat/Huge.tsx: 651 有效行");
  });

  it("真仓断言：T-049 目标拆分的全部生产文件均存在且有效行数 ≤ 650", () => {
    const allFiles = readProductionSrcFiles();
    const entries = new Map<string, string>();
    for (const rel of T049_TARGET_FILES) {
      const content = allFiles.get(rel);
      expect(content, `${rel} 必须存在`).toBeDefined();
      if (content !== undefined) {
        entries.set(rel, content);
      }
    }
    expect(findOversizedFiles(entries, T049_MAX_FILE_LINES)).toEqual([]);
  });
});

// ---- T-050 定向体量与单组件状态/Ref 核验（对标 mechanical-guards.md G-04 / G-06）----

const T050_MAX_FILE_LINES = 650;
const T050_MAX_COMPONENT_STATES = 8;
const T050_MAX_COMPONENT_REFS = 8;

const T050_TARGET_FILES = [
  "src/app/App.tsx",
  "src/app/hooks/session-helpers.ts",
  "src/app/hooks/use-runtime-settings.ts",
  "src/app/hooks/use-session-approvals.ts",
  "src/app/hooks/use-session-workspace.ts",
  "src/app/hooks/use-chat-sessions.ts",
  "src/app/hooks/use-chat-stream-runner.ts",
  "src/features/settings/provider-profile-draft.ts",
  "src/features/settings/ProviderModelsGroup.tsx",
  "src/features/settings/ProviderProfileDialog.tsx",
  "src/features/settings/ProviderDeleteDialog.tsx",
  "src/features/settings/ProviderProfilesSection.tsx",
  "src/features/settings/security-policy-draft.ts",
  "src/features/settings/SecurityDeniedPathsGroup.tsx",
  "src/features/settings/SecurityRuleDialog.tsx",
  "src/features/settings/SecurityPolicySection.tsx",
  "src/features/settings/ExecutionStepsGroup.tsx",
  "src/features/settings/SettingsSidebar.tsx",
  "src/features/settings/SettingsView.tsx",
] as const;

const T050_TARGET_TSX_FILES = T050_TARGET_FILES.filter((file) => file.endsWith(".tsx"));

function unwrapComponentFunction(expr: ts.Expression): ts.FunctionLikeDeclarationBase | null {
  if (ts.isArrowFunction(expr) || ts.isFunctionExpression(expr)) {
    return expr;
  }
  if (ts.isCallExpression(expr) && expr.arguments.length > 0) {
    const firstArg = expr.arguments[0];
    if (firstArg && (ts.isArrowFunction(firstArg) || ts.isFunctionExpression(firstArg))) {
      return firstArg;
    }
  }
  return null;
}

function getCalledHookName(expr: ts.LeftHandSideExpression): "useState" | "useRef" | null {
  if (ts.isIdentifier(expr)) {
    if (expr.text === "useState" || expr.text === "useRef") return expr.text;
    return null;
  }
  if (
    ts.isPropertyAccessExpression(expr) &&
    ts.isIdentifier(expr.expression) &&
    expr.expression.text === "React" &&
    (expr.name.text === "useState" || expr.name.text === "useRef")
  ) {
    return expr.name.text;
  }
  return null;
}

function countDirectHookCalls(fn: ts.FunctionLikeDeclarationBase): {
  states: number;
  refs: number;
} {
  let states = 0;
  let refs = 0;
  if (!fn.body) return { states, refs };

  function visit(node: ts.Node): void {
    if (
      ts.isFunctionDeclaration(node) ||
      ts.isFunctionExpression(node) ||
      ts.isArrowFunction(node) ||
      ts.isMethodDeclaration(node)
    ) {
      return;
    }
    if (ts.isCallExpression(node)) {
      const hookName = getCalledHookName(node.expression);
      if (hookName === "useState") states += 1;
      if (hookName === "useRef") refs += 1;
    }
    ts.forEachChild(node, visit);
  }

  ts.forEachChild(fn.body, visit);
  return { states, refs };
}

function findOvercomplexComponents(
  entries: ReadonlyMap<string, string>,
  maxStates: number,
  maxRefs: number,
): string[] {
  const violations: string[] = [];
  for (const [file, content] of entries) {
    const sf = ts.createSourceFile(file, content, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
    const components: Array<{ name: string; fn: ts.FunctionLikeDeclarationBase }> = [];

    sf.forEachChild((node) => {
      if (ts.isFunctionDeclaration(node) && node.name && /^[A-Z]/.test(node.name.text)) {
        components.push({ name: node.name.text, fn: node });
        return;
      }
      if (ts.isVariableStatement(node)) {
        for (const decl of node.declarationList.declarations) {
          if (ts.isIdentifier(decl.name) && /^[A-Z]/.test(decl.name.text) && decl.initializer) {
            const fn = unwrapComponentFunction(decl.initializer);
            if (fn) components.push({ name: decl.name.text, fn });
          }
        }
      }
    });

    for (const { name, fn } of components) {
      const { states, refs } = countDirectHookCalls(fn);
      if (states > maxStates) {
        violations.push(`${file}#${name}: ${states} 个 useState（上限 ${maxStates}）`);
      }
      if (refs > maxRefs) {
        violations.push(`${file}#${name}: ${refs} 个 useRef（上限 ${maxRefs}）`);
      }
    }
  }
  return violations;
}

describe("T-050 拆分目标体量与单组件状态核验（文件 ≤ 650 行，组件 useState/useRef ≤ 8）", () => {
  it("负向样例：单组件超过 8 个 useState 或 8 个 useRef 会被拦住", () => {
    const tooManyStates = [
      'import { useState } from "react";',
      "export function BloatedState() {",
      ...Array.from({ length: 9 }, (_, i) => `  const [s${i}] = useState(${i});`),
      "  return <div>{s0}</div>;",
      "}",
    ].join("\n");
    const tooManyRefs = [
      'import { useRef } from "react";',
      "export const BloatedRef = () => {",
      ...Array.from({ length: 9 }, (_, i) => `  const r${i} = useRef(${i});`),
      "  return <div data-r={Boolean(r0)} />;",
      "};",
    ].join("\n");
    const fake = new Map<string, string>([
      ["src/app/BloatedState.tsx", tooManyStates],
      ["src/app/BloatedRef.tsx", tooManyRefs],
    ]);
    const violations = findOvercomplexComponents(
      fake,
      T050_MAX_COMPONENT_STATES,
      T050_MAX_COMPONENT_REFS,
    );
    expect(violations).toEqual([
      "src/app/BloatedState.tsx#BloatedState: 9 个 useState（上限 8）",
      "src/app/BloatedRef.tsx#BloatedRef: 9 个 useRef（上限 8）",
    ]);
  });

  it("正向样例：同文件多个独立组件各自 ≤ 8 且注释/字符串中出现 useState 不误报", () => {
    const okSource = [
      'import { useRef, useState } from "react";',
      "// useState() useRef() 注释不计入",
      "export function CompA() {",
      ...Array.from({ length: 8 }, (_, i) => `  const [a${i}] = useState(${i});`),
      ...Array.from({ length: 8 }, (_, i) => `  const ra${i} = useRef(${i});`),
      '  const text = "useState(0) useRef(0)";',
      "  return <div>{a0}{text}{String(Boolean(ra0))}</div>;",
      "}",
      "export function CompB() {",
      ...Array.from({ length: 8 }, (_, i) => `  const [b${i}] = useState(${i});`),
      "  return <div>{b0}</div>;",
      "}",
    ].join("\n");
    const fake = new Map<string, string>([["src/app/Ok.tsx", okSource]]);
    expect(
      findOvercomplexComponents(fake, T050_MAX_COMPONENT_STATES, T050_MAX_COMPONENT_REFS),
    ).toEqual([]);
  });

  it("真仓断言：T-050 目标拆分的全部生产文件均存在、有效行数 ≤ 650，且目标 TSX 组件 useState/useRef ≤ 8", () => {
    const allFiles = readProductionSrcFiles();
    const entries = new Map<string, string>();
    for (const rel of T050_TARGET_FILES) {
      const content = allFiles.get(rel);
      expect(content, `${rel} 必须存在`).toBeDefined();
      if (content !== undefined) {
        entries.set(rel, content);
      }
    }
    expect(findOversizedFiles(entries, T050_MAX_FILE_LINES)).toEqual([]);

    const tsxEntries = new Map<string, string>();
    for (const rel of T050_TARGET_TSX_FILES) {
      const content = entries.get(rel);
      if (content !== undefined) {
        tsxEntries.set(rel, content);
      }
    }
    expect(
      findOvercomplexComponents(tsxEntries, T050_MAX_COMPONENT_STATES, T050_MAX_COMPONENT_REFS),
    ).toEqual([]);
  });
});
