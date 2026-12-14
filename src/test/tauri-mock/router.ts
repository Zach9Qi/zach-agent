// Tauri 模拟内核组合入口与 IPC 命令路由分发器。

import type { AppInfo } from "../../types/ipc-app-info";
import type { CancelRunInput, ChatMessageDto, CompactSessionInput, ContextStatusDto, CopyImageInput, ImageAttachmentInput, PickImageFilesInput, ReadImageFilesInput, RenameSessionInput, ResolveApprovalInput, RewindSessionInput, SaveImageAck, SaveImageInput, SessionAttachmentDto, SessionCompactionDto, SessionIdInput, SessionSummaryDto, SetSessionApprovalModeInput, SetSessionWorkspaceInput } from "../../types/ipc-chat";
import type { Platform, RememberOption } from "../../types/ipc-common";
import type { RevokeWorkspaceTrustInput, SaveSecurityPolicyInput } from "../../types/ipc-policy";
import type { DeleteProviderProfileInput, RefreshProviderModelsInput, RuntimeStatusDto, SaveProviderProfileInput, SetActiveModelInput, SetCompactionSettingsInput, SetDefaultModelPolicyInput, SetDefaultReasoningEffortInput, SetMaxStepsInput, SetModelFavoriteInput, SetReasoningEffortInput, SyncProviderModelsInput, TestProviderModelInput } from "../../types/ipc-provider";
import type { SetTerminalShellInput, TerminalAttachInput, TerminalCloseInput, TerminalCreateInput, TerminalResizeInput, TerminalWriteInput } from "../../types/ipc-terminal";
import { cloneDto, invalidInput, makeDefaultSecurityPolicy, makeDefaultStatus, makeDefaultTerminalShells } from "./defaults";
import { handleRevokeWorkspaceTrust, handleSaveSecurityPolicy } from "./policy";
import { applyRefreshedModels, handleRefreshProviderModels, handleSyncProviderModels, handleTestProviderModel } from "./provider-models";
import { handleApplyChatDefaults, handleDeleteProviderProfile, handleSaveProviderProfile, handleSetActiveModel, handleSetCompactionSettings, handleSetDefaultModelPolicy, handleSetDefaultReasoningEffort, handleSetMaxSteps, handleSetModelFavorite, handleSetReasoningEffort } from "./providers";
import { concludeRun, handleSendMessage, sendEnvelope } from "./session-stream";
import { handleCancelRun, handleCompactSession, handleDeleteSession, handleGetSessionDetail, handleListSessions, handlePreviewRewind, handleRenameSession, handleResolveApproval, handleRewindSession, handleSetSessionApprovalMode, handleSetSessionWorkspace } from "./sessions";
import { createTerminalController } from "./terminal";
import type { ActiveMockRun, ChannelPacket, CommandOutcome, MockRuntimeContext, RecordedInvokeCall, TauriEventPluginInternals, TauriInternalsBridge, TauriMockCore, TauriMockCoreConfig } from "./types";

export function createTauriMockCore(config: TauriMockCoreConfig): TauriMockCore {
  const streamMode = config.streamMode ?? "auto";
  const unknownCommandBehavior = config.unknownCommandBehavior ?? "reject";
  const deliverPacket = config.onDeliverPacket ?? ((fn: () => void) => fn());

  const appInfoOutcome: CommandOutcome<AppInfo> = config.appInfo ?? {
    ok: true,
    value: { coreName: "agent-core", coreVersion: "0.1.0", shellVersion: "0.2.0" },
  };

  const resolvedPlatform: Platform =
    config.initialStatus?.platform ??
    config.platform ??
    config.runtimeStatus?.platform ??
    "windows";

  const initialStatus: RuntimeStatusDto = config.initialStatus
    ? cloneDto(config.initialStatus)
    : makeDefaultStatus({
        platform: resolvedPlatform,
        providerPresets: config.providerPresets,
        ...(config.apiKeyConfigured !== undefined
          ? { apiKeyConfigured: config.apiKeyConfigured }
          : {}),
        ...(config.runtimeStatus ? { runtimeStatus: config.runtimeStatus } : {}),
      });

  const calls: string[] = [];
  const detailedCalls: RecordedInvokeCall[] = [];
  const dialogPaths: Array<string | null> = [...(config.dialogPaths ?? [])];
  const callbacks = new Map<number, (packet: ChannelPacket) => void>();
  const channelNextIndex = new Map<number, number>();
  const eventListeners = new Map<string, Map<number, number>>();
  let nextCallbackId = 1;
  let nextEventId = 1;
  let windowMaximized = false;

  function pushPacket(channelId: number, packet: Omit<ChannelPacket, "index">): void {
    const cb = callbacks.get(channelId);
    if (!cb) return;
    const index = channelNextIndex.get(channelId) ?? 0;
    channelNextIndex.set(channelId, index + 1);
    deliverPacket(() => cb({ index, ...packet }));
  }

  const sessions = new Map<string, SessionSummaryDto>();
  const messagesBySession = new Map<string, ChatMessageDto[]>();
  const compactionsBySession = new Map<string, SessionCompactionDto[]>();
  const contextStatusBySession = new Map<string, ContextStatusDto>();
  for (const s of config.initialSessions ?? []) {
    sessions.set(s.id, { ...s, approvalMode: s.approvalMode ?? "auto_edit" });
    const sessionMsgs = [...(config.initialMessages?.[s.id] ?? [])];
    messagesBySession.set(s.id, sessionMsgs);
    compactionsBySession.set(s.id, [...(config.initialCompactions?.[s.id] ?? [])]);
    const ctxStatus = config.initialContextStatus?.[s.id];
    if (ctxStatus) {
      contextStatusBySession.set(s.id, { ...ctxStatus });
    }
  }

  const ctx: MockRuntimeContext = {
    config,
    streamMode,
    normalizeAssistantStatusOnDetail: config.normalizeAssistantStatusOnDetail ?? false,
    defaultTestModelLatencyMs: config.defaultTestModelLatencyMs ?? 186,
    hooks: config.hooks,
    scheduleTimer:
      config.scheduleTimer ?? ((fn: () => void, ms: number) => Number(globalThis.setTimeout(fn, ms))),
    clearTimer: config.clearTimer ?? ((id: number) => globalThis.clearTimeout(id)),
    pushPacket,
    status: initialStatus,
    policy: makeDefaultSecurityPolicy(config.securityPolicy),
    terminalShells: makeDefaultTerminalShells(initialStatus.platform, config.terminalShells),
    sessions,
    messagesBySession,
    compactionsBySession,
    contextStatusBySession,
    pickedImagesQueue: [...(config.pickedImagesQueue ?? [])],
    readImageFilesQueue: [...(config.readImageFilesQueue ?? [])],
    stagedBlobs: new Map<string, SessionAttachmentDto>(),
    attachmentCounter: 0,
    sendPlans: [...(config.sendPlans ?? [])],
    refreshModelsQueue: [...(config.refreshModelsResponses ?? [])],
    testModelQueue: [...(config.testModelResponses ?? [])],
    resolveApprovalOutcomes: [...(config.resolveApprovalOutcomes ?? [])],
    channels: new Map<string, string>(),
    runs: new Map<string, ActiveMockRun>(),
    pendingApprovalSteps: new Map<string, number>(),
    pendingApprovalOptions: new Map<string, RememberOption[]>(),
    runCounter: 0,
    sessionCounter: 0,
    messageCounter: 0,
  };

  const terminal = createTerminalController(ctx);

  function invoke(cmd: string, args: Record<string, unknown> = {}): Promise<unknown> {
    calls.push(cmd);
    let safeArgs: unknown;
    try {
      safeArgs = JSON.parse(JSON.stringify(args));
    } catch {
      safeArgs = args;
    }
    detailedCalls.push({ cmd, args: safeArgs });

    const preIntercepted = ctx.hooks?.beforeInvoke?.(cmd, args);
    if (preIntercepted !== undefined) return preIntercepted;

    if (cmd === "plugin:window|is_maximized") return Promise.resolve(windowMaximized);
    if (
      cmd === "plugin:window|toggle_maximize" ||
      cmd === "plugin:window|internal_toggle_maximize"
    ) {
      windowMaximized = !windowMaximized;
      return Promise.resolve(undefined);
    }
    if (cmd.startsWith("plugin:window|") || cmd === "plugin:webview|set_webview_background_color") {
      return Promise.resolve(undefined);
    }
    if (cmd === "plugin:event|listen") {
      const ev = typeof args.event === "string" ? args.event : "";
      const handlerId = typeof args.handler === "number" ? args.handler : 0;
      const eventId = nextEventId++;
      let bucket = eventListeners.get(ev);
      if (!bucket) { bucket = new Map(); eventListeners.set(ev, bucket); }
      bucket.set(eventId, handlerId);
      return Promise.resolve(eventId);
    }
    if (cmd === "plugin:event|unlisten") {
      eventListeners.get(typeof args.event === "string" ? args.event : "")?.delete(typeof args.eventId === "number" ? args.eventId : -1);
      return Promise.resolve(undefined);
    }
    if (cmd === "plugin:dialog|open") {
      return Promise.resolve(dialogPaths.length > 0 ? (dialogPaths.shift() ?? null) : null);
    }
    if (cmd === "plugin:opener|open_url") {
      const rawUrl = (args as { url?: unknown }).url;
      if (typeof rawUrl !== "string" || !/^https?:\/\//.test(rawUrl)) {
        return Promise.reject(
          new Error(`url not allowed on the configured scope: ${String(rawUrl)}`),
        );
      }
      return Promise.resolve(undefined);
    }

    switch (cmd) {
      case "app_info":
        return appInfoOutcome.ok
          ? Promise.resolve(appInfoOutcome.value)
          : Promise.reject(appInfoOutcome.error);
      case "get_runtime_status":
        return Promise.resolve(cloneDto(ctx.status));
      case "get_terminal_shells":
        return terminal.getTerminalShells();
      case "set_terminal_shell":
        return terminal.setTerminalShell(args.input as SetTerminalShellInput | undefined);
      case "get_security_policy":
        return Promise.resolve(cloneDto(ctx.policy));
      case "save_security_policy":
        return handleSaveSecurityPolicy(
          ctx,
          args.input as (SaveSecurityPolicyInput & Record<string, unknown>) | undefined,
        );
      case "revoke_workspace_trust":
        return handleRevokeWorkspaceTrust(
          ctx,
          args.input as RevokeWorkspaceTrustInput | undefined,
        );
      case "list_sessions":
        return handleListSessions(ctx);
      case "get_session_detail":
        return handleGetSessionDetail(ctx, args.input as SessionIdInput | undefined);
      case "rename_session":
        return handleRenameSession(ctx, args.input as RenameSessionInput | undefined);
      case "delete_session":
        return handleDeleteSession(ctx, args.input as SessionIdInput | undefined);
      case "save_provider_profile":
        return handleSaveProviderProfile(ctx, args.input as SaveProviderProfileInput | undefined);
      case "delete_provider_profile":
        return handleDeleteProviderProfile(ctx, args.input as DeleteProviderProfileInput | undefined);
      case "set_active_model":
        return handleSetActiveModel(ctx, args.input as SetActiveModelInput | undefined);
      case "set_model_favorite":
        return handleSetModelFavorite(ctx, args.input as SetModelFavoriteInput | undefined);
      case "set_reasoning_effort":
        return handleSetReasoningEffort(ctx, args.input as SetReasoningEffortInput | undefined);
      case "set_default_model_policy":
        return handleSetDefaultModelPolicy(ctx, args.input as SetDefaultModelPolicyInput | undefined);
      case "set_default_reasoning_effort":
        return handleSetDefaultReasoningEffort(
          ctx,
          args.input as SetDefaultReasoningEffortInput | undefined,
        );
      case "apply_chat_defaults":
        return handleApplyChatDefaults(ctx);
      case "set_max_steps":
        return handleSetMaxSteps(ctx, args.input as SetMaxStepsInput | undefined);
      case "set_compaction_settings":
        return handleSetCompactionSettings(ctx, args.input as SetCompactionSettingsInput | undefined);
      case "pick_image_files": {
        const input = args.input as PickImageFilesInput | undefined;
        if (input?.maxCount === 0) return Promise.reject(invalidInput("maxCount 必须至少为 1"));
        const next = ctx.pickedImagesQueue.shift() ?? { files: [], rejectedCount: 0 };
        for (const f of next.files) {
          ctx.stagedBlobs.set(f.sha256, {
            sha256: f.sha256,
            mediaType: f.mediaType,
            byteSize: f.byteSize,
            width: f.width,
            height: f.height,
          });
        }
        return Promise.resolve(next);
      }
      case "read_image_files": {
        const input = args.input as ReadImageFilesInput | undefined;
        if (!input || !Array.isArray(input.paths)) return Promise.reject(invalidInput("paths 不能为空"));
        if (input.maxCount === 0) return Promise.reject(invalidInput("maxCount 必须至少为 1"));
        const next = ctx.readImageFilesQueue.shift() ?? { files: [], rejectedCount: 0 };
        for (const f of next.files) {
          ctx.stagedBlobs.set(f.sha256, {
            sha256: f.sha256,
            mediaType: f.mediaType,
            byteSize: f.byteSize,
            width: f.width,
            height: f.height,
          });
        }
        return Promise.resolve(next);
      }
      case "copy_image": {
        const input = args.input as CopyImageInput | undefined;
        const err = validateMockImageSource(input?.source);
        if (err) return Promise.reject(invalidInput(err));
        return Promise.resolve(undefined);
      }
      case "save_image": {
        const input = args.input as SaveImageInput | undefined;
        const err = validateMockImageSource(input?.source);
        if (err) return Promise.reject(invalidInput(err));
        return Promise.resolve({ saved: true } satisfies SaveImageAck);
      }
      case "compact_session":
        return handleCompactSession(ctx, args.input as CompactSessionInput | undefined);
      case "sync_provider_models":
        return handleSyncProviderModels(ctx, args.input as SyncProviderModelsInput | undefined);
      case "refresh_provider_models":
        return handleRefreshProviderModels(ctx, args.input as RefreshProviderModelsInput | undefined);
      case "test_provider_model":
        return handleTestProviderModel(ctx, args.input as TestProviderModelInput | undefined);
      case "set_session_workspace":
        return handleSetSessionWorkspace(ctx, args.input as SetSessionWorkspaceInput | undefined);
      case "set_session_approval_mode":
        return handleSetSessionApprovalMode(
          ctx,
          args.input as SetSessionApprovalModeInput | undefined,
        );
      case "resolve_approval":
        return handleResolveApproval(ctx, args.input as ResolveApprovalInput | undefined);
      case "send_message":
        return handleSendMessage(ctx, args);
      case "cancel_run":
        return handleCancelRun(ctx, args.input as CancelRunInput | undefined);
      case "preview_rewind":
        return handlePreviewRewind(ctx, args.input as RewindSessionInput | undefined);
      case "rewind_session":
        return handleRewindSession(ctx, args.input as RewindSessionInput | undefined);
      case "terminal_watch_status":
        return terminal.watchStatus(args.onStatus);
      case "terminal_list_sessions":
        return terminal.listSessions();
      case "terminal_create":
        return terminal.create(args.input as TerminalCreateInput | undefined);
      case "terminal_attach":
        return terminal.attach(args.input as TerminalAttachInput | undefined, args.onData);
      case "terminal_write_input":
        return terminal.writeInput(args.input as TerminalWriteInput | undefined);
      case "terminal_resize":
        return terminal.resize(args.input as TerminalResizeInput | undefined);
      case "terminal_close":
        return terminal.close(args.input as TerminalCloseInput | undefined);
      default:
        return unknownCommandBehavior === "resolve-undefined"
          ? Promise.resolve(undefined)
          : Promise.reject(`未配置测试替身的 Tauri 命令：${cmd}`);
    }
  }

  function transformCallback(cb?: (payload: ChannelPacket) => void): number {
    const id = nextCallbackId++;
    if (cb) callbacks.set(id, cb);
    channelNextIndex.set(id, 0);
    return id;
  }

  function unregisterCallback(id: number): void {
    callbacks.delete(id);
    channelNextIndex.delete(id);
  }

  function createInternals(invokeOverride?: TauriInternalsBridge["invoke"]): TauriInternalsBridge {
    return {
      invoke: invokeOverride ?? invoke,
      transformCallback,
      unregisterCallback,
      convertFileSrc(filePath, protocol = "asset") {
        const encoded = encodeURIComponent(filePath);
        return resolvedPlatform === "windows" ? `http://${protocol}.localhost/${encoded}` : `${protocol}://localhost/${encoded}`;
      },
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };
  }

  function createEventPluginInternals(): TauriEventPluginInternals {
    return {
      unregisterListener(event, eventId) {
        eventListeners.get(event)?.delete(eventId);
      },
    };
  }

  return {
    invoke,
    transformCallback,
    unregisterCallback,
    createInternals,
    createEventPluginInternals,
    emit(runId, envelope) {
      const run = ctx.runs.get(runId);
      if (!run) {
        if (streamMode === "manual") {
          throw new Error(`未找到 runId=${runId} 对应的 Channel`);
        }
        return;
      }
      sendEnvelope(ctx, run, envelope);
    },
    finish(runId, outcome, error) {
      const run = ctx.runs.get(runId);
      if (!run) return;
      concludeRun(ctx, run, outcome, error);
    },
    emitTerminalData: terminal.emitData,
    emitTerminalExited: terminal.emitExited,
    emitTerminalRegistryEvent: terminal.emitRegistryEvent,
    getStatus: () => cloneDto(ctx.status),
    setStatus(next) {
      ctx.status = next;
    },
    applyRefreshedModels: (profileId, models, overrideName) =>
      applyRefreshedModels(ctx, profileId, models, overrideName),
    calls,
    detailedCalls,
    channels: ctx.channels,
    sessions,
    messagesBySession,
    dialogPaths,
    resolveApprovalOutcomes: ctx.resolveApprovalOutcomes,
  };
}

function validateMockImageSource(source: ImageAttachmentInput | undefined): string | null {
  if (!source) return "缺少图片源参数";
  if (source.kind === "blob_ref") {
    return /^[0-9a-f]{64}$/.test(source.sha256) ? null : "图片附件引用 SHA-256 格式无效";
  }
  if (!source.base64Data.trim()) return "图片 Base64 数据为空";
  return null;
}
