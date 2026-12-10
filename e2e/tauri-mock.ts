import type { Page } from "@playwright/test";

import GOLDEN from "../src/test/fixtures/session-ipc-golden.json" with { type: "json" };
import type { AppInfo } from "../src/types/ipc-app-info";
import type {
  CancelRunInput,
  ChatMessageDto,
  ChatStreamEnvelope,
  ChatStreamEvent,
  RenameSessionInput,
  ResolveApprovalInput,
  RewindPreviewDto,
  RewindSessionInput,
  RewindSessionResultDto,
  RunFinishedOutcome,
  SendMessageInput,
  SessionIdInput,
  SessionSummaryDto,
  SetSessionWorkspaceInput,
} from "../src/types/ipc-chat";
import type { IpcError, Platform } from "../src/types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "../src/types/ipc-policy";
import type {
  SetTerminalShellInput,
  TerminalShellOptionDto,
  TerminalShellsDto,
} from "../src/types/ipc-terminal";
import type {
  DeleteProviderProfileInput,
  ModelRefDto,
  ProtocolKind,
  ProviderPresetDto,
  ProviderProfileDto,
  ReasoningEffort,
  RefreshProviderModelsInput,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetActiveModelInput,
  SetMaxStepsInput,
  SetModelFavoriteInput,
  SetReasoningEffortInput,
  SyncProviderModelsInput,
  TestProviderModelInput,
  TestProviderModelResult,
} from "../src/types/ipc-provider";

const GOLDEN_PROVIDER_PRESETS = GOLDEN.runtimeStatus.providerPresets as ProviderPresetDto[];

export type CommandOutcome<T> =
  | { ok: true; value: T }
  | { ok: false; error: string };

export type MockSendPlan =
  | {
      kind: "reject";
      error: IpcError;
    }
  | {
      kind: "stream";
      sessionId?: string;
      runId?: string;
      chunks: Array<{ delayMs?: number; delta?: string; thinking?: string; event?: ChatStreamEvent }>;
      // 为 true 时在发送完 chunks 后保持打开，等待 cancel_run 或测试显式调用 finishMockRun 结束。
      holdOpen?: boolean;
      outcome?: RunFinishedOutcome;
      error?: IpcError;
    };

export interface MockResolveApprovalOutcome {
  resolved?: boolean;
  error?: IpcError;
  // 为 true（默认）时在 resolve_approval 返回 resolved: true 后同步发出 approval_resolved 事件。
  autoEmit?: boolean;
  reason?: string;
}

export type MockRefreshModelsOutcome =
  | string[]
  | IpcError
  | { models?: string[]; error?: IpcError; delayMs?: number };

export type MockTestModelOutcome =
  | { latencyMs?: number; error?: IpcError; delayMs?: number }
  | IpcError;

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
  sendPlans?: MockSendPlan[];
  dialogPaths?: Array<string | null>;
  invalidWorkspaces?: string[];
  resolveApprovalOutcomes?: MockResolveApprovalOutcome[];
  rewindPreviews?: Record<string, Partial<RewindPreviewDto>>;
  rewindError?: IpcError;
}

export interface RecordedInvokeCall {
  cmd: string;
  args: unknown;
}

interface ChannelPacket {
  index: number;
  message?: unknown;
  end?: true;
}

interface ActiveMockRun {
  sessionId: string;
  runId: string;
  channelId: number;
  seq: number;
  finished: boolean;
  assistantText: string;
  lastStepIndex: number;
  lastStepFinished: boolean;
  timers: number[];
}

interface TauriMockControl {
  emit: (runId: string, envelope: ChatStreamEnvelope) => void;
  finish: (runId: string, outcome: RunFinishedOutcome, error?: IpcError) => void;
}

interface TauriMockWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    transformCallback: (cb?: (payload: ChannelPacket) => void) => number;
    unregisterCallback: (id: number) => void;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
  __ZACH_E2E_INVOKES__?: string[];
  __ZACH_E2E_CALLS__?: RecordedInvokeCall[];
  __ZACH_E2E_CONTROL__?: TauriMockControl;
}

// 在页面加载前注入 Tauri 2 内部 IPC 桥接替身（含 window.isTauri、Channel 回调表、25 项应用命令与 dialog:open 替身），
// 让 @tauri-apps/api/core 与 @tauri-apps/plugin-dialog 走真实调用链，无需在产品源码里加入测试分支。
export async function installTauriMock(page: Page, handlers: TauriMockHandlers = {}): Promise<void> {
  await page.addInitScript(
    ({ config, goldenPresets }: { config: TauriMockHandlers; goldenPresets: ProviderPresetDto[] }) => {
    const win = window as TauriMockWindow;
    const calls: string[] = [];
    const detailedCalls: RecordedInvokeCall[] = [];
    win.__ZACH_E2E_INVOKES__ = calls;
    win.__ZACH_E2E_CALLS__ = detailedCalls;

    const appInfoOutcome: CommandOutcome<AppInfo> = config.app_info ?? {
      ok: true,
      value: { coreName: "agent-core", coreVersion: "0.1.0", shellVersion: "0.2.0" },
    };

    const UNIVERSAL_EFFORTS: ReasoningEffort[] = ["low", "medium", "high", "xhigh", "max"];

    const providerPresets: ProviderPresetDto[] = (
      config.runtimeStatus?.providerPresets ?? goldenPresets
    ).map((preset) => ({
      ...preset,
      defaultModels: [...preset.defaultModels],
    }));
    const defaultAnthropicPreset =
      providerPresets.find((preset) => preset.id === "anthropic") ?? providerPresets[0];
    if (!defaultAnthropicPreset) {
      throw new Error("黄金夹具缺少默认服务商预设");
    }

    const fallbackProfiles: ProviderProfileDto[] =
      config.apiKeyConfigured !== undefined
        ? [
            {
              id: "anthropic-default",
              name: "Anthropic 默认",
              preset: defaultAnthropicPreset.id,
              protocol: defaultAnthropicPreset.protocol,
              baseUrl: defaultAnthropicPreset.baseUrl,
              maxOutputTokens: null,
              syncedModels: ["claude-sonnet-4-5"],
              customModels: [],
              supportsModelListing: defaultAnthropicPreset.supportsModelListing,
              apiKeyConfigured: config.apiKeyConfigured,
            },
          ]
        : [];
    const initialProfiles: ProviderProfileDto[] = config.runtimeStatus?.profiles
      ? config.runtimeStatus.profiles.map((p) => ({
          ...p,
          ...(p.custom ? { custom: { ...p.custom } } : {}),
          syncedModels: [...p.syncedModels],
          customModels: [...p.customModels],
        }))
      : fallbackProfiles;
    const defaultActiveProfile = initialProfiles[0] ?? null;
    const defaultActiveModel =
      defaultActiveProfile?.syncedModels[0] ?? defaultActiveProfile?.customModels[0] ?? null;

    let status: RuntimeStatusDto = {
      platform: config.platform ?? config.runtimeStatus?.platform ?? "windows",
      activeProfileId:
        config.runtimeStatus && "activeProfileId" in config.runtimeStatus
          ? (config.runtimeStatus.activeProfileId ?? null)
          : (defaultActiveProfile?.id ?? null),
      activeModel:
        config.runtimeStatus && "activeModel" in config.runtimeStatus
          ? (config.runtimeStatus.activeModel ?? null)
          : defaultActiveModel,
      reasoningEffort:
        config.runtimeStatus && "reasoningEffort" in config.runtimeStatus
          ? (config.runtimeStatus.reasoningEffort ?? null)
          : null,
      supportedReasoningEfforts: config.runtimeStatus?.supportedReasoningEfforts
        ? [...config.runtimeStatus.supportedReasoningEfforts]
        : [...UNIVERSAL_EFFORTS],
      maxSteps:
        config.runtimeStatus && "maxSteps" in config.runtimeStatus
          ? (config.runtimeStatus.maxSteps ?? null)
          : null,
      providerPresets,
      favoriteModels: (config.runtimeStatus?.favoriteModels ?? []).map((item) => ({ ...item })),
      recentModels: (config.runtimeStatus?.recentModels ?? []).map((item) => ({ ...item })),
      profiles: initialProfiles,
    };

    const defaultDeniedPaths = [
      "**/.env",
      "**/.env.*",
      "**/secrets/**",
      "secrets/**",
      "**/*.pem",
      "**/*.key",
      "**/*.p12",
      "**/*.pfx",
      "**/.git/credentials",
    ];
    let policy: SecurityPolicyDto = {
      builtinDefaults: config.securityPolicy?.builtinDefaults
        ? { ...config.securityPolicy.builtinDefaults }
        : {
            fileRead: "allow",
            fileList: "allow",
            fileWrite: "allow",
            fileEdit: "allow",
            terminalExec: "allow",
          },
      customRules: (config.securityPolicy?.customRules ?? []).map((r) => ({ ...r })),
      deniedPathPatterns: [
        ...(config.securityPolicy?.deniedPathPatterns ?? defaultDeniedPaths),
      ],
      defaultDeniedPathPatterns: [
        ...(config.securityPolicy?.defaultDeniedPathPatterns ?? defaultDeniedPaths),
      ],
      enableHighRiskCommandBaseline: true,
    };

    const defaultShellOptions: TerminalShellOptionDto[] =
      status.platform === "windows"
        ? [
            {
              id: "pwsh",
              label: "PowerShell 7",
              syntax: "powerShell",
              available: true,
              path: "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
            },
            {
              id: "windowsPowerShell",
              label: "Windows PowerShell 5.1",
              syntax: "powerShell",
              available: true,
              path: "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
            },
            {
              id: "gitBash",
              label: "Git Bash",
              syntax: "posix",
              available: true,
              path: "C:\\Program Files\\Git\\bin\\bash.exe",
            },
          ]
        : [
            {
              id: "bash",
              label: "bash",
              syntax: "posix",
              available: true,
              path: "/bin/bash",
            },
            {
              id: "zsh",
              label: "zsh",
              syntax: "posix",
              available: true,
              path: "/usr/bin/zsh",
            },
          ];

    function resolveAutoShellOption(options: readonly TerminalShellOptionDto[]): TerminalShellOptionDto | null {
      if (status.platform !== "windows") {
        return {
          id: "sh",
          label: "/bin/sh",
          syntax: "posix",
          available: true,
          path: "/bin/sh",
        };
      }
      const pwsh = options.find((o) => o.id === "pwsh" && o.available);
      if (pwsh) return { ...pwsh };
      const ps51 = options.find((o) => o.id === "windowsPowerShell" && o.available);
      return ps51 ? { ...ps51 } : null;
    }

    const initialShellOptions = (config.terminalShells?.options ?? defaultShellOptions).map((o) => ({
      ...o,
    }));
    let terminalShells: TerminalShellsDto = {
      selected:
        config.terminalShells && "selected" in config.terminalShells
          ? (config.terminalShells.selected ?? null)
          : null,
      effective:
        config.terminalShells && "effective" in config.terminalShells
          ? (config.terminalShells.effective ? { ...config.terminalShells.effective } : null)
          : resolveAutoShellOption(initialShellOptions),
      selectedUnavailable: config.terminalShells?.selectedUnavailable ?? false,
      options: initialShellOptions,
    };

    function cloneTerminalShells(): TerminalShellsDto {
      return {
        selected: terminalShells.selected,
        effective: terminalShells.effective ? { ...terminalShells.effective } : null,
        selectedUnavailable: terminalShells.selectedUnavailable,
        options: terminalShells.options.map((o) => ({ ...o })),
      };
    }

    function convergeModelRefs(
      profiles: readonly ProviderProfileDto[],
      refs: readonly ModelRefDto[],
      limit?: number,
    ): ModelRefDto[] {
      const out: ModelRefDto[] = [];
      const seen = new Set<string>();
      for (const item of refs) {
        if (limit !== undefined && out.length >= limit) break;
        const prof = profiles.find((p) => p.id === item.profileId);
        const valid = Boolean(
          prof && (prof.syncedModels.includes(item.model) || prof.customModels.includes(item.model)),
        );
        const key = `${item.profileId}:${item.model}`;
        if (valid && !seen.has(key)) {
          seen.add(key);
          out.push({ ...item });
        }
      }
      return out;
    }

    function recordRecentModel(
      refs: readonly ModelRefDto[],
      profileId: string,
      model: string,
    ): ModelRefDto[] {
      return [
        { profileId, model },
        ...refs.filter((item) => !(item.profileId === profileId && item.model === model)),
      ].slice(0, 10);
    }

    function cloneStatus(): RuntimeStatusDto {
      return {
        ...status,
        supportedReasoningEfforts: [...status.supportedReasoningEfforts],
        providerPresets: status.providerPresets.map((preset) => ({
          ...preset,
          defaultModels: [...preset.defaultModels],
        })),
        favoriteModels: status.favoriteModels.map((item) => ({ ...item })),
        recentModels: status.recentModels.map((item) => ({ ...item })),
        profiles: status.profiles.map((p) => ({
          ...p,
          ...(p.custom ? { custom: { ...p.custom } } : {}),
          syncedModels: [...p.syncedModels],
          customModels: [...p.customModels],
        })),
      };
    }

    function clonePolicy(): SecurityPolicyDto {
      return {
        builtinDefaults: { ...policy.builtinDefaults },
        customRules: policy.customRules.map((r) => ({ ...r })),
        deniedPathPatterns: [...policy.deniedPathPatterns],
        defaultDeniedPathPatterns: [...policy.defaultDeniedPathPatterns],
        enableHighRiskCommandBaseline: true,
      };
    }

    const sessions = new Map<string, SessionSummaryDto>();
    const sessionMessages = new Map<string, ChatMessageDto[]>();
    for (const s of config.initialSessions ?? []) {
      sessions.set(s.id, { ...s });
      sessionMessages.set(s.id, [...(config.initialMessages?.[s.id] ?? [])]);
    }

    const sendPlans: MockSendPlan[] = [...(config.sendPlans ?? [])];
    const refreshModelsQueue: MockRefreshModelsOutcome[] = [
      ...(config.refreshModelsResponses ?? []),
    ];
    const testModelQueue: MockTestModelOutcome[] = [...(config.testModelResponses ?? [])];
    const dialogPaths: Array<string | null> = [...(config.dialogPaths ?? [])];
    const invalidWorkspaces = new Set<string>(config.invalidWorkspaces ?? []);
    const resolveApprovalOutcomes: MockResolveApprovalOutcome[] = [
      ...(config.resolveApprovalOutcomes ?? []),
    ];
    const callbacks = new Map<number, (packet: ChannelPacket) => void>();
    const channelNextIndex = new Map<number, number>();
    const runs = new Map<string, ActiveMockRun>();
    const pendingApprovalSteps = new Map<string, number>();
    let nextCallbackId = 1;
    let runCounter = 0;
    let sessionCounter = 0;
    let messageCounter = 0;
    let windowMaximized = false;

    function isSessionRunning(sessionId: string): boolean {
      for (const run of runs.values()) {
        if (run.sessionId === sessionId && !run.finished) return true;
      }
      return false;
    }

    function listSortedSessions(): SessionSummaryDto[] {
      return [...sessions.values()]
        .map((s) => ({ ...s, isActive: s.isActive || isSessionRunning(s.id) }))
        .sort(
          (a, b) =>
            b.updatedAtMs - a.updatedAtMs ||
            b.createdAtMs - a.createdAtMs ||
            a.id.localeCompare(b.id),
        );
    }

    function pushPacket(channelId: number, packet: Omit<ChannelPacket, "index">): void {
      const cb = callbacks.get(channelId);
      if (!cb) return;
      const index = channelNextIndex.get(channelId) ?? 0;
      channelNextIndex.set(channelId, index + 1);
      cb({ index, ...packet });
    }

    function sendEnvelope(run: ActiveMockRun, envelope: ChatStreamEnvelope): void {
      if (envelope.type === "text_delta") {
        run.assistantText += envelope.delta;
        run.lastStepIndex = envelope.stepIndex;
        run.lastStepFinished = false;
      } else if (
        envelope.type === "step_started" ||
        envelope.type === "model_progress" ||
        envelope.type === "model_finished" ||
        envelope.type === "thinking_delta" ||
        envelope.type === "redacted_thinking" ||
        envelope.type === "tool_call_started" ||
        envelope.type === "tool_output_delta" ||
        envelope.type === "tool_call_finished"
      ) {
        run.lastStepIndex = envelope.stepIndex;
        run.lastStepFinished = false;
      } else if (envelope.type === "approval_requested") {
        pendingApprovalSteps.set(`${run.runId}:${envelope.toolUseId}`, envelope.stepIndex);
        run.lastStepIndex = envelope.stepIndex;
        run.lastStepFinished = false;
      } else if (envelope.type === "approval_resolved") {
        pendingApprovalSteps.delete(`${run.runId}:${envelope.toolUseId}`);
      } else if (envelope.type === "step_finished") {
        run.lastStepIndex = envelope.stepIndex;
        run.lastStepFinished = true;
      }
      pushPacket(run.channelId, { message: envelope });
    }

    function concludeRun(run: ActiveMockRun, outcome: RunFinishedOutcome, error?: IpcError): void {
      if (run.finished) return;
      run.finished = true;
      for (const timer of run.timers) {
        window.clearTimeout(timer);
      }
      run.timers.length = 0;
      const finishedAtMs = Date.now();
      if (run.assistantText.length > 0 && sessions.has(run.sessionId)) {
        const list = sessionMessages.get(run.sessionId) ?? [];
        list.push({
          id: `mock-asst-${++messageCounter}`,
          role: "assistant",
          content: run.assistantText,
          createdAtMs: finishedAtMs,
          status: outcome,
        });
        sessionMessages.set(run.sessionId, list);
        const existing = sessions.get(run.sessionId);
        if (existing) {
          sessions.set(run.sessionId, {
            ...existing,
            updatedAtMs: Math.max(existing.updatedAtMs, finishedAtMs),
          });
        }
      }
      sendEnvelope(run, {
        sessionId: run.sessionId,
        runId: run.runId,
        seq: run.seq++,
        type: "run_finished",
        outcome,
        usage: { inputTokens: 16, outputTokens: 24 },
        finishedAtMs,
        ...(error ? { error } : {}),
      });
      pushPacket(run.channelId, { end: true });
    }

    function validateBaseUrl(raw: string): IpcError | null {
      let parsed: URL;
      try {
        parsed = new URL(raw);
      } catch {
        return { code: "INVALID_INPUT", message: "baseUrl 格式无效", retryable: false };
      }
      if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
        return {
          code: "INVALID_INPUT",
          message: "baseUrl 仅允许 http:// 或 https:// 协议",
          retryable: false,
        };
      }
      if (!parsed.hostname) {
        return { code: "INVALID_INPUT", message: "baseUrl 缺少有效主机名", retryable: false };
      }
      if (parsed.username || parsed.password) {
        return { code: "INVALID_INPUT", message: "baseUrl 不允许内嵌凭据", retryable: false };
      }
      return null;
    }

    function hasControlChar(text: string): boolean {
      for (const ch of text) {
        const code = ch.codePointAt(0) ?? 0;
        if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) return true;
      }
      return false;
    }

    function validateMockWorkspace(raw: string): IpcError | null {
      const trimmed = raw.trim();
      if (!trimmed || trimmed.includes("\0") || hasControlChar(trimmed)) {
        return {
          code: "INVALID_WORKSPACE",
          message: "工作区路径无效或包含非法字符",
          retryable: false,
        };
      }
      const isAbsolute =
        trimmed.startsWith("/") || /^[A-Za-z]:[\\/]/.test(trimmed);
      if (!isAbsolute || trimmed.startsWith("\\\\") || trimmed.startsWith("//")) {
        return {
          code: "INVALID_WORKSPACE",
          message: `工作区路径必须为本地绝对目录：${trimmed}`,
          retryable: false,
        };
      }
      if (invalidWorkspaces.has(trimmed)) {
        return {
          code: "INVALID_WORKSPACE",
          message: `工作区目录不存在或不可访问：${trimmed}`,
          retryable: false,
        };
      }
      return null;
    }

    function parseChannelId(raw: unknown): number {
      const serialized =
        typeof raw === "string"
          ? raw
          : raw && typeof raw === "object" && "toJSON" in raw && typeof raw.toJSON === "function"
            ? String(raw.toJSON())
            : "";
      const match = /^__CHANNEL__:(\d+)$/.exec(serialized);
      if (!match?.[1]) {
        throw new Error(`send_message 缺少有效 Channel 参数：${serialized}`);
      }
      return Number(match[1]);
    }

    win.__ZACH_E2E_CONTROL__ = {
      emit(runId, envelope) {
        const run = runs.get(runId);
        if (!run) return;
        sendEnvelope(run, envelope);
      },
      finish(runId, outcome, error) {
        const run = runs.get(runId);
        if (!run) return;
        concludeRun(run, outcome, error);
      },
    };

    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      transformCallback(cb) {
        const id = nextCallbackId++;
        if (cb) callbacks.set(id, cb);
        channelNextIndex.set(id, 0);
        return id;
      },
      unregisterCallback(id) {
        callbacks.delete(id);
        channelNextIndex.delete(id);
      },
      invoke(cmd: string, args: Record<string, unknown> = {}): Promise<unknown> {
        calls.push(cmd);
        let safeArgs: unknown;
        try {
          safeArgs = JSON.parse(JSON.stringify(args));
        } catch {
          safeArgs = args;
        }
        detailedCalls.push({ cmd, args: safeArgs });

        if (cmd === "plugin:window|is_maximized") {
          return Promise.resolve(windowMaximized);
        }
        if (cmd === "plugin:window|toggle_maximize" || cmd === "plugin:window|internal_toggle_maximize") {
          windowMaximized = !windowMaximized;
          return Promise.resolve(undefined);
        }
        if (cmd.startsWith("plugin:window|")) {
          return Promise.resolve(undefined);
        }

        if (cmd === "plugin:dialog|open") {
          return Promise.resolve(dialogPaths.length > 0 ? (dialogPaths.shift() ?? null) : null);
        }

        // opener 插件替身：模拟 capabilities/default.json 大小写敏感的 https://* 与 http://* scope，
        // 真实 glob 匹配与系统浏览器拉起只能在桌面端验证。
        if (cmd === "plugin:opener|open_url") {
          const rawUrl = (args as { url?: unknown } | undefined)?.url;
          if (typeof rawUrl !== "string" || !/^https?:\/\//.test(rawUrl)) {
            return Promise.reject(new Error(`url not allowed on the configured scope: ${String(rawUrl)}`));
          }
          return Promise.resolve(undefined);
        }

        switch (cmd) {
          case "app_info":
            return appInfoOutcome.ok
              ? Promise.resolve(appInfoOutcome.value)
              : Promise.reject(appInfoOutcome.error);

          case "get_runtime_status":
            return Promise.resolve(cloneStatus());

          case "get_terminal_shells":
            return Promise.resolve(cloneTerminalShells());

          case "set_terminal_shell": {
            const input = args.input as SetTerminalShellInput | undefined;
            if (!input || !("shell" in input)) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "缺少 shell 参数",
                retryable: false,
              });
            }
            if (input.shell === null) {
              terminalShells = {
                ...terminalShells,
                selected: null,
                effective: resolveAutoShellOption(terminalShells.options),
                selectedUnavailable: false,
              };
              return Promise.resolve(cloneTerminalShells());
            }
            const matched = terminalShells.options.find(
              (o) => o.id === input.shell && o.available,
            );
            if (!matched) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `终端 shell \`${input.shell}\` 不可用或不适用于当前操作系统`,
                retryable: false,
              });
            }
            terminalShells = {
              ...terminalShells,
              selected: input.shell,
              effective: { ...matched },
              selectedUnavailable: false,
            };
            return Promise.resolve(cloneTerminalShells());
          }

          case "get_security_policy":
            return Promise.resolve(clonePolicy());

          case "save_security_policy": {
            const raw = args.input as (SaveSecurityPolicyInput & Record<string, unknown>) | undefined;
            if (!raw) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "缺少 input 参数",
                retryable: false,
              });
            }
            if ("enableHighRiskCommandBaseline" in raw) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "不允许通过 IPC 修改高危命令拒绝基线",
                retryable: false,
              });
            }
            policy = {
              ...policy,
              builtinDefaults: { ...raw.builtinDefaults },
              customRules: raw.customRules.map((r) => ({ ...r })),
              deniedPathPatterns: [...raw.deniedPathPatterns],
              enableHighRiskCommandBaseline: true,
            };
            return Promise.resolve(clonePolicy());
          }

          case "list_sessions":
            return Promise.resolve(listSortedSessions());

          case "get_session_detail": {
            const input = args.input as SessionIdInput | undefined;
            if (!input || !input.sessionId.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "sessionId 不能为空",
                retryable: false,
              });
            }
            const found = sessions.get(input.sessionId);
            if (!found) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `会话 \`${input.sessionId}\` 不存在`,
                retryable: false,
              });
            }
            const active = isSessionRunning(found.id);
            return Promise.resolve({
              session: { ...found, isActive: active },
              messages: [...(sessionMessages.get(found.id) ?? [])],
              isActive: active,
            });
          }

          case "rename_session": {
            const input = args.input as RenameSessionInput | undefined;
            if (!input || !input.sessionId.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "sessionId 不能为空",
                retryable: false,
              });
            }
            const trimmed = input.title.trim();
            if (!trimmed) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "会话标题不能为空",
                retryable: false,
              });
            }
            if (Array.from(trimmed).length > 120) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "会话标题不能超过 120 个字符",
                retryable: false,
              });
            }
            if (hasControlChar(trimmed)) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "会话标题不能包含控制字符",
                retryable: false,
              });
            }
            const found = sessions.get(input.sessionId);
            if (!found) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `会话 \`${input.sessionId}\` 不存在`,
                retryable: false,
              });
            }
            const updated: SessionSummaryDto = {
              ...found,
              title: trimmed,
              isActive: isSessionRunning(found.id),
            };
            sessions.set(found.id, updated);
            return Promise.resolve(updated);
          }

          case "delete_session": {
            const input = args.input as SessionIdInput | undefined;
            if (!input || !input.sessionId.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "sessionId 不能为空",
                retryable: false,
              });
            }
            if (isSessionRunning(input.sessionId)) {
              return Promise.reject({
                code: "RUN_ALREADY_ACTIVE",
                message: "会话正在生成中，无法删除",
                retryable: false,
              });
            }
            const deleted = sessions.delete(input.sessionId);
            sessionMessages.delete(input.sessionId);
            return Promise.resolve({ deleted });
          }

          case "save_provider_profile": {
            const input = args.input as SaveProviderProfileInput | undefined;
            if (!input) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "缺少 input 参数",
                retryable: false,
              });
            }
            if (!input.id.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "profile id 不能为空",
                retryable: false,
              });
            }
            if (!input.name.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "配置名称不能为空",
                retryable: false,
              });
            }

            let resolvedProtocol: ProtocolKind;
            let resolvedBaseUrl: string;
            let resolvedSupportsListing: boolean;
            if (input.preset === "custom") {
              if (!input.custom) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "preset 为 custom 时必须提供 custom 连接配置",
                  retryable: false,
                });
              }
              const urlErr = validateBaseUrl(input.custom.baseUrl);
              if (urlErr) return Promise.reject(urlErr);
              resolvedProtocol = input.custom.protocol;
              resolvedBaseUrl = input.custom.baseUrl.trim().replace(/\/+$/, "");
              resolvedSupportsListing = true;
            } else {
              if (input.custom !== undefined) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "使用内置服务商预设时不能传入 custom 连接配置",
                  retryable: false,
                });
              }
              const matchedPreset = status.providerPresets.find((p) => p.id === input.preset);
              if (!matchedPreset) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: `未知的服务商预设：${input.preset}`,
                  retryable: false,
                });
              }
              resolvedProtocol = matchedPreset.protocol;
              resolvedBaseUrl = matchedPreset.baseUrl;
              resolvedSupportsListing = matchedPreset.supportsModelListing;
            }

            const hasApiKey = input.apiKey !== undefined && input.apiKey !== null;
            if (hasApiKey && input.apiKey?.trim() === "") {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "apiKey 不能为空白字符串",
                retryable: false,
              });
            }
            if (hasApiKey && input.clearApiKey) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "不能同时设置 apiKey 与 clearApiKey",
                retryable: false,
              });
            }

            const existingIdx = status.profiles.findIndex((p) => p.id === input.id.trim());
            const existingProfile = existingIdx >= 0 ? status.profiles[existingIdx] : undefined;
            if (existingProfile && existingProfile.preset !== input.preset) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "已有连接配置不允许变更服务商预设，请新建连接配置",
                retryable: false,
              });
            }
            const prevConfigured = existingProfile?.apiKeyConfigured ?? false;
            const nextProfile: ProviderProfileDto = {
              id: input.id.trim(),
              name: input.name.trim(),
              preset: input.preset,
              protocol: resolvedProtocol,
              baseUrl: resolvedBaseUrl,
              ...(input.preset === "custom" && input.custom
                ? { custom: { ...input.custom, baseUrl: resolvedBaseUrl } }
                : {}),
              maxOutputTokens:
                resolvedProtocol === "anthropic_messages" ? (input.maxOutputTokens ?? null) : null,
              syncedModels: [...input.syncedModels],
              customModels: [...input.customModels],
              supportsModelListing: resolvedSupportsListing,
              apiKeyConfigured: input.clearApiKey
                ? false
                : hasApiKey
                  ? true
                  : prevConfigured,
            };

            const nextProfiles = [...status.profiles];
            if (existingIdx >= 0) {
              nextProfiles[existingIdx] = nextProfile;
            } else {
              nextProfiles.push(nextProfile);
            }
            const available = [...nextProfile.syncedModels, ...nextProfile.customModels];
            let nextActiveProfileId = status.activeProfileId;
            let nextActiveModel = status.activeModel;
            if (input.activate || nextActiveProfileId === null) {
              nextActiveProfileId = nextProfile.id;
            }
            if (nextActiveProfileId === nextProfile.id) {
              nextActiveModel =
                input.preferredModel && available.includes(input.preferredModel)
                  ? input.preferredModel
                  : nextActiveModel && available.includes(nextActiveModel)
                    ? nextActiveModel
                    : (available[0] ?? null);
            }
            status = {
              ...status,
              profiles: nextProfiles,
              activeProfileId: nextActiveProfileId,
              activeModel: nextActiveModel,
              favoriteModels: convergeModelRefs(nextProfiles, status.favoriteModels),
              recentModels: convergeModelRefs(nextProfiles, status.recentModels, 10),
            };
            return Promise.resolve(cloneStatus());
          }

          case "delete_provider_profile": {
            const input = args.input as DeleteProviderProfileInput | undefined;
            if (!input || !input.profileId.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "profileId 不能为空",
                retryable: false,
              });
            }
            const exists = status.profiles.some((p) => p.id === input.profileId);
            if (!exists) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `连接配置 \`${input.profileId}\` 不存在`,
                retryable: false,
              });
            }
            const nextProfiles = status.profiles.filter((p) => p.id !== input.profileId);
            let nextActiveProfileId = status.activeProfileId;
            let nextActiveModel = status.activeModel;
            if (nextActiveProfileId === input.profileId) {
              const fallback = nextProfiles[0] ?? null;
              nextActiveProfileId = fallback?.id ?? null;
              nextActiveModel = fallback
                ? (fallback.syncedModels[0] ?? fallback.customModels[0] ?? null)
                : null;
            }
            status = {
              ...status,
              profiles: nextProfiles,
              activeProfileId: nextActiveProfileId,
              activeModel: nextActiveModel,
              favoriteModels: convergeModelRefs(nextProfiles, status.favoriteModels),
              recentModels: convergeModelRefs(nextProfiles, status.recentModels, 10),
            };
            return Promise.resolve(cloneStatus());
          }

          case "set_active_model": {
            const input = args.input as SetActiveModelInput | undefined;
            if (!input || !input.profileId.trim() || !input.model.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "profileId 与 model 不能为空",
                retryable: false,
              });
            }
            const profile = status.profiles.find((p) => p.id === input.profileId);
            if (!profile) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `连接配置 \`${input.profileId}\` 不存在`,
                retryable: false,
              });
            }
            const available = [...profile.syncedModels, ...profile.customModels];
            if (!available.includes(input.model.trim())) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `模型 \`${input.model}\` 不在配置可用列表中`,
                retryable: false,
              });
            }
            const nextModel = input.model.trim();
            status = {
              ...status,
              activeProfileId: profile.id,
              activeModel: nextModel,
            };
            return Promise.resolve(cloneStatus());
          }

          case "set_model_favorite": {
            const input = args.input as SetModelFavoriteInput | undefined;
            if (!input || !input.profileId.trim() || !input.model.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "profileId 与 model 不能为空",
                retryable: false,
              });
            }
            const profile = status.profiles.find((p) => p.id === input.profileId);
            if (!profile) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `连接配置 \`${input.profileId}\` 不存在`,
                retryable: false,
              });
            }
            const model = input.model.trim();
            const available = [...profile.syncedModels, ...profile.customModels];
            if (!available.includes(model)) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `模型 \`${model}\` 不在配置可用列表中`,
                retryable: false,
              });
            }
            const nextFavorites = input.favorite
              ? status.favoriteModels.some(
                  (item) => item.profileId === profile.id && item.model === model,
                )
                ? status.favoriteModels
                : [...status.favoriteModels, { profileId: profile.id, model }]
              : status.favoriteModels.filter(
                  (item) => !(item.profileId === profile.id && item.model === model),
                );
            status = {
              ...status,
              favoriteModels: convergeModelRefs(status.profiles, nextFavorites),
            };
            return Promise.resolve(cloneStatus());
          }

          case "set_reasoning_effort": {
            const input = args.input as SetReasoningEffortInput | undefined;
            if (!input) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "缺少 input 参数",
                retryable: false,
              });
            }
            if (input.effort !== null && !status.supportedReasoningEfforts.includes(input.effort)) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `全局思考强度不支持 \`${input.effort}\``,
                retryable: false,
              });
            }
            status = {
              ...status,
              reasoningEffort: input.effort,
            };
            return Promise.resolve(cloneStatus());
          }

          case "set_max_steps": {
            const input = args.input as SetMaxStepsInput | undefined;
            if (!input) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "缺少 input 参数",
                retryable: false,
              });
            }
            if (
              input.maxSteps !== null &&
              (!Number.isInteger(input.maxSteps) || input.maxSteps < 1 || input.maxSteps > 1000)
            ) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "单轮最大步数须为 1 到 1000 之间的整数",
                retryable: false,
              });
            }
            status = {
              ...status,
              maxSteps: input.maxSteps,
            };
            return Promise.resolve(cloneStatus());
          }

          case "sync_provider_models": {
            const input = args.input as SyncProviderModelsInput | undefined;
            if (!input) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "缺少 input 参数",
                retryable: false,
              });
            }
            let resolvedProtocol: ProtocolKind;
            let resolvedBaseUrl: string;
            let resolvedSupportsListing: boolean;
            if (input.preset === "custom") {
              if (!input.custom) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "preset 为 custom 时必须提供 custom 连接配置",
                  retryable: false,
                });
              }
              const urlErr = validateBaseUrl(input.custom.baseUrl);
              if (urlErr) return Promise.reject(urlErr);
              resolvedProtocol = input.custom.protocol;
              resolvedBaseUrl = input.custom.baseUrl.trim().replace(/\/+$/, "");
              resolvedSupportsListing = true;
            } else {
              if (input.custom !== undefined) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "使用内置服务商预设时不能传入 custom 连接配置",
                  retryable: false,
                });
              }
              const matchedPreset = status.providerPresets.find((p) => p.id === input.preset);
              if (!matchedPreset) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: `未知的服务商预设：${input.preset}`,
                  retryable: false,
                });
              }
              resolvedProtocol = matchedPreset.protocol;
              resolvedBaseUrl = matchedPreset.baseUrl;
              resolvedSupportsListing = matchedPreset.supportsModelListing;
            }
            if (!resolvedSupportsListing) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "当前服务商预设不支持自动拉取模型列表",
                retryable: false,
              });
            }
            const hasKey = input.apiKey !== undefined && input.apiKey !== null;
            if (hasKey) {
              if (input.apiKey?.trim() === "") {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "apiKey 不能为空白字符串",
                  retryable: false,
                });
              }
            } else {
              const saved = status.profiles.find((p) => p.id === input.profileId);
              if (!saved) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "未提供临时 API 密钥时必须指向已保存的连接配置",
                  retryable: false,
                });
              }
              if (
                saved.preset !== input.preset ||
                saved.protocol !== resolvedProtocol ||
                saved.baseUrl !== resolvedBaseUrl
              ) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "修改连接配置后同步模型必须提供新的 API 密钥",
                  retryable: false,
                });
              }
              if (!saved.apiKeyConfigured) {
                return Promise.reject({
                  code: "MISSING_API_KEY",
                  message: `配置「${saved.name}」尚未配置 API 密钥`,
                  retryable: false,
                });
              }
            }
            if (config.syncModelsResponse && !Array.isArray(config.syncModelsResponse)) {
              return Promise.reject(config.syncModelsResponse);
            }
            return Promise.resolve({
              models: Array.isArray(config.syncModelsResponse)
                ? [...config.syncModelsResponse]
                : ["claude-sonnet-4-5", "claude-opus-4-1"],
            });
          }

          case "refresh_provider_models": {
            const input = args.input as RefreshProviderModelsInput | undefined;
            if (!input || typeof input.profileId !== "string" || !input.profileId.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "profileId 不能为空",
                retryable: false,
              });
            }
            const saved = status.profiles.find((p) => p.id === input.profileId);
            if (!saved) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `连接配置 \`${input.profileId}\` 不存在`,
                retryable: false,
              });
            }
            if (!saved.supportsModelListing) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "当前服务商预设不支持自动拉取模型列表",
                retryable: false,
              });
            }
            if (!saved.apiKeyConfigured) {
              return Promise.reject({
                code: "MISSING_API_KEY",
                message: `连接配置 \`${saved.name}\` 尚未配置 API 密钥`,
                retryable: false,
              });
            }

            const snapshotPreset = saved.preset;
            const snapshotProtocol = saved.protocol;
            const snapshotBaseUrl = saved.baseUrl;
            const nextOutcome: MockRefreshModelsOutcome =
              refreshModelsQueue.shift() ??
              config.refreshModelsResponse ??
              ["claude-sonnet-4-5", "claude-opus-4-1"];

            let refreshError: IpcError | undefined;
            let refreshModels: string[] = ["claude-sonnet-4-5", "claude-opus-4-1"];
            let delayMs = 0;
            if (Array.isArray(nextOutcome)) {
              refreshModels = [...nextOutcome];
            } else if (
              "code" in nextOutcome &&
              "message" in nextOutcome &&
              "retryable" in nextOutcome
            ) {
              refreshError = nextOutcome;
            } else {
              refreshError = nextOutcome.error;
              if (nextOutcome.models !== undefined) {
                refreshModels = [...nextOutcome.models];
              }
              delayMs = nextOutcome.delayMs ?? 0;
            }

            const finishRefresh = (): Promise<RuntimeStatusDto> => {
              if (refreshError) {
                return Promise.reject(refreshError);
              }
              const currentIdx = status.profiles.findIndex((p) => p.id === input.profileId);
              const current = currentIdx >= 0 ? status.profiles[currentIdx] : undefined;
              if (
                !current ||
                current.preset !== snapshotPreset ||
                current.protocol !== snapshotProtocol ||
                current.baseUrl !== snapshotBaseUrl
              ) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "连接配置在同步期间已变更，请重试",
                  retryable: false,
                });
              }

              const dedupedSynced: string[] = [];
              const seen = new Set<string>();
              for (const rawModel of refreshModels) {
                const normalized = rawModel.trim();
                if (normalized && !seen.has(normalized)) {
                  seen.add(normalized);
                  dedupedSynced.push(normalized);
                }
              }
              const available = [...dedupedSynced, ...current.customModels];
              const availableSet = new Set(available);
              const updatedProfile: ProviderProfileDto = {
                ...current,
                syncedModels: dedupedSynced,
              };
              const nextProfiles = [...status.profiles];
              nextProfiles[currentIdx] = updatedProfile;

              let nextActiveModel = status.activeModel;
              if (status.activeProfileId === current.id) {
                if (!nextActiveModel || !availableSet.has(nextActiveModel)) {
                  nextActiveModel = available[0] ?? null;
                }
              }
              status = {
                ...status,
                profiles: nextProfiles,
                activeModel: nextActiveModel,
                favoriteModels: convergeModelRefs(nextProfiles, status.favoriteModels),
                recentModels: convergeModelRefs(nextProfiles, status.recentModels, 10),
              };
              return Promise.resolve(cloneStatus());
            };

            if (delayMs > 0) {
              return new Promise<RuntimeStatusDto>((resolve, reject) => {
                window.setTimeout(() => {
                  finishRefresh().then(resolve, reject);
                }, delayMs);
              });
            }
            return finishRefresh();
          }

          case "test_provider_model": {
            const input = args.input as TestProviderModelInput | undefined;
            const model = typeof input?.model === "string" ? input.model.trim() : "";
            if (!input || !model) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "模型名不能为空",
                retryable: false,
              });
            }
            let resolvedProtocol: ProtocolKind;
            let resolvedBaseUrl: string;
            if (input.preset === "custom") {
              if (!input.custom) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "preset 为 custom 时必须提供 custom 连接配置",
                  retryable: false,
                });
              }
              const urlErr = validateBaseUrl(input.custom.baseUrl);
              if (urlErr) return Promise.reject(urlErr);
              resolvedProtocol = input.custom.protocol;
              resolvedBaseUrl = input.custom.baseUrl.trim().replace(/\/+$/, "");
            } else {
              if (input.custom !== undefined) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "使用内置服务商预设时不能传入 custom 连接配置",
                  retryable: false,
                });
              }
              const matchedPreset = status.providerPresets.find((p) => p.id === input.preset);
              if (!matchedPreset) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: `未知的服务商预设：${input.preset}`,
                  retryable: false,
                });
              }
              resolvedProtocol = matchedPreset.protocol;
              resolvedBaseUrl = matchedPreset.baseUrl;
            }
            const hasKey = input.apiKey !== undefined && input.apiKey !== null;
            if (hasKey) {
              if (!input.apiKey?.trim()) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "API Key 不能为空或纯空白",
                  retryable: false,
                });
              }
            } else {
              const saved = input.profileId
                ? status.profiles.find((p) => p.id === input.profileId)
                : undefined;
              if (!saved) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message: "连接配置不存在",
                  retryable: false,
                });
              }
              if (
                saved.preset !== input.preset ||
                saved.protocol !== resolvedProtocol ||
                saved.baseUrl !== resolvedBaseUrl
              ) {
                return Promise.reject({
                  code: "INVALID_INPUT",
                  message:
                    "修改服务商预设、协议或 Base URL 后须重新输入 API Key 或先保存配置，不允许跨地址复用已存密钥",
                  retryable: false,
                });
              }
              if (!saved.apiKeyConfigured) {
                return Promise.reject({
                  code: "MISSING_API_KEY",
                  message: `连接配置 \`${saved.name}\` 尚未配置 API 密钥`,
                  retryable: false,
                });
              }
            }

            const nextOutcome: MockTestModelOutcome =
              testModelQueue.shift() ?? config.testModelResponse ?? { latencyMs: 186 };
            let testError: IpcError | undefined;
            let latencyMs = 186;
            let delayMs = 0;
            if ("code" in nextOutcome && "message" in nextOutcome && "retryable" in nextOutcome) {
              testError = nextOutcome;
            } else {
              testError = nextOutcome.error;
              if (nextOutcome.latencyMs !== undefined) {
                latencyMs = nextOutcome.latencyMs;
              }
              delayMs = nextOutcome.delayMs ?? 0;
            }

            const finishTest = (): Promise<TestProviderModelResult> => {
              if (testError) {
                return Promise.reject(testError);
              }
              return Promise.resolve({ model, latencyMs });
            };

            if (delayMs > 0) {
              return new Promise<TestProviderModelResult>((resolve, reject) => {
                window.setTimeout(() => {
                  finishTest().then(resolve, reject);
                }, delayMs);
              });
            }
            return finishTest();
          }

          case "set_session_workspace": {
            const input = args.input as SetSessionWorkspaceInput | undefined;
            if (!input || !input.sessionId.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "sessionId 不能为空",
                retryable: false,
              });
            }
            if (isSessionRunning(input.sessionId)) {
              return Promise.reject({
                code: "RUN_ALREADY_ACTIVE",
                message: "会话正在生成中，无法修改工作区绑定",
                retryable: false,
              });
            }
            const found = sessions.get(input.sessionId);
            if (!found) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `会话 \`${input.sessionId}\` 不存在`,
                retryable: false,
              });
            }
            let nextWorkspace: string | undefined;
            if (input.workspaceRoot !== null && input.workspaceRoot !== undefined) {
              const wsErr = validateMockWorkspace(input.workspaceRoot);
              if (wsErr) return Promise.reject(wsErr);
              nextWorkspace = input.workspaceRoot.trim();
            }
            // ADR-0012 第 3 节：更新工作区绑定不改变 updatedAtMs。
            const updated: SessionSummaryDto = {
              id: found.id,
              title: found.title,
              ...(found.model !== undefined ? { model: found.model } : {}),
              ...(nextWorkspace !== undefined ? { workspaceRoot: nextWorkspace } : {}),
              createdAtMs: found.createdAtMs,
              updatedAtMs: found.updatedAtMs,
              isActive: isSessionRunning(found.id),
            };
            sessions.set(found.id, updated);
            return Promise.resolve(updated);
          }

          case "resolve_approval": {
            const input = args.input as ResolveApprovalInput | undefined;
            if (
              !input ||
              !input.sessionId.trim() ||
              !input.runId.trim() ||
              !input.toolUseId.trim()
            ) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "审批决议参数不完整",
                retryable: false,
              });
            }
            const planned = resolveApprovalOutcomes.shift();
            if (planned?.error) {
              return Promise.reject(planned.error);
            }
            const run = runs.get(input.runId);
            const activeMatch = run !== undefined && run.sessionId === input.sessionId && !run.finished;
            const resolved = planned?.resolved ?? activeMatch;
            if (resolved && activeMatch && planned?.autoEmit !== false) {
              const approved = input.decision !== "deny";
              const resolvedReason =
                planned?.reason ?? (approved ? undefined : "用户拒绝了本次工具调用");
              const approvalKey = `${run.runId}:${input.toolUseId}`;
              const matchedStepIndex = pendingApprovalSteps.get(approvalKey) ?? 0;
              pendingApprovalSteps.delete(approvalKey);
              sendEnvelope(run, {
                sessionId: run.sessionId,
                runId: run.runId,
                seq: run.seq++,
                type: "approval_resolved",
                stepIndex: matchedStepIndex,
                toolUseId: input.toolUseId,
                approved,
                ...(resolvedReason !== undefined ? { reason: resolvedReason } : {}),
              });
            }
            return Promise.resolve({ resolved });
          }

          case "send_message": {
            const input = args.input as SendMessageInput | undefined;
            if (!input || !input.content.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "消息内容不能为空",
                retryable: false,
              });
            }
            const activeProfile =
              status.profiles.find((p) => p.id === status.activeProfileId) ?? null;
            if (!activeProfile || !status.activeModel) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "尚未配置激活的模型连接",
                retryable: false,
              });
            }
            if (!activeProfile.apiKeyConfigured) {
              return Promise.reject({
                code: "MISSING_API_KEY",
                message: `未配置「${activeProfile.name}」的 API Key`,
                retryable: false,
              });
            }
            const plan = sendPlans.shift() ?? {
              kind: "stream" as const,
              chunks: [{ delayMs: 20, delta: `已收到：${input.content}` }],
            };
            if (plan.kind === "reject") {
              return Promise.reject(plan.error);
            }

            const channelId = parseChannelId(args.onEvent);
            const sessionId = input.sessionId ?? plan.sessionId ?? `sess-${++sessionCounter}`;
            if (isSessionRunning(sessionId)) {
              return Promise.reject({
                code: "RUN_ALREADY_ACTIVE",
                message: `会话 \`${sessionId}\` 已有正在进行的运行`,
                retryable: false,
              });
            }

            let effectiveWorkspaceRoot: string | undefined;
            if (input.sessionId) {
              const existing = sessions.get(sessionId);
              if (existing?.workspaceRoot) {
                const wsErr = validateMockWorkspace(existing.workspaceRoot);
                if (wsErr) return Promise.reject(wsErr);
                effectiveWorkspaceRoot = existing.workspaceRoot;
              }
            } else if (input.workspaceRoot !== undefined && input.workspaceRoot !== null) {
              const wsErr = validateMockWorkspace(input.workspaceRoot);
              if (wsErr) return Promise.reject(wsErr);
              effectiveWorkspaceRoot = input.workspaceRoot.trim();
            }

            const now = Date.now();
            if (!sessions.has(sessionId)) {
              const firstLine = input.content.trim().split(/\r?\n/)[0]?.trim() ?? "";
              sessions.set(sessionId, {
                id: sessionId,
                title: Array.from(firstLine).slice(0, 48).join("") || "新对话",
                model: status.activeModel,
                ...(effectiveWorkspaceRoot !== undefined
                  ? { workspaceRoot: effectiveWorkspaceRoot }
                  : {}),
                createdAtMs: now,
                updatedAtMs: now,
                // 运行态由 isSessionRunning(sessionId) 动态派生，避免结束时残留静态 true。
                isActive: false,
              });
              sessionMessages.set(sessionId, []);
            } else {
              const existing = sessions.get(sessionId);
              if (existing) {
                sessions.set(sessionId, {
                  ...existing,
                  updatedAtMs: Math.max(existing.updatedAtMs, now),
                });
              }
            }
            const history = sessionMessages.get(sessionId) ?? [];
            const committedUserId = `mock-user-${++messageCounter}`;
            const turnSeq = history.length;
            history.push({
              id: committedUserId,
              role: "user",
              content: input.content,
              createdAtMs: now,
            });
            sessionMessages.set(sessionId, history);

            const runId = plan.runId ?? `run-${++runCounter}`;
            const run: ActiveMockRun = {
              sessionId,
              runId,
              channelId,
              seq: 0,
              finished: false,
              assistantText: "",
              lastStepIndex: 0,
              lastStepFinished: false,
              timers: [],
            };
            runs.set(runId, run);
            status = {
              ...status,
              recentModels: recordRecentModel(status.recentModels, activeProfile.id, status.activeModel),
            };

            let elapsed = 0;
            const startTimer = window.setTimeout(() => {
              if (run.finished) return;
              sendEnvelope(run, {
                sessionId,
                runId,
                seq: run.seq++,
                type: "run_started",
              });
              sendEnvelope(run, {
                sessionId,
                runId,
                seq: run.seq++,
                type: "user_message_committed",
                messageId: committedUserId,
                turnSeq,
                createdAtMs: now,
              });
              sendEnvelope(run, {
                sessionId,
                runId,
                seq: run.seq++,
                type: "step_started",
                stepIndex: 0,
                ...(status.activeModel ? { model: status.activeModel } : {}),
              });
            }, 0);
            run.timers.push(startTimer);

            for (const chunk of plan.chunks) {
              elapsed += chunk.delayMs ?? 15;
              const timer = window.setTimeout(() => {
                if (run.finished) return;
                if (chunk.thinking !== undefined) {
                  sendEnvelope(run, {
                    sessionId,
                    runId,
                    seq: run.seq++,
                    type: "thinking_delta",
                    stepIndex: 0,
                    blockIndex: 0,
                    delta: chunk.thinking,
                  });
                }
                if (chunk.delta !== undefined) {
                  sendEnvelope(run, {
                    sessionId,
                    runId,
                    seq: run.seq++,
                    type: "text_delta",
                    stepIndex: 0,
                    blockIndex: 0,
                    delta: chunk.delta,
                  });
                }
                if (chunk.event !== undefined) {
                  sendEnvelope(run, {
                    sessionId,
                    runId,
                    seq: run.seq++,
                    ...chunk.event,
                  });
                }
              }, elapsed);
              run.timers.push(timer);
            }

            if (!plan.holdOpen) {
              const finishTimer = window.setTimeout(() => {
                if (run.finished) return;
                if (!run.lastStepFinished) {
                  sendEnvelope(run, {
                    sessionId,
                    runId,
                    seq: run.seq++,
                    type: "step_finished",
                    stepIndex: run.lastStepIndex,
                    durationMs: elapsed + 15,
                    usage: { inputTokens: 12, outputTokens: plan.chunks.length },
                    stopReason: { kind: "end_turn" },
                    model: status.activeModel ?? "claude-sonnet-4-5",
                  });
                }
                concludeRun(run, plan.outcome ?? "completed", plan.error);
              }, elapsed + 15);
              run.timers.push(finishTimer);
            }

            return Promise.resolve({
              sessionId,
              runId,
              ...(effectiveWorkspaceRoot !== undefined
                ? { workspaceRoot: effectiveWorkspaceRoot }
                : {}),
            });
          }

          case "cancel_run": {
            const input = args.input as CancelRunInput | undefined;
            if (!input) return Promise.resolve({ accepted: false });
            for (const run of runs.values()) {
              const matchSession = run.sessionId === input.sessionId;
              const matchRun = !input.runId || run.runId === input.runId;
              if (matchSession && matchRun && !run.finished) {
                concludeRun(run, "cancelled");
                return Promise.resolve({ accepted: true });
              }
            }
            return Promise.resolve({ accepted: false });
          }

          case "preview_rewind": {
            const input = args.input as RewindSessionInput | undefined;
            if (!input || !input.sessionId.trim() || !input.messageId.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "sessionId 与 messageId 不能为空",
                retryable: false,
              });
            }
            if (isSessionRunning(input.sessionId)) {
              return Promise.reject({
                code: "RUN_ALREADY_ACTIVE",
                message: "会话正在生成中，无法预览回退",
                retryable: false,
              });
            }
            if (!sessions.has(input.sessionId)) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `会话 \`${input.sessionId}\` 不存在`,
                retryable: false,
              });
            }
            const list = sessionMessages.get(input.sessionId) ?? [];
            const targetIdx = list.findIndex((m) => m.id === input.messageId);
            const target = targetIdx >= 0 ? list[targetIdx] : undefined;
            if (!target || target.role !== "user") {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "目标消息不存在或不是用户消息",
                retryable: false,
              });
            }
            const removedUserTurns = list
              .slice(targetIdx)
              .filter((m) => m.role === "user").length;
            const override = config.rewindPreviews?.[input.messageId];
            const preview: RewindPreviewDto = {
              sessionId: input.sessionId,
              messageId: input.messageId,
              targetContent: target.content,
              removedUserTurns,
              subsequentUserTurns: Math.max(0, removedUserTurns - 1),
              affectedFiles: [],
              hasTerminalExec: false,
              ...override,
            };
            return Promise.resolve(preview);
          }

          case "rewind_session": {
            const input = args.input as RewindSessionInput | undefined;
            if (!input || !input.sessionId.trim() || !input.messageId.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "sessionId 与 messageId 不能为空",
                retryable: false,
              });
            }
            if (isSessionRunning(input.sessionId)) {
              return Promise.reject({
                code: "RUN_ALREADY_ACTIVE",
                message: "会话正在生成中，无法执行回退",
                retryable: false,
              });
            }
            if (config.rewindError) {
              return Promise.reject(config.rewindError);
            }
            const session = sessions.get(input.sessionId);
            if (!session) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: `会话 \`${input.sessionId}\` 不存在`,
                retryable: false,
              });
            }
            const list = sessionMessages.get(input.sessionId) ?? [];
            const targetIdx = list.findIndex((m) => m.id === input.messageId);
            const target = targetIdx >= 0 ? list[targetIdx] : undefined;
            if (!target || target.role !== "user") {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "目标消息不存在或不是用户消息",
                retryable: false,
              });
            }
            const remaining = list.slice(0, targetIdx);
            sessionMessages.set(input.sessionId, remaining);
            const lastTs =
              remaining.length > 0
                ? (remaining[remaining.length - 1]?.createdAtMs ?? session.createdAtMs)
                : session.createdAtMs;
            const updatedSession: SessionSummaryDto = {
              ...session,
              updatedAtMs: Math.max(session.createdAtMs, lastTs),
              isActive: false,
            };
            sessions.set(input.sessionId, updatedSession);
            const override = config.rewindPreviews?.[input.messageId];
            const files = override?.affectedFiles ?? [];
            const result: RewindSessionResultDto = {
              detail: {
                session: updatedSession,
                messages: [...remaining],
                isActive: false,
              },
              restoredPrompt: target.content,
              restoredFileCount: files.filter((f) => f.action === "restore").length,
              deletedFileCount: files.filter((f) => f.action === "delete").length,
              skippedUnrestorableCount: files.filter((f) => f.action === "unrestorable").length,
            };
            return Promise.resolve(result);
          }

          default:
            return Promise.reject(`未配置测试替身的 Tauri 命令：${cmd}`);
        }
      },
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };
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
