import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import type { Page } from "@playwright/test";
import ts from "typescript";

import GOLDEN from "../src/test/fixtures/session-ipc-golden.json" with { type: "json" };
import type {
  CommandOutcome,
  MockRefreshModelsOutcome,
  MockResolveApprovalOutcome,
  MockSendPlan,
  MockTestModelOutcome,
  RecordedInvokeCall,
  TauriInternalsBridge,
  TauriMockCore,
  TauriMockCoreConfig,
} from "../src/test/tauri-mock-core";
import type { AppInfo } from "../src/types/ipc-app-info";
import type {
  AttachmentDataDto,
  ChatMessageDto,
  ChatStreamEnvelope,
  RewindPreviewDto,
  RunFinishedOutcome,
  SessionSummaryDto,
} from "../src/types/ipc-chat";
import type { IpcError, Platform } from "../src/types/ipc-common";
import type { SecurityPolicyDto } from "../src/types/ipc-policy";
import type { ProviderPresetDto, RuntimeStatusDto } from "../src/types/ipc-provider";
import type {
  TerminalRegistryEvent,
  TerminalSessionDto,
  TerminalShellsDto,
} from "../src/types/ipc-terminal";

export type {
  CommandOutcome,
  MockRefreshModelsOutcome,
  MockResolveApprovalOutcome,
  MockSendPlan,
  MockTestModelOutcome,
  RecordedInvokeCall,
};

const GOLDEN_PROVIDER_PRESETS = GOLDEN.runtimeStatus.providerPresets as ProviderPresetDto[];
const MOCK_TEST_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../src/test");
const CORE_SOURCE_PATH = path.join(MOCK_TEST_ROOT, "tauri-mock-core.ts");
const MOCK_SUBDIR_PREFIX = `${path.join(MOCK_TEST_ROOT, "tauri-mock")}${path.sep}`;

export interface TauriMockHandlers {
  app_info?: CommandOutcome<AppInfo>;
  platform?: Platform;
  apiKeyConfigured?: boolean;
  runtimeStatus?: Partial<RuntimeStatusDto>;
  terminalShells?: Partial<TerminalShellsDto>;
  securityPolicy?: Partial<SecurityPolicyDto>;
  syncModelsResponse?: string[] | IpcError;
  refreshModelsResponse?: string[] | IpcError;
  refreshModelsResponses?: MockRefreshModelsOutcome[];
  testModelResponse?: MockTestModelOutcome;
  testModelResponses?: MockTestModelOutcome[];
  initialSessions?: SessionSummaryDto[];
  initialMessages?: Record<string, ChatMessageDto[]>;
  initialTerminals?: TerminalSessionDto[];
  initialTerminalReplay?: Record<string, string>;
  terminalCreateError?: IpcError;
  sendPlans?: MockSendPlan[];
  dialogPaths?: Array<string | null>;
  initialAttachmentData?: Record<string, AttachmentDataDto>;
  invalidWorkspaces?: string[];
  resolveApprovalOutcomes?: MockResolveApprovalOutcome[];
  rewindPreviews?: Record<string, Partial<RewindPreviewDto>>;
  rewindError?: IpcError;
}

interface TauriMockControl {
  emit: (runId: string, envelope: ChatStreamEnvelope) => void;
  finish: (runId: string, outcome: RunFinishedOutcome, error?: IpcError) => void;
  emitTerminalData: (terminalId: string, data: string) => void;
  emitTerminalExited: (terminalId: string, exitCode: number) => void;
  emitTerminalRegistryEvent: (event: TerminalRegistryEvent) => void;
}

interface TauriMockCoreModule {
  createTauriMockCore: (config: TauriMockCoreConfig) => TauriMockCore;
}

interface TauriMockWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: TauriInternalsBridge;
  __ZACH_TAURI_MOCK_CORE__?: TauriMockCoreModule;
  __ZACH_E2E_INVOKES__?: string[];
  __ZACH_E2E_CALLS__?: RecordedInvokeCall[];
  __ZACH_E2E_CONTROL__?: TauriMockControl;
}

let cachedCoreBundle: string | null = null;

function resolveLocalMockModule(
  fromAbsPath: string,
  specifier: string,
): { absPath: string; id: string } {
  if (!specifier.startsWith("./") && !specifier.startsWith("../")) {
    throw new Error(
      `src/test/tauri-mock* 不允许包含运行时外部导入（仅允许 import type 与本地 ./tauri-mock/*）：${specifier}`,
    );
  }
  const rawTarget = path.resolve(path.dirname(fromAbsPath), specifier);
  const absPath = rawTarget.endsWith(".ts") ? rawTarget : `${rawTarget}.ts`;
  const isAllowed = absPath === CORE_SOURCE_PATH || absPath.startsWith(MOCK_SUBDIR_PREFIX);
  if (!isAllowed || !fs.existsSync(absPath)) {
    throw new Error(
      `src/test/tauri-mock* 仅允许引用 src/test/tauri-mock/* 本地子模块，拒绝解析：${specifier} -> ${absPath}`,
    );
  }
  const id = path
    .relative(MOCK_TEST_ROOT, absPath)
    .replace(/\\/g, "/")
    .replace(/\.ts$/, "");
  return { absPath, id };
}

function transpileAndRewriteMockModule(
  absPath: string,
  moduleId: string,
  enqueue: (dep: { absPath: string; id: string }) => void,
): string {
  const source = fs.readFileSync(absPath, "utf-8");
  const { outputText } = ts.transpileModule(source, {
    fileName: `${moduleId}.ts`,
    compilerOptions: {
      target: ts.ScriptTarget.ES2023,
      module: ts.ModuleKind.CommonJS,
      strict: true,
    },
  });
  const sf = ts.createSourceFile(
    `${moduleId}.js`,
    outputText,
    ts.ScriptTarget.ES2023,
    true,
    ts.ScriptKind.JS,
  );
  const replacements: Array<{ start: number; end: number; text: string }> = [];
  const visit = (node: ts.Node): void => {
    if (
      ts.isCallExpression(node) &&
      ts.isIdentifier(node.expression) &&
      node.expression.text === "require"
    ) {
      const arg = node.arguments[0];
      if (node.arguments.length !== 1 || !arg || !ts.isStringLiteral(arg)) {
        throw new Error(`${moduleId}.ts 包含非法动态 require(...) 调用`);
      }
      const dep = resolveLocalMockModule(absPath, arg.text);
      enqueue(dep);
      replacements.push({
        start: arg.getStart(sf),
        end: arg.getEnd(),
        text: JSON.stringify(dep.id),
      });
    }
    ts.forEachChild(node, visit);
  };
  visit(sf);

  if (replacements.length === 0) return outputText;
  let rewritten = outputText;
  for (const rep of replacements.sort((a, b) => b.start - a.start)) {
    rewritten = `${rewritten.slice(0, rep.start)}${rep.text}${rewritten.slice(rep.end)}`;
  }
  return rewritten;
}

function getBrowserCoreBundle(): string {
  if (cachedCoreBundle !== null) return cachedCoreBundle;
  const entryId = "tauri-mock-core";
  const modules = new Map<string, string>();
  const queue: Array<{ absPath: string; id: string }> = [
    { absPath: CORE_SOURCE_PATH, id: entryId },
  ];
  const queued = new Set<string>([entryId]);

  while (queue.length > 0) {
    const next = queue.shift();
    if (!next) break;
    const body = transpileAndRewriteMockModule(next.absPath, next.id, (dep) => {
      if (!queued.has(dep.id)) {
        queued.add(dep.id);
        queue.push(dep);
      }
    });
    modules.set(next.id, body);
  }

  const registryEntries = [...modules.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([id, body]) => `${JSON.stringify(id)}: (exports, require) => {\n${body}\n}`)
    .join(",\n");

  cachedCoreBundle = [
    "(() => {",
    `const __modules = {\n${registryEntries}\n};`,
    "const __cache = Object.create(null);",
    "function __require(id) {",
    "  if (__cache[id]) return __cache[id];",
    "  const factory = __modules[id];",
    '  if (!factory) throw new Error("未知的模拟内核模块：" + id);',
    "  const exports = {};",
    "  __cache[id] = exports;",
    "  factory(exports, __require);",
    "  return exports;",
    "}",
    `window.__ZACH_TAURI_MOCK_CORE__ = __require(${JSON.stringify(entryId)});`,
    "})();",
  ].join("\n");
  return cachedCoreBundle;
}

// 在页面加载前注入共享 Tauri 2 IPC 模拟内核与窗口桥接替身，
// 让 @tauri-apps/api/core 与 @tauri-apps/plugin-dialog 走真实调用链，无需在产品源码中加入测试分支。
export async function installTauriMock(page: Page, handlers: TauriMockHandlers = {}): Promise<void> {
  await page.addInitScript({ content: getBrowserCoreBundle() });
  await page.addInitScript(
    ({ config, goldenPresets }: { config: TauriMockHandlers; goldenPresets: ProviderPresetDto[] }) => {
      const win = window as TauriMockWindow;
      const coreMod = win.__ZACH_TAURI_MOCK_CORE__;
      if (!coreMod) {
        throw new Error("浏览器上下文未注入 __ZACH_TAURI_MOCK_CORE__");
      }
      const { app_info: appInfo, ...rest } = config;
      const core = coreMod.createTauriMockCore({
        ...rest,
        ...(appInfo !== undefined ? { appInfo } : {}),
        providerPresets: goldenPresets,
        streamMode: "auto",
        unknownCommandBehavior: "reject",
        defaultTestModelLatencyMs: 186,
        scheduleTimer: (fn, ms) => window.setTimeout(fn, ms),
        clearTimer: (id) => window.clearTimeout(id),
      });

      win.__ZACH_E2E_INVOKES__ = core.calls;
      win.__ZACH_E2E_CALLS__ = core.detailedCalls;
      win.__ZACH_E2E_CONTROL__ = {
        emit: (runId, envelope) => core.emit(runId, envelope),
        finish: (runId, outcome, error) => core.finish(runId, outcome, error),
        emitTerminalData: (terminalId, data) => core.emitTerminalData(terminalId, data),
        emitTerminalExited: (terminalId, exitCode) => core.emitTerminalExited(terminalId, exitCode),
        emitTerminalRegistryEvent: (event) => core.emitTerminalRegistryEvent(event),
      };
      win.isTauri = true;
      win.__TAURI_INTERNALS__ = core.createInternals();
    },
    { config: handlers, goldenPresets: GOLDEN_PROVIDER_PRESETS },
  );
}

export async function readInvokedCommands(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const win = window as TauriMockWindow;
    return [...(win.__ZACH_E2E_INVOKES__ ?? [])];
  });
}

export async function readInvokedCalls(page: Page): Promise<RecordedInvokeCall[]> {
  return page.evaluate(() => {
    const win = window as TauriMockWindow;
    return [...(win.__ZACH_E2E_CALLS__ ?? [])];
  });
}

export async function emitMockEvent(
  page: Page,
  runId: string,
  envelope: ChatStreamEnvelope,
): Promise<void> {
  await page.evaluate(
    ({ targetRunId, payload }) => {
      const win = window as TauriMockWindow;
      win.__ZACH_E2E_CONTROL__?.emit(targetRunId, payload);
    },
    { targetRunId: runId, payload: envelope },
  );
}

export async function finishMockRun(
  page: Page,
  runId: string,
  outcome: RunFinishedOutcome,
  error?: IpcError,
): Promise<void> {
  await page.evaluate(
    ({ targetRunId, targetOutcome, targetError }) => {
      const win = window as TauriMockWindow;
      win.__ZACH_E2E_CONTROL__?.finish(targetRunId, targetOutcome, targetError);
    },
    { targetRunId: runId, targetOutcome: outcome, targetError: error },
  );
}

export async function emitMockTerminalData(
  page: Page,
  terminalId: string,
  data: string,
): Promise<void> {
  await page.evaluate(
    ({ targetId, chunk }) => {
      const win = window as TauriMockWindow;
      win.__ZACH_E2E_CONTROL__?.emitTerminalData(targetId, chunk);
    },
    { targetId: terminalId, chunk: data },
  );
}

export async function emitMockTerminalRegistryEvent(
  page: Page,
  event: TerminalRegistryEvent,
): Promise<void> {
  await page.evaluate(
    ({ payload }) => {
      const win = window as TauriMockWindow;
      win.__ZACH_E2E_CONTROL__?.emitTerminalRegistryEvent(payload);
    },
    { payload: event },
  );
}
