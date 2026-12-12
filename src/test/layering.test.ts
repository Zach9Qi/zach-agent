// @vitest-environment node
// 分层规则的结构测试：用真实的 eslint.config.js 去 lint 故意违规的代码片段，
// 断言规则拦得住、报错里带修复方法。只看 `bun run lint` 通过证明不了规则存在，
// 规则被误删或写错时现有代码照样是绿的。
import { ESLint } from "eslint";
import ts from "typescript";
import { beforeAll, describe, expect, it } from "vitest";

import { readProductionSrcFiles, SRC_MODULE_EXTS } from "./src-fs";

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
    expect(errors[0]).toContain("features 之间不能互相依赖，把共享逻辑移到 shared、services 或 lib");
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

  it("services 反向依赖 shared 或 features", async () => {
    const featureErrors = await layerErrors(
      "src/services/sample.ts",
      'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";\nexport const C = AppInfoPanel;\n',
    );
    expect(featureErrors).toHaveLength(1);
    expect(featureErrors[0]).toContain("services 不能依赖 shared、features、app 或 dev-only");

    const sharedErrors = await layerErrors(
      "src/services/sample.ts",
      'import { ProviderIcon } from "@/shared/provider-icon";\nexport const P = ProviderIcon;\n',
    );
    expect(sharedErrors).toHaveLength(1);
    expect(sharedErrors[0]).toContain("services 不能依赖 shared、features、app 或 dev-only");
  });

  it("lib 反向依赖 shared、services 或业务 types（ipc-* / ui-*）均被拦截", async () => {
    const serviceErrors = await layerErrors(
      "src/lib/sample.ts",
      'import { fetchAppInfo } from "@/services/app-info";\nexport const f = fetchAppInfo;\n',
    );
    expect(serviceErrors).toHaveLength(1);
    expect(serviceErrors[0]).toContain("lib 只放纯通用工具与无头 UI 原语");

    const sharedErrors = await layerErrors(
      "src/lib/sample.ts",
      'import { ProviderIcon } from "@/shared/provider-icon";\nexport const P = ProviderIcon;\n',
    );
    expect(sharedErrors).toHaveLength(1);
    expect(sharedErrors[0]).toContain("lib 只放纯通用工具与无头 UI 原语");

    const ipcErrors = await layerErrors(
      "src/lib/sample.ts",
      'import type { ProviderPresetId } from "@/types/ipc-provider";\nexport type P = ProviderPresetId;\n',
    );
    expect(ipcErrors).toHaveLength(1);
    expect(ipcErrors[0]).toContain("src/types/ipc-*.ts");
  });

  it("shared 反向依赖 services、features、app、dev-only 或 @tauri-apps/* 均被拦截", async () => {
    const serviceErrors = await layerErrors(
      "src/shared/sample.ts",
      'import { fetchAppInfo } from "@/services/app-info";\nexport const f = fetchAppInfo;\n',
    );
    expect(serviceErrors).toHaveLength(1);
    expect(serviceErrors[0]).toContain("shared 只能依赖 types/lib/shared");

    const featureErrors = await layerErrors(
      "src/shared/sample.ts",
      'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";\nexport const C = AppInfoPanel;\n',
    );
    expect(featureErrors).toHaveLength(1);
    expect(featureErrors[0]).toContain("shared 只能依赖 types/lib/shared");

    const appErrors = await layerErrors(
      "src/shared/sample.ts",
      'import { App } from "@/app/App";\nexport const A = App;\n',
    );
    expect(appErrors).toHaveLength(1);
    expect(appErrors[0]).toContain("shared 只能依赖 types/lib/shared");

    const devErrors = await layerErrors(
      "src/shared/sample.ts",
      'import { DesignSpecimen } from "@/dev/design-specimen/DesignSpecimen";\nexport const D = DesignSpecimen;\n',
    );
    expect(devErrors).toHaveLength(1);
    expect(devErrors[0]).toContain("dev-only");

    const tauriErrors = await layerErrors(
      "src/shared/sample.ts",
      'import { invoke } from "@tauri-apps/api/core";\nexport const f = invoke;\n',
    );
    expect(tauriErrors).toHaveLength(1);
    expect(tauriErrors[0]).toContain("只有 services 能调用 Tauri IPC");
  });

  it("非 App.tsx 生产文件依赖 dev-only（含静态与动态 import），或 dev-only 依赖 services/features/app/@tauri-apps/* 均被拦截", async () => {
    const devImport =
      'import { DesignSpecimen } from "@/dev/design-specimen/DesignSpecimen";\nexport const D = DesignSpecimen;\n';
    for (const caller of [
      "src/types/ipc-sample.ts",
      "src/lib/sample.ts",
      "src/shared/sample.ts",
      "src/services/sample.ts",
      "src/features/chat/Sample.ts",
      "src/app/hooks/sample.ts",
    ]) {
      const errors = await layerErrors(caller, devImport);
      expect(errors, caller).toHaveLength(1);
      expect(errors[0], caller).toContain("dev-only");
    }

    const appHookDynamicDev = await layerErrors(
      "src/app/hooks/sample.ts",
      'export const load = () => import("@/dev/design-specimen/Scales");\n',
    );
    expect(appHookDynamicDev).toHaveLength(1);
    expect(appHookDynamicDev[0]).toContain("非 App.tsx 的 src/app/* 不能依赖 dev-only");

    const devToService = await layerErrors(
      "src/dev/design-specimen/Sample.ts",
      'import { fetchAppInfo } from "@/services/app-info";\nexport const f = fetchAppInfo;\n',
    );
    expect(devToService).toHaveLength(1);
    expect(devToService[0]).toContain("dev-only（src/dev/）只能依赖 types/lib/shared 及其自身");

    const devToFeature = await layerErrors(
      "src/dev/design-specimen/Sample.ts",
      'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";\nexport const C = AppInfoPanel;\n',
    );
    expect(devToFeature).toHaveLength(1);
    expect(devToFeature[0]).toContain("dev-only（src/dev/）只能依赖 types/lib/shared 及其自身");

    const devToTauri = await layerErrors(
      "src/dev/design-specimen/Sample.ts",
      'import { invoke } from "@tauri-apps/api/core";\nexport const f = invoke;\n',
    );
    expect(devToTauri).toHaveLength(1);
    expect(devToTauri[0]).toContain("只有 services 能调用 Tauri IPC");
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

  it("全仓 src/（含 services）严禁导入 @tauri-apps/api/event 或调用 onDragDropEvent（ADR-0030 / T-125）", async () => {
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

    const memberDrop = await lint(
      "src/services/sample.ts",
      "export function bind(win: { onDragDropEvent: () => void }) { return win.onDragDropEvent(); }\n",
    );
    expect(memberDrop.some((m) => m.ruleId === "no-restricted-syntax")).toBe(true);

    const directDrop = await lint(
      "src/features/chat/Sample.ts",
      "declare function onDragDropEvent(): void;\nexport function bind() { return onDragDropEvent(); }\n",
    );
    expect(directDrop.some((m) => m.ruleId === "no-restricted-syntax")).toBe(true);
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

  it("入口 main.tsx 越过 app 直接依赖其他层（含 test-support）或 app 反向依赖 main.tsx 时，报错信息完整（D-002）", async () => {
    const errors = await layerErrors(
      "src/main.tsx",
      [
        'import { fetchAppInfo } from "@/services/app-info";',
        'import { invoke } from "@tauri-apps/api/core";',
        'import { createTauriMockCore } from "@/test/tauri-mock-core";',
        "export const parts = [fetchAppInfo, invoke, createTauriMockCore];",
        "",
      ].join("\n"),
    );
    expect(errors).toHaveLength(3);
    expect(errors[0]).toContain("src/main.tsx 只负责挂载 src/app");
    expect(errors[1]).toContain("只有 services 能调用 Tauri IPC");
    expect(errors[2]).toContain("src/main.tsx 只负责挂载 src/app，不能 import test-support");

    const appToEntry = await layerErrors(
      "src/app/Sample.ts",
      'import "@/main";\nexport const ok = 1;\n',
    );
    expect(appToEntry).toHaveLength(1);
    expect(appToEntry[0]).toContain("app 不能依赖入口文件 src/main.tsx");

    // 模板变量取不到值时会留下空主语或双空格，这里一并锁住。
    for (const message of [...errors, ...appToEntry]) {
      expect(message).not.toMatch(/^\s|\s{2}/);
    }
  });

  it("eslint.config.js 忽略 .claude 并显式设置 tsconfigRootDir，防并行 worktree 阻塞（H-054）", async () => {
    expect(await eslint.isPathIgnored(".claude/worktrees/demo/src/app/App.tsx")).toBe(true);
    const cfg = (await eslint.calculateConfigForFile("src/app/App.tsx")) as {
      languageOptions?: { parserOptions?: { tsconfigRootDir?: string } };
    };
    expect(cfg.languageOptions?.parserOptions?.tsconfigRootDir).toBeTruthy();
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

  it("app 层直接导入业务 services 被拦截并指引迁入 features/<domain>/state/，且非 app 层导入 services-shell 仍被拦截（ADR-0029）", async () => {
    const businessServices = [
      'import { listSessions } from "@/services/chat";\nexport const f = listSessions;\n',
      'import { getRuntimeStatus } from "@/services/settings";\nexport const f = getRuntimeStatus;\n',
      'import { createTerminal } from "@/services/terminal";\nexport const f = createTerminal;\n',
      'import { fetchAppInfo } from "@/services/app-info";\nexport const f = fetchAppInfo;\n',
      'import { openExternalUrl } from "@/services/opener";\nexport const f = openExternalUrl;\n',
      'import { normalizeIpcError } from "@/services/ipc-error";\nexport const f = normalizeIpcError;\n',
      'export const load = () => import("@/services/chat");\n',
    ];
    for (const caller of ["src/app/App.tsx", "src/app/hooks/sample.ts"]) {
      for (const code of businessServices) {
        const errors = await layerErrors(caller, code);
        expect(errors, `${caller}: ${code}`).toHaveLength(1);
        expect(errors[0], `${caller}: ${code}`).toContain("src/features/<domain>/state/");
      }
    }

    // features/<domain>/state/ 之间跨特性互引仍被拦截。
    const crossStateToSettings = await layerErrors(
      "src/features/chat/state/sample.ts",
      'import { useRuntimeSettings } from "@/features/settings/state/use-runtime-settings";\nexport const h = useRuntimeSettings;\n',
    );
    expect(crossStateToSettings).toHaveLength(1);
    expect(crossStateToSettings[0]).toContain("features 之间不能互相依赖");

    const crossStateToTerminal = await layerErrors(
      "src/features/chat/state/sample.ts",
      'import { useTerminalSessions } from "@/features/terminal/state/use-terminal-sessions";\nexport const h = useTerminalSessions;\n',
    );
    expect(crossStateToTerminal).toHaveLength(1);
    expect(crossStateToTerminal[0]).toContain("features 之间不能互相依赖");

    // 将 src/services/window.ts 标注为 services-shell 不得对非 app/features 层开洞。
    const windowImport = 'import { isTauriDesktop } from "@/services/window";\nexport const f = isTauriDesktop;\n';
    for (const caller of [
      "src/lib/sample.ts",
      "src/shared/sample.ts",
      "src/dev/design-specimen/Sample.ts",
      "src/main.tsx",
    ]) {
      const errors = await layerErrors(caller, windowImport);
      expect(errors, caller).toHaveLength(1);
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
    expect(libErrors[0]).toContain("src/types/ui-*.ts");
  });
});

describe("前端分层：合法依赖不被误伤", () => {
  it("shared 依赖 types/lib/shared、dev-only 依赖 types/lib/shared/dev-only 均放行", async () => {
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
        "src/dev/design-specimen/Sample.ts",
        [
          'import { cn } from "@/lib/cn";',
          'import { SettingsGroup } from "@/shared/settings-group";',
          'import { Scales } from "./Scales";',
          "export const parts = [cn, SettingsGroup, Scales];",
          "",
        ].join("\n"),
      ),
    ).toEqual([]);

    expect(
      await layerErrors(
        "src/app/App.tsx",
        'export const load = () => import("@/dev/design-specimen/DesignSpecimen");\n',
      ),
    ).toEqual([]);
  });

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
  it("feature 依赖 shared、services、lib、types 与第三方库", async () => {
    const messages = await lint(
      "src/features/app-info/Sample.ts",
      [
        'import { useState } from "react";',
        'import { cn } from "@/lib/cn";',
        'import { fetchAppInfo } from "@/services/app-info";',
        'import { SettingsGroup } from "@/shared/settings-group";',
        'import type { AppInfo } from "@/types/ipc-app-info";',
        "export const parts: [typeof useState, typeof fetchAppInfo, typeof cn, typeof SettingsGroup] = [useState, fetchAppInfo, cn, SettingsGroup];",
        "export type Info = AppInfo;",
        "",
      ].join("\n"),
    );
    expect(messages).toEqual([]);
  });

  it("同一 feature 内部用相对路径互相 import（含多层子目录），跨 feature 导入子目录仍被拦截", async () => {
    expect(
      await layerErrors(
        "src/features/app-info/Sample.ts",
        'export { AppInfoPanel } from "./AppInfoPanel";\n',
      ),
    ).toEqual([]);
    expect(
      await layerErrors(
        "src/features/chat/timeline/Sample.ts",
        'import { ApprovalCard } from "../approval/ApprovalCard";\nexport const C = ApprovalCard;\n',
      ),
    ).toEqual([]);
    const crossFeatureNested = await layerErrors(
      "src/features/settings/Sample.ts",
      'import { StepTimeline } from "@/features/chat/timeline/StepTimeline";\nexport const C = StepTimeline;\n',
    );
    expect(crossFeatureNested).toHaveLength(1);
    expect(crossFeatureNested[0]).toContain("features 之间不能互相依赖");
  });

  it("services 调用 Tauri IPC", async () => {
    expect(
      await layerErrors(
        "src/services/sample.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport const f = invoke;\n',
      ),
    ).toEqual([]);
  });

  it("app 组装多个 feature 且放行窗口壳 services-shell（src/services/window.ts）", async () => {
    expect(
      await layerErrors(
        "src/app/Sample.ts",
        [
          'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";',
          'import { TitleBar } from "@/features/window-chrome/TitleBar";',
          'import { isTauriDesktop } from "@/services/window";',
          "export const parts = [AppInfoPanel, TitleBar, isTauriDesktop];",
          "",
        ].join("\n"),
      ),
    ).toEqual([]);
    expect(
      await layerErrors(
        "src/app/hooks/sample.ts",
        'import { isTauriDesktop } from "@/services/window";\nexport const check = isTauriDesktop;\n',
      ),
    ).toEqual([]);
  });

  it("features/<domain>/state/ 导入同域模块、services、shared、lib 与 types 均放行（ADR-0029）", async () => {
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
        "src/features/settings/state/sample.ts",
        [
          'import { getRuntimeStatus } from "@/services/settings";',
          'import { detectFallbackPlatform } from "@/shared/platform";',
          "export const parts = [getRuntimeStatus, detectFallbackPlatform];",
          "",
        ].join("\n"),
      ),
    ).toEqual([]);
  });
});

// ---- G-02：前端静态运行时模块零循环依赖（ADR-0020 / mechanical-guards.md）----

const MODULE_EXTS = SRC_MODULE_EXTS;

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
