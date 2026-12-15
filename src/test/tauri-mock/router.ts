// Tauri 模拟内核组合入口与 IPC 命令路由分发器。

import type { AppInfo } from "../../types/ipc-app-info";
import type { CancelRunInput, ChatMessageDto, CompactSessionInput, ContextStatusDto, CopyImageInput, ImageAttachmentInput, PickImageFilesInput, PickedImageFilesDto, ReadImageFilesInput, RenameSessionInput, ResolveApprovalInput, RewindSessionInput, SaveImageAck, SaveImageInput, SessionAttachmentDto, SessionCompactionDto, SessionIdInput, SessionSummaryDto, SetSessionApprovalModeInput, SetSessionWorkspaceInput, SkipRetryWaitInput } from "../../types/ipc-chat";
import type { Platform, RememberOption } from "../../types/ipc-common";
import type { RevokeWorkspaceTrustInput, SaveSecurityPolicyInput, SetWorkspaceContentTrustInput } from "../../types/ipc-policy";
import type { GetEffectivePromptPreviewInput, GetPromptAssetsSnapshotInput, ImportSkillDirectoryInput, OpenPromptAssetsDirInput, PromptAssetDeleteInput, PromptAssetSaveInput, SetSessionPresetInput, UpdatePromptSettingsInput } from "../../types/ipc-prompts";
import type { DeleteProviderProfileInput, RefreshProviderModelsInput, RuntimeStatusDto, SaveProviderProfileInput, SetActiveModelInput, SetCompactionSettingsInput, SetDefaultModelPolicyInput, SetDefaultReasoningEffortInput, SetMaxStepsInput, SetModelFavoriteInput, SetReasoningEffortInput, SyncProviderModelsInput, TestProviderModelInput } from "../../types/ipc-provider";
import type { SetTerminalShellInput, TerminalAttachInput, TerminalCloseInput, TerminalCreateInput, TerminalResizeInput, TerminalWriteInput } from "../../types/ipc-terminal";
import { cloneDto, invalidInput, makeDefaultPromptAssets, makeDefaultSecurityPolicy, makeDefaultStatus, makeDefaultTerminalShells } from "./defaults";
import { handleRevokeWorkspaceTrust, handleSaveSecurityPolicy, handleSetWorkspaceContentTrust } from "./policy";
import { applyRefreshedModels, handleRefreshProviderModels, handleSyncProviderModels, handleTestProviderModel } from "./provider-models";
import { handleApplyChatDefaults, handleDeleteProviderProfile, handleSaveProviderProfile, handleSetActiveModel, handleSetCompactionSettings, handleSetDefaultModelPolicy, handleSetDefaultReasoningEffort, handleSetMaxSteps, handleSetModelFavorite, handleSetReasoningEffort } from "./providers";
import { concludeRun, handleResumeSession, handleSendMessage, handleSkipRetryWait, sendEnvelope } from "./session-stream";
import { handleCancelRun, handleCompactSession, handleDeletePromptAsset, handleDeleteSession, handleGetEffectivePromptPreview, handleGetPromptAssetsSnapshot, handleGetSessionDetail, handleImportSkillDirectory, handleListPresets, handleListSessions, handleOpenPromptAssetsDir, handlePreviewRewind, handleRenameSession, handleResolveApproval, handleRewindSession, handleSavePromptAsset, handleSetSessionApprovalMode, handleSetSessionPreset, handleSetSessionWorkspace, handleUpdatePromptSettings } from "./sessions";
import { createTerminalController } from "./terminal";
import type { ActiveMockRun, ChannelPacket, CommandOutcome, MockRuntimeContext, RecordedInvokeCall, TauriEventPluginInternals, TauriInternalsBridge, TauriMockCore, TauriMockCoreConfig } from "./types";

function stagePickedImages(ctx: MockRuntimeContext, queue: PickedImageFilesDto[]): Promise<PickedImageFilesDto> {
  const next = queue.shift() ?? { files: [], rejectedCount: 0 };
  for (const f of next.files) {
    ctx.stagedBlobs.set(f.sha256, { sha256: f.sha256, mediaType: f.mediaType, byteSize: f.byteSize, width: f.width, height: f.height });
  }
  return Promise.resolve(next);
}

function validateMockImageSource(source: ImageAttachmentInput | undefined): string | null {
  if (!source) return "缺少图片源参数";
  if (source.kind === "blob_ref") return /^[0-9a-f]{64}$/.test(source.sha256) ? null : "图片附件引用 SHA-256 格式无效";
  return source.base64Data.trim() ? null : "图片 Base64 数据为空";
}

export function createTauriMockCore(config: TauriMockCoreConfig): TauriMockCore {
  const streamMode = config.streamMode ?? "auto";
  const unknownCommandBehavior = config.unknownCommandBehavior ?? "reject";
  const deliverPacket = config.onDeliverPacket ?? ((fn: () => void) => fn());
  const appInfoOutcome: CommandOutcome<AppInfo> = config.appInfo ?? {
    ok: true,
    value: { coreName: "agent-core", coreVersion: "0.1.0", shellVersion: "0.2.0" },
  };
  const resolvedPlatform: Platform =
    config.initialStatus?.platform ?? config.platform ?? config.runtimeStatus?.platform ?? "windows";

  const initialStatus: RuntimeStatusDto = config.initialStatus
    ? cloneDto(config.initialStatus)
    : makeDefaultStatus({
        platform: resolvedPlatform,
        providerPresets: config.providerPresets,
        ...(config.apiKeyConfigured !== undefined ? { apiKeyConfigured: config.apiKeyConfigured } : {}),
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
    messagesBySession.set(s.id, [...(config.initialMessages?.[s.id] ?? [])]);
    compactionsBySession.set(s.id, [...(config.initialCompactions?.[s.id] ?? [])]);
    const ctxStatus = config.initialContextStatus?.[s.id];
    if (ctxStatus) contextStatusBySession.set(s.id, { ...ctxStatus });
  }

  const ctx: MockRuntimeContext = {
    config,
    streamMode,
    normalizeAssistantStatusOnDetail: config.normalizeAssistantStatusOnDetail ?? false,
    defaultTestModelLatencyMs: config.defaultTestModelLatencyMs ?? 186,
    hooks: config.hooks,
    scheduleTimer: config.scheduleTimer ?? ((fn: () => void, ms: number) => Number(globalThis.setTimeout(fn, ms))),
    clearTimer: config.clearTimer ?? ((id: number) => globalThis.clearTimeout(id)),
    pushPacket,
    status: initialStatus,
    policy: makeDefaultSecurityPolicy(config.securityPolicy),
    presets: cloneDto(config.presets ?? { presets: [{ id: "code-assistant", name: "代码助手", description: "内置只读代码助手预设", scope: "builtin", readonly: true }] }),
    promptAssets: makeDefaultPromptAssets(config.presets ?? { presets: [{ id: "code-assistant", name: "代码助手", description: "内置只读代码助手预设", scope: "builtin", readonly: true }] }, config.promptAssets),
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

  const handlers: Record<string, (args: Record<string, unknown>) => Promise<unknown>> = {
    app_info: () => (appInfoOutcome.ok ? Promise.resolve(appInfoOutcome.value) : Promise.reject(appInfoOutcome.error)),
    get_runtime_status: () => Promise.resolve(cloneDto(ctx.status)),
    get_terminal_shells: () => terminal.getTerminalShells(),
    set_terminal_shell: (a) => terminal.setTerminalShell(a.input as SetTerminalShellInput | undefined),
    get_security_policy: () => Promise.resolve(cloneDto(ctx.policy)),
    save_security_policy: (a) => handleSaveSecurityPolicy(ctx, a.input as (SaveSecurityPolicyInput & Record<string, unknown>) | undefined),
    revoke_workspace_trust: (a) => handleRevokeWorkspaceTrust(ctx, a.input as RevokeWorkspaceTrustInput | undefined),
    set_workspace_content_trust: (a) => handleSetWorkspaceContentTrust(ctx, a.input as SetWorkspaceContentTrustInput | undefined),
    list_presets: () => handleListPresets(ctx),
    set_session_preset: (a) => handleSetSessionPreset(ctx, a.input as SetSessionPresetInput | undefined),
    get_effective_prompt_preview: (a) => handleGetEffectivePromptPreview(ctx, a.input as GetEffectivePromptPreviewInput | undefined),
    get_prompt_assets_snapshot: (a) => handleGetPromptAssetsSnapshot(ctx, a.input as GetPromptAssetsSnapshotInput | undefined),
    save_prompt_asset: (a) => handleSavePromptAsset(ctx, a.input as PromptAssetSaveInput | undefined),
    delete_prompt_asset: (a) => handleDeletePromptAsset(ctx, a.input as PromptAssetDeleteInput | undefined),
    import_skill_directory: (a) => handleImportSkillDirectory(ctx, a.input as ImportSkillDirectoryInput | undefined),
    update_prompt_settings: (a) => handleUpdatePromptSettings(ctx, a.input as UpdatePromptSettingsInput | undefined),
    open_prompt_assets_dir: (a) => handleOpenPromptAssetsDir(a.input as OpenPromptAssetsDirInput | undefined),
    list_sessions: () => handleListSessions(ctx),
    get_session_detail: (a) => handleGetSessionDetail(ctx, a.input as SessionIdInput | undefined),
    rename_session: (a) => handleRenameSession(ctx, a.input as RenameSessionInput | undefined),
    delete_session: (a) => handleDeleteSession(ctx, a.input as SessionIdInput | undefined),
    save_provider_profile: (a) => handleSaveProviderProfile(ctx, a.input as SaveProviderProfileInput | undefined),
    delete_provider_profile: (a) => handleDeleteProviderProfile(ctx, a.input as DeleteProviderProfileInput | undefined),
    set_active_model: (a) => handleSetActiveModel(ctx, a.input as SetActiveModelInput | undefined),
    set_model_favorite: (a) => handleSetModelFavorite(ctx, a.input as SetModelFavoriteInput | undefined),
    set_reasoning_effort: (a) => handleSetReasoningEffort(ctx, a.input as SetReasoningEffortInput | undefined),
    set_default_model_policy: (a) => handleSetDefaultModelPolicy(ctx, a.input as SetDefaultModelPolicyInput | undefined),
    set_default_reasoning_effort: (a) => handleSetDefaultReasoningEffort(ctx, a.input as SetDefaultReasoningEffortInput | undefined),
    apply_chat_defaults: () => handleApplyChatDefaults(ctx),
    set_max_steps: (a) => handleSetMaxSteps(ctx, a.input as SetMaxStepsInput | undefined),
    set_compaction_settings: (a) => handleSetCompactionSettings(ctx, a.input as SetCompactionSettingsInput | undefined),
    pick_image_files: (a) => {
      const input = a.input as PickImageFilesInput | undefined;
      return input?.maxCount === 0 ? Promise.reject(invalidInput("maxCount 必须至少为 1")) : stagePickedImages(ctx, ctx.pickedImagesQueue);
    },
    read_image_files: (a) => {
      const input = a.input as ReadImageFilesInput | undefined;
      if (!input || !Array.isArray(input.paths)) return Promise.reject(invalidInput("paths 不能为空"));
      return input.maxCount === 0 ? Promise.reject(invalidInput("maxCount 必须至少为 1")) : stagePickedImages(ctx, ctx.readImageFilesQueue);
    },
    copy_image: (a) => {
      const err = validateMockImageSource((a.input as CopyImageInput | undefined)?.source);
      return err ? Promise.reject(invalidInput(err)) : Promise.resolve(undefined);
    },
    save_image: (a) => {
      const err = validateMockImageSource((a.input as SaveImageInput | undefined)?.source);
      return err ? Promise.reject(invalidInput(err)) : Promise.resolve({ saved: true } satisfies SaveImageAck);
    },
    compact_session: (a) => handleCompactSession(ctx, a.input as CompactSessionInput | undefined),
    sync_provider_models: (a) => handleSyncProviderModels(ctx, a.input as SyncProviderModelsInput | undefined),
    refresh_provider_models: (a) => handleRefreshProviderModels(ctx, a.input as RefreshProviderModelsInput | undefined),
    test_provider_model: (a) => handleTestProviderModel(ctx, a.input as TestProviderModelInput | undefined),
    set_session_workspace: (a) => handleSetSessionWorkspace(ctx, a.input as SetSessionWorkspaceInput | undefined),
    set_session_approval_mode: (a) => handleSetSessionApprovalMode(ctx, a.input as SetSessionApprovalModeInput | undefined),
    resolve_approval: (a) => handleResolveApproval(ctx, a.input as ResolveApprovalInput | undefined),
    send_message: (a) => handleSendMessage(ctx, a),
    resume_session: (a) => handleResumeSession(ctx, a),
    skip_retry_wait: (a) => handleSkipRetryWait(ctx, a.input as SkipRetryWaitInput | undefined),
    cancel_run: (a) => handleCancelRun(ctx, a.input as CancelRunInput | undefined),
    preview_rewind: (a) => handlePreviewRewind(ctx, a.input as RewindSessionInput | undefined),
    rewind_session: (a) => handleRewindSession(ctx, a.input as RewindSessionInput | undefined),
    terminal_watch_status: (a) => terminal.watchStatus(a.onStatus),
    terminal_list_sessions: () => terminal.listSessions(),
    terminal_create: (a) => terminal.create(a.input as TerminalCreateInput | undefined),
    terminal_attach: (a) => terminal.attach(a.input as TerminalAttachInput | undefined, a.onData),
    terminal_write_input: (a) => terminal.writeInput(a.input as TerminalWriteInput | undefined),
    terminal_resize: (a) => terminal.resize(a.input as TerminalResizeInput | undefined),
    terminal_close: (a) => terminal.close(a.input as TerminalCloseInput | undefined),
  };

  function handlePluginCommand(cmd: string, args: Record<string, unknown>): Promise<unknown> | undefined {
    if (cmd === "plugin:window|is_maximized") return Promise.resolve(windowMaximized);
    if (cmd === "plugin:window|toggle_maximize" || cmd === "plugin:window|internal_toggle_maximize") {
      windowMaximized = !windowMaximized;
      return Promise.resolve(undefined);
    }
    if (cmd.startsWith("plugin:window|") || cmd === "plugin:webview|set_webview_background_color") return Promise.resolve(undefined);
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
    if (cmd === "plugin:dialog|open") return Promise.resolve(dialogPaths.length > 0 ? (dialogPaths.shift() ?? null) : null);
    if (cmd === "plugin:opener|open_url") {
      const rawUrl = (args as { url?: unknown }).url;
      return typeof rawUrl === "string" && /^https?:\/\//.test(rawUrl)
        ? Promise.resolve(undefined)
        : Promise.reject(new Error(`url not allowed on the configured scope: ${String(rawUrl)}`));
    }
    return undefined;
  }

  function invoke(cmd: string, args: Record<string, unknown> = {}): Promise<unknown> {
    calls.push(cmd);
    let safeArgs: unknown;
    try { safeArgs = JSON.parse(JSON.stringify(args)); } catch { safeArgs = args; }
    detailedCalls.push({ cmd, args: safeArgs });

    const preIntercepted = ctx.hooks?.beforeInvoke?.(cmd, args);
    if (preIntercepted !== undefined) return preIntercepted;

    const pluginResult = handlePluginCommand(cmd, args);
    if (pluginResult !== undefined) return pluginResult;

    const handler = Object.hasOwn(handlers, cmd) ? handlers[cmd] : undefined;
    if (handler) return handler(args);
    return unknownCommandBehavior === "resolve-undefined"
      ? Promise.resolve(undefined)
      : Promise.reject(`未配置测试替身的 Tauri 命令：${cmd}`);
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
      metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    };
  }

  function createEventPluginInternals(): TauriEventPluginInternals {
    return { unregisterListener: (event, eventId) => { eventListeners.get(event)?.delete(eventId); } };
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
        if (streamMode === "manual") throw new Error(`未找到 runId=${runId} 对应的 Channel`);
        return;
      }
      sendEnvelope(ctx, run, envelope);
    },
    finish(runId, outcome, error) {
      const run = ctx.runs.get(runId);
      if (run) concludeRun(ctx, run, outcome, error);
    },
    emitTerminalData: terminal.emitData,
    emitTerminalExited: terminal.emitExited,
    emitTerminalRegistryEvent: terminal.emitRegistryEvent,
    getStatus: () => cloneDto(ctx.status),
    setStatus: (next) => { ctx.status = next; },
    applyRefreshedModels: (profileId, models, overrideName) => applyRefreshedModels(ctx, profileId, models, overrideName),
    calls,
    detailedCalls,
    channels: ctx.channels,
    sessions,
    messagesBySession,
    dialogPaths,
    resolveApprovalOutcomes: ctx.resolveApprovalOutcomes,
  };
}
