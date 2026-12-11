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
const CORE_SOURCE_PATH = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../src/test/tauri-mock-core.ts",
);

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

function getBrowserCoreBundle(): string {
  if (cachedCoreBundle !== null) return cachedCoreBundle;
  const source = fs.readFileSync(CORE_SOURCE_PATH, "utf-8");
  const { outputText } = ts.transpileModule(source, {
    fileName: "tauri-mock-core.ts",
    compilerOptions: {
      target: ts.ScriptTarget.ES2023,
      module: ts.ModuleKind.CommonJS,
      strict: true,
    },
  });
  if (/\brequire\s*\(/.test(outputText)) {
    throw new Error("src/test/tauri-mock-core.ts 不允许包含运行时外部导入（仅允许 import type）");
  }
  cachedCoreBundle = `(() => {\nconst exports = {};\n${outputText}\nwindow.__ZACH_TAURI_MOCK_CORE__ = exports;\n})();`;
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
