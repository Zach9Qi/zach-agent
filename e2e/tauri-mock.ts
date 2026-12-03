import type { Page } from "@playwright/test";

import type { AppInfo } from "../src/types/app-info";
import type {
  CancelRunInput,
  ChatMessageDto,
  ChatStreamEnvelope,
  IpcError,
  RenameSessionInput,
  ResolveApprovalInput,
  RunFinishedOutcome,
  RuntimeStatusDto,
  SaveConnectionConfigInput,
  SendMessageInput,
  SessionIdInput,
  SessionSummaryDto,
  SetSessionWorkspaceInput,
} from "../src/types/chat";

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
      chunks: Array<{ delayMs?: number; delta?: string; thinking?: string }>;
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

export interface TauriMockHandlers {
  app_info?: CommandOutcome<AppInfo>;
  runtimeStatus?: Partial<RuntimeStatusDto>;
  initialSessions?: SessionSummaryDto[];
  initialMessages?: Record<string, ChatMessageDto[]>;
  sendPlans?: MockSendPlan[];
  dialogPaths?: Array<string | null>;
  invalidWorkspaces?: string[];
  resolveApprovalOutcomes?: MockResolveApprovalOutcome[];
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

// 在页面加载前注入 Tauri 2 内部 IPC 桥接替身（含 window.isTauri、Channel 回调表、11 项应用命令与 dialog:open 替身），
// 让 @tauri-apps/api/core 与 @tauri-apps/plugin-dialog 走真实调用链，无需在产品源码里加入测试分支。
export async function installTauriMock(page: Page, handlers: TauriMockHandlers = {}): Promise<void> {
  await page.addInitScript((config: TauriMockHandlers) => {
    const win = window as TauriMockWindow;
    const calls: string[] = [];
    const detailedCalls: RecordedInvokeCall[] = [];
    win.__ZACH_E2E_INVOKES__ = calls;
    win.__ZACH_E2E_CALLS__ = detailedCalls;

    const appInfoOutcome: CommandOutcome<AppInfo> = config.app_info ?? {
      ok: true,
      value: { coreName: "agent-core", coreVersion: "0.1.0", shellVersion: "0.2.0" },
    };

    let status: RuntimeStatusDto = {
      platform: "windows",
      provider: "anthropic",
      model: "claude-sonnet-4-5",
      baseUrl: "https://api.anthropic.com",
      authMode: "api_key",
      apiKeyConfigured: false,
      ...config.runtimeStatus,
    };

    const sessions = new Map<string, SessionSummaryDto>();
    const sessionMessages = new Map<string, ChatMessageDto[]>();
    for (const s of config.initialSessions ?? []) {
      sessions.set(s.id, { ...s });
      sessionMessages.set(s.id, [...(config.initialMessages?.[s.id] ?? [])]);
    }

    const sendPlans: MockSendPlan[] = [...(config.sendPlans ?? [])];
    const dialogPaths: Array<string | null> = [...(config.dialogPaths ?? [])];
    const invalidWorkspaces = new Set<string>(config.invalidWorkspaces ?? []);
    const resolveApprovalOutcomes: MockResolveApprovalOutcome[] = [
      ...(config.resolveApprovalOutcomes ?? []),
    ];
    const callbacks = new Map<number, (packet: ChannelPacket) => void>();
    const channelNextIndex = new Map<number, number>();
    const runs = new Map<string, ActiveMockRun>();
    let nextCallbackId = 1;
    let runCounter = 0;
    let sessionCounter = 0;
    let messageCounter = 0;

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
      if (run.assistantText.length > 0 && sessions.has(run.sessionId)) {
        const list = sessionMessages.get(run.sessionId) ?? [];
        list.push({
          id: `mock-asst-${++messageCounter}`,
          role: "assistant",
          content: run.assistantText,
          status: outcome,
        });
        sessionMessages.set(run.sessionId, list);
        const existing = sessions.get(run.sessionId);
        if (existing) {
          sessions.set(run.sessionId, {
            ...existing,
            updatedAtMs: Math.max(existing.updatedAtMs, Date.now()),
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

        if (cmd.startsWith("plugin:window|")) {
          return Promise.resolve(undefined);
        }

        if (cmd === "plugin:dialog|open") {
          return Promise.resolve(dialogPaths.length > 0 ? (dialogPaths.shift() ?? null) : null);
        }

        switch (cmd) {
          case "app_info":
            return appInfoOutcome.ok
              ? Promise.resolve(appInfoOutcome.value)
              : Promise.reject(appInfoOutcome.error);

          case "get_runtime_status":
            return Promise.resolve({ ...status });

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

          case "save_connection_config": {
            const input = args.input as SaveConnectionConfigInput | undefined;
            if (!input) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "缺少 input 参数",
                retryable: false,
              });
            }
            if (!input.model.trim()) {
              return Promise.reject({
                code: "INVALID_INPUT",
                message: "model 不能为空",
                retryable: false,
              });
            }
            const urlErr = validateBaseUrl(input.baseUrl);
            if (urlErr) return Promise.reject(urlErr);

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

            status = {
              ...status,
              model: input.model.trim(),
              baseUrl: input.baseUrl.trim(),
              authMode: input.authMode,
              apiKeyConfigured: input.clearApiKey
                ? false
                : hasApiKey
                  ? true
                  : status.apiKeyConfigured,
            };
            return Promise.resolve({ ...status });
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
              sendEnvelope(run, {
                sessionId: run.sessionId,
                runId: run.runId,
                seq: run.seq++,
                type: "approval_resolved",
                stepIndex: 0,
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
            if (!status.apiKeyConfigured) {
              return Promise.reject({
                code: "MISSING_API_KEY",
                message: "未配置 Anthropic API Key",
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
                model: status.model,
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
            history.push({
              id: `mock-user-${++messageCounter}`,
              role: "user",
              content: input.content,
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
              timers: [],
            };
            runs.set(runId, run);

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
                type: "step_started",
                stepIndex: 0,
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
              }, elapsed);
              run.timers.push(timer);
            }

            if (!plan.holdOpen) {
              const finishTimer = window.setTimeout(() => {
                if (run.finished) return;
                sendEnvelope(run, {
                  sessionId,
                  runId,
                  seq: run.seq++,
                  type: "step_finished",
                  stepIndex: 0,
                  durationMs: elapsed + 15,
                  usage: { inputTokens: 12, outputTokens: plan.chunks.length },
                  stopReason: { kind: "end_turn" },
                  model: status.model,
                });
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

          default:
            return Promise.reject(`未配置测试替身的 Tauri 命令：${cmd}`);
        }
      },
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };
  }, handlers);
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
