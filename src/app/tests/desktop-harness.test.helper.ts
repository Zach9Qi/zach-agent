import { act } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { vi } from "vitest";

import type {
  CancelRunInput,
  ChatMessageDto,
  ChatStreamEnvelope,
  RenameSessionInput,
  ResolveApprovalInput,
  RewindPreviewDto,
  RewindSessionInput,
  RewindSessionResultDto,
  SendMessageInput,
  SessionDetailDto,
  SessionIdInput,
  SessionSummaryDto,
  SetSessionWorkspaceInput,
  StartRunAck,
} from "@/types/ipc-chat";
import type { IpcError, Platform } from "@/types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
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
} from "@/types/ipc-provider";
import type {
  SetTerminalShellInput,
  TerminalShellOptionDto,
  TerminalShellsDto,
} from "@/types/ipc-terminal";

interface ChannelPacket {
  index: number;
  message?: unknown;
  end?: true;
}

export interface TauriTestWindow extends Window {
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
}

type InvokeFn = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

interface DeferredDetailRequest {
  sessionId: string;
  resolve: () => void;
}

interface DeferredRefreshRequest {
  profileId: string;
  resolve: (models?: string[], overrideName?: string) => void;
  reject: (error: IpcError) => void;
}

export interface DesktopTestHarness {
  invoke: ReturnType<typeof vi.fn<InvokeFn>>;
  channels: Map<string, string>;
  messagesBySession: Map<string, ChatMessageDto[]>;
  emit: (runId: string, envelope: ChatStreamEnvelope) => void;
  setStatus: (status: RuntimeStatusDto) => void;
  sendInputs: SendMessageInput[];
  cancelInputs: CancelRunInput[];
  saveProfileInputs: SaveProviderProfileInput[];
  deleteProfileInputs: DeleteProviderProfileInput[];
  setActiveModelInputs: SetActiveModelInput[];
  setEffortInputs: SetReasoningEffortInput[];
  setFavoriteInputs: SetModelFavoriteInput[];
  setMaxStepsInputs: SetMaxStepsInput[];
  setTerminalShellInputs: SetTerminalShellInput[];
  syncModelsInputs: SyncProviderModelsInput[];
  refreshModelsInputs: RefreshProviderModelsInput[];
  testModelInputs: TestProviderModelInput[];
  testModelLatencyMs?: number | undefined;
  failNextTestModel?: IpcError | undefined;
  savePolicyInputs: SaveSecurityPolicyInput[];
  renameInputs: RenameSessionInput[];
  deleteInputs: SessionIdInput[];
  workspaceInputs: SetSessionWorkspaceInput[];
  resolveApprovalInputs: ResolveApprovalInput[];
  previewRewindInputs: RewindSessionInput[];
  rewindSessionInputs: RewindSessionInput[];
  rewindPreviews?: Record<string, Partial<RewindPreviewDto>> | undefined;
  failNextPreviewRewind?: IpcError | undefined;
  failNextRewindSession?: IpcError | undefined;
  deferNextPreviewRewind?: boolean | undefined;
  resolveDeferredPreviewRewind?: (() => void) | undefined;
  rejectDeferredPreviewRewind?: ((error: IpcError) => void) | undefined;
  dialogPaths: Array<string | null>;
  resolveApprovalQueue: Array<{ resolved?: boolean; error?: IpcError }>;
  syncModelsResult?: string[] | undefined;
  refreshModelsResult?: string[] | undefined;
  failNextRefresh?: IpcError | undefined;
  deferRefresh?: boolean | undefined;
  deferredRefreshes: DeferredRefreshRequest[];
  failNextSend?: { code: string; message: string; retryable: boolean } | undefined;
  failNextSave?: { code: string; message: string; retryable: boolean } | undefined;
  failRuntimeStatus?: IpcError | undefined;
  failSecurityPolicy?: IpcError | undefined;
  failTerminalShells?: IpcError | undefined;
  failNextSetTerminalShell?: IpcError | undefined;
  failNextListSessions?: IpcError | undefined;
  failNextDetail?: IpcError | undefined;
  failNextDelete?: IpcError | undefined;
  failNextWorkspace?: IpcError | undefined;
  failNextDialogOpen?: IpcError | undefined;
  deferNextSend?: boolean | undefined;
  resolveDeferredSend?: (() => void) | undefined;
  deferDetailFor?: Set<string> | undefined;
  deferredDetails: DeferredDetailRequest[];
  resolveDeferredList?: (() => void) | undefined;
}

export const DEFAULT_DENIED_PATTERNS = [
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

export const UNIVERSAL_EFFORTS: ReasoningEffort[] = ["low", "medium", "high", "xhigh", "max"];

export const TEST_PROVIDER_PRESETS: ProviderPresetDto[] = [
  { id: "anthropic", name: "Anthropic", protocol: "anthropic_messages", baseUrl: "https://api.anthropic.com", supportsModelListing: true, defaultModels: [] },
  { id: "openai", name: "OpenAI", protocol: "openai_responses", baseUrl: "https://api.openai.com", supportsModelListing: true, defaultModels: [] },
  { id: "deepseek", name: "DeepSeek", protocol: "openai_chat_completions", baseUrl: "https://api.deepseek.com", supportsModelListing: true, defaultModels: [] },
  { id: "openrouter", name: "OpenRouter", protocol: "openai_chat_completions", baseUrl: "https://openrouter.ai/api", supportsModelListing: true, defaultModels: [] },
  { id: "moonshot", name: "Moonshot（Kimi）", protocol: "openai_chat_completions", baseUrl: "https://api.moonshot.cn", supportsModelListing: true, defaultModels: [] },
  { id: "zhipu", name: "智谱", protocol: "openai_chat_completions", baseUrl: "https://open.bigmodel.cn/api/paas", supportsModelListing: false, defaultModels: ["glm-5.4"] },
  { id: "dashscope", name: "通义（DashScope）", protocol: "openai_chat_completions", baseUrl: "https://dashscope.aliyuncs.com/compatible-mode", supportsModelListing: false, defaultModels: ["qwen4-max", "qwen3.7-plus", "qwen3.8-flash"] },
];

export function makeDefaultStatus(platform: Platform, apiKeyConfigured: boolean): RuntimeStatusDto {
  const presets = TEST_PROVIDER_PRESETS.map((preset) => ({
    ...preset,
    defaultModels: [...preset.defaultModels],
  }));
  const anthropicPreset = presets.find((preset) => preset.id === "anthropic");
  return {
    platform,
    activeProfileId: "anthropic-default",
    activeModel: "claude-sonnet-4-5",
    reasoningEffort: null,
    supportedReasoningEfforts: [...UNIVERSAL_EFFORTS],
    maxSteps: null,
    providerPresets: presets,
    favoriteModels: [],
    recentModels: [],
    profiles: [
      {
        id: "anthropic-default",
        name: "Anthropic 默认",
        preset: "anthropic",
        protocol: anthropicPreset?.protocol ?? "anthropic_messages",
        baseUrl: anthropicPreset?.baseUrl ?? "https://api.anthropic.com",
        maxOutputTokens: null,
        syncedModels: ["claude-sonnet-4-5"],
        customModels: [],
        supportsModelListing: anthropicPreset?.supportsModelListing ?? true,
        apiKeyConfigured,
      },
    ],
  };
}

export function makeDefaultTerminalShells(platform: Platform): TerminalShellsDto {
  if (platform === "windows") {
    const pwsh: TerminalShellOptionDto = {
      id: "pwsh",
      label: "PowerShell 7",
      syntax: "powerShell",
      available: true,
      path: "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
    };
    return {
      selected: null,
      effective: { ...pwsh },
      selectedUnavailable: false,
      options: [
        pwsh,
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
      ],
    };
  }
  return {
    selected: null,
    effective: {
      id: "sh",
      label: "/bin/sh",
      syntax: "posix",
      available: true,
      path: "/bin/sh",
    },
    selectedUnavailable: false,
    options: [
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
    ],
  };
}

export function setupDesktopMock(options?: {
  platform?: Platform;
  apiKeyConfigured?: boolean;
  initialStatus?: RuntimeStatusDto;
  initialPolicy?: SecurityPolicyDto;
  initialTerminalShells?: TerminalShellsDto;
  initialSessions?: SessionSummaryDto[];
  initialMessages?: Record<string, ChatMessageDto[]>;
  deferInitialList?: boolean;
  failRuntimeStatus?: IpcError;
  failSecurityPolicy?: IpcError;
  failTerminalShells?: IpcError;
  failNextListSessions?: IpcError;
  failNextDetail?: IpcError;
}): DesktopTestHarness {
  let status: RuntimeStatusDto =
    options?.initialStatus ??
    makeDefaultStatus(options?.platform ?? "windows", options?.apiKeyConfigured ?? true);
  let terminalShells: TerminalShellsDto =
    options?.initialTerminalShells ?? makeDefaultTerminalShells(status.platform);
  let policy: SecurityPolicyDto = options?.initialPolicy ?? {
    builtinDefaults: {
      fileRead: "allow",
      fileList: "allow",
      fileWrite: "allow",
      fileEdit: "allow",
      terminalExec: "allow",
    },
    customRules: [],
    deniedPathPatterns: [...DEFAULT_DENIED_PATTERNS],
    defaultDeniedPathPatterns: [...DEFAULT_DENIED_PATTERNS],
    enableHighRiskCommandBaseline: true,
  };

  const sessionMap = new Map<string, SessionSummaryDto>();
  const messagesMap = new Map<string, ChatMessageDto[]>();
  const activeRunSessions = new Set<string>();
  const runAssistantBuffer = new Map<string, { sessionId: string; text: string }>();

  for (const s of options?.initialSessions ?? []) {
    sessionMap.set(s.id, { ...s });
    messagesMap.set(s.id, [...(options?.initialMessages?.[s.id] ?? [])]);
  }

  const callbacks = new Map<number, (packet: ChannelPacket) => void>();
  const nextIndices = new Map<number, number>();
  const channels = new Map<string, string>();
  const sendInputs: SendMessageInput[] = [];
  const cancelInputs: CancelRunInput[] = [];
  const saveProfileInputs: SaveProviderProfileInput[] = [];
  const deleteProfileInputs: DeleteProviderProfileInput[] = [];
  const setActiveModelInputs: SetActiveModelInput[] = [];
  const setEffortInputs: SetReasoningEffortInput[] = [];
  const setFavoriteInputs: SetModelFavoriteInput[] = [];
  const setMaxStepsInputs: SetMaxStepsInput[] = [];
  const setTerminalShellInputs: SetTerminalShellInput[] = [];
  const syncModelsInputs: SyncProviderModelsInput[] = [];
  const refreshModelsInputs: RefreshProviderModelsInput[] = [];
  const testModelInputs: TestProviderModelInput[] = [];
  const savePolicyInputs: SaveSecurityPolicyInput[] = [];
  const renameInputs: RenameSessionInput[] = [];
  const deleteInputs: SessionIdInput[] = [];
  const workspaceInputs: SetSessionWorkspaceInput[] = [];
  const resolveApprovalInputs: ResolveApprovalInput[] = [];
  const previewRewindInputs: RewindSessionInput[] = [];
  const rewindSessionInputs: RewindSessionInput[] = [];
  const dialogPaths: Array<string | null> = [];
  const resolveApprovalQueue: Array<{ resolved?: boolean; error?: IpcError }> = [];
  const deferredDetails: DeferredDetailRequest[] = [];
  const deferredRefreshes: DeferredRefreshRequest[] = [];
  let nextCbId = 1;
  let runSeq = 0;
  let sessionSeq = 0;
  let msgSeq = 0;
  let deferFirstList = Boolean(options?.deferInitialList);
  let windowMaximized = false;

  function sortedSessions(): SessionSummaryDto[] {
    return [...sessionMap.values()]
      .map((s) => ({ ...s, isActive: activeRunSessions.has(s.id) }))
      .sort((a, b) => b.updatedAtMs - a.updatedAtMs || b.createdAtMs - a.createdAtMs || a.id.localeCompare(b.id));
  }

  function convergeRefs(profiles: readonly ProviderProfileDto[], refs: readonly ModelRefDto[], limit?: number): ModelRefDto[] {
    const out: ModelRefDto[] = [];
    const seen = new Set<string>();
    for (const ref of refs) {
      if (limit !== undefined && out.length >= limit) break;
      const profile = profiles.find((p) => p.id === ref.profileId);
      const valid = Boolean(profile && (profile.syncedModels.includes(ref.model) || profile.customModels.includes(ref.model)));
      const key = `${ref.profileId}:${ref.model}`;
      if (valid && !seen.has(key)) {
        seen.add(key);
        out.push({ ...ref });
      }
    }
    return out;
  }

  function recordRecent(refs: readonly ModelRefDto[], profileId: string, model: string): ModelRefDto[] {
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

  const harness: DesktopTestHarness = {
    invoke: vi.fn<InvokeFn>(),
    channels,
    messagesBySession: messagesMap,
    sendInputs,
    cancelInputs,
    saveProfileInputs,
    deleteProfileInputs,
    setActiveModelInputs,
    setEffortInputs,
    setFavoriteInputs,
    setMaxStepsInputs,
    setTerminalShellInputs,
    syncModelsInputs,
    refreshModelsInputs,
    testModelInputs,
    savePolicyInputs,
    renameInputs,
    deleteInputs,
    workspaceInputs,
    resolveApprovalInputs,
    previewRewindInputs,
    rewindSessionInputs,
    dialogPaths,
    resolveApprovalQueue,
    deferredDetails,
    deferredRefreshes,
    failRuntimeStatus: options?.failRuntimeStatus,
    failSecurityPolicy: options?.failSecurityPolicy,
    failTerminalShells: options?.failTerminalShells,
    failNextListSessions: options?.failNextListSessions,
    failNextDetail: options?.failNextDetail,
    setStatus(next) {
      status = next;
    },
    emit(runId, envelope) {
      if (envelope.type === "text_delta") {
        const buf = runAssistantBuffer.get(runId);
        if (buf) buf.text += envelope.delta;
      } else if (envelope.type === "run_finished") {
        const buf = runAssistantBuffer.get(runId);
        if (buf) {
          activeRunSessions.delete(buf.sessionId);
          if (buf.text.length > 0) {
            const list = messagesMap.get(buf.sessionId) ?? [];
            list.push({
              id: `persisted-a-${++msgSeq}`,
              role: "assistant",
              content: buf.text,
              createdAtMs: envelope.finishedAtMs,
              status: envelope.outcome,
            });
            messagesMap.set(buf.sessionId, list);
          }
          runAssistantBuffer.delete(runId);
        }
      }

      const token = channels.get(runId);
      if (!token) throw new Error(`未找到 runId=${runId} 对应的 Channel`);
      const match = /^__CHANNEL__:(\d+)$/.exec(token);
      const id = Number(match?.[1]);
      const cb = callbacks.get(id);
      const index = nextIndices.get(id) ?? 0;
      nextIndices.set(id, index + 1);
      act(() => {
        cb?.({ index, message: envelope });
      });
    },
  };

  harness.invoke.mockImplementation((cmd: string, args: Record<string, unknown> = {}) => {
    switch (cmd) {
      case "app_info":
        return Promise.resolve({
          coreName: "agent-core",
          coreVersion: "0.1.0",
          shellVersion: "0.2.0",
        });
      case "get_runtime_status":
        if (harness.failRuntimeStatus) {
          return Promise.reject(harness.failRuntimeStatus);
        }
        return Promise.resolve(cloneStatus());
      case "get_security_policy":
        if (harness.failSecurityPolicy) {
          return Promise.reject(harness.failSecurityPolicy);
        }
        return Promise.resolve({
          ...policy,
          builtinDefaults: { ...policy.builtinDefaults },
          customRules: policy.customRules.map((r) => ({ ...r })),
          deniedPathPatterns: [...policy.deniedPathPatterns],
          defaultDeniedPathPatterns: [...policy.defaultDeniedPathPatterns],
        });
      case "save_security_policy": {
        const input = args.input as SaveSecurityPolicyInput;
        savePolicyInputs.push(input);
        policy = {
          ...policy,
          builtinDefaults: { ...input.builtinDefaults },
          customRules: input.customRules.map((r) => ({ ...r })),
          deniedPathPatterns: [...input.deniedPathPatterns],
          enableHighRiskCommandBaseline: true,
        };
        return Promise.resolve({
          ...policy,
          builtinDefaults: { ...policy.builtinDefaults },
          customRules: policy.customRules.map((r) => ({ ...r })),
          deniedPathPatterns: [...policy.deniedPathPatterns],
          defaultDeniedPathPatterns: [...policy.defaultDeniedPathPatterns],
        });
      }
      case "list_sessions": {
        if (harness.failNextListSessions) {
          const err = harness.failNextListSessions;
          harness.failNextListSessions = undefined;
          return Promise.reject(err);
        }
        if (deferFirstList) {
          deferFirstList = false;
          return new Promise<SessionSummaryDto[]>((resolve) => {
            harness.resolveDeferredList = () => {
              harness.resolveDeferredList = undefined;
              resolve(sortedSessions());
            };
          });
        }
        return Promise.resolve(sortedSessions());
      }
      case "get_session_detail": {
        if (harness.failNextDetail) {
          const err = harness.failNextDetail;
          harness.failNextDetail = undefined;
          return Promise.reject(err);
        }
        const input = args.input as SessionIdInput;
        const found = sessionMap.get(input.sessionId);
        if (!found) {
          return Promise.reject({
            code: "INVALID_INPUT",
            message: `会话 \`${input.sessionId}\` 不存在`,
            retryable: false,
          });
        }
        // 在请求发出时即冻结快照（模拟后端在发送新消息前读取到的旧磁盘状态），供并发乱序测试验证。
        const snapshot: SessionDetailDto = {
          session: { ...found, isActive: activeRunSessions.has(found.id) },
          messages: (messagesMap.get(found.id) ?? []).map((m) => ({
            ...m,
            ...(m.role === "assistant" ? { status: "completed" as const } : {}),
          })),
          isActive: activeRunSessions.has(found.id),
        };
        if (harness.deferDetailFor?.has(input.sessionId)) {
          return new Promise<SessionDetailDto>((resolve) => {
            deferredDetails.push({
              sessionId: input.sessionId,
              resolve: () => resolve(snapshot),
            });
          });
        }
        return Promise.resolve(snapshot);
      }
      case "rename_session": {
        const input = args.input as RenameSessionInput;
        renameInputs.push(input);
        const trimmed = input.title.trim();
        if (trimmed.length === 0) {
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
        const found = sessionMap.get(input.sessionId);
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
          isActive: activeRunSessions.has(found.id),
        };
        sessionMap.set(found.id, updated);
        return Promise.resolve(updated);
      }
      case "plugin:dialog|open":
        if (harness.failNextDialogOpen) {
          const err = harness.failNextDialogOpen;
          harness.failNextDialogOpen = undefined;
          return Promise.reject(err);
        }
        return Promise.resolve(dialogPaths.length > 0 ? (dialogPaths.shift() ?? null) : null);
      case "set_session_workspace": {
        const input = args.input as SetSessionWorkspaceInput;
        workspaceInputs.push(input);
        if (harness.failNextWorkspace) {
          const err = harness.failNextWorkspace;
          harness.failNextWorkspace = undefined;
          return Promise.reject(err);
        }
        const found = sessionMap.get(input.sessionId);
        if (!found) {
          return Promise.reject({
            code: "INVALID_INPUT",
            message: `会话 \`${input.sessionId}\` 不存在`,
            retryable: false,
          });
        }
        const updated: SessionSummaryDto = {
          id: found.id,
          title: found.title,
          ...(found.model !== undefined ? { model: found.model } : {}),
          ...(input.workspaceRoot ? { workspaceRoot: input.workspaceRoot } : {}),
          createdAtMs: found.createdAtMs,
          updatedAtMs: found.updatedAtMs,
          isActive: activeRunSessions.has(found.id),
        };
        sessionMap.set(found.id, updated);
        return Promise.resolve(updated);
      }
      case "resolve_approval": {
        const input = args.input as ResolveApprovalInput;
        resolveApprovalInputs.push(input);
        const planned = resolveApprovalQueue.shift();
        if (planned?.error) {
          return Promise.reject(planned.error);
        }
        return Promise.resolve({ resolved: planned?.resolved ?? true });
      }
      case "delete_session": {
        const input = args.input as SessionIdInput;
        deleteInputs.push(input);
        if (harness.failNextDelete) {
          const err = harness.failNextDelete;
          harness.failNextDelete = undefined;
          return Promise.reject(err);
        }
        if (activeRunSessions.has(input.sessionId)) {
          return Promise.reject({
            code: "RUN_ALREADY_ACTIVE",
            message: "会话正在生成中，无法删除",
            retryable: false,
          });
        }
        const deleted = sessionMap.delete(input.sessionId);
        messagesMap.delete(input.sessionId);
        return Promise.resolve({ deleted });
      }
      case "save_provider_profile": {
        const input = args.input as SaveProviderProfileInput;
        saveProfileInputs.push(input);
        if (harness.failNextSave) {
          const err = harness.failNextSave;
          harness.failNextSave = undefined;
          return Promise.reject(err);
        }
        const existingIdx = status.profiles.findIndex((p) => p.id === input.id);
        const existingProfile = existingIdx >= 0 ? status.profiles[existingIdx] : undefined;
        const prevConfigured = existingProfile?.apiKeyConfigured ?? false;
        const matchedPreset =
          input.preset === "custom"
            ? undefined
            : status.providerPresets.find((preset) => preset.id === input.preset);
        const resolvedProtocol: ProtocolKind =
          input.preset === "custom"
            ? (input.custom?.protocol ?? "anthropic_messages")
            : (matchedPreset?.protocol ?? "anthropic_messages");
        const resolvedBaseUrl =
          input.preset === "custom"
            ? (input.custom?.baseUrl ?? "")
            : (matchedPreset?.baseUrl ?? "");
        const resolvedSupportsListing =
          input.preset === "custom" ? true : (matchedPreset?.supportsModelListing ?? true);
        const nextProfile: ProviderProfileDto = {
          id: input.id,
          name: input.name,
          preset: input.preset,
          protocol: resolvedProtocol,
          baseUrl: resolvedBaseUrl,
          ...(input.preset === "custom" && input.custom ? { custom: { ...input.custom } } : {}),
          maxOutputTokens:
            resolvedProtocol === "anthropic_messages" ? (input.maxOutputTokens ?? null) : null,
          syncedModels: [...input.syncedModels],
          customModels: [...input.customModels],
          supportsModelListing: resolvedSupportsListing,
          apiKeyConfigured: input.clearApiKey
            ? false
            : input.apiKey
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
          favoriteModels: convergeRefs(nextProfiles, status.favoriteModels),
          recentModels: convergeRefs(nextProfiles, status.recentModels, 10),
        };
        return Promise.resolve(cloneStatus());
      }
      case "delete_provider_profile": {
        const input = args.input as DeleteProviderProfileInput;
        deleteProfileInputs.push(input);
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
          favoriteModels: convergeRefs(nextProfiles, status.favoriteModels),
          recentModels: convergeRefs(nextProfiles, status.recentModels, 10),
        };
        return Promise.resolve(cloneStatus());
      }
      case "set_active_model": {
        const input = args.input as SetActiveModelInput;
        setActiveModelInputs.push(input);
        status = {
          ...status,
          activeProfileId: input.profileId,
          activeModel: input.model,
        };
        return Promise.resolve(cloneStatus());
      }
      case "set_model_favorite": {
        const input = args.input as SetModelFavoriteInput;
        setFavoriteInputs.push(input);
        const nextFavorites = input.favorite
          ? status.favoriteModels.some(
              (item) => item.profileId === input.profileId && item.model === input.model,
            )
            ? status.favoriteModels
            : [...status.favoriteModels, { profileId: input.profileId, model: input.model }]
          : status.favoriteModels.filter(
              (item) => !(item.profileId === input.profileId && item.model === input.model),
            );
        status = {
          ...status,
          favoriteModels: convergeRefs(status.profiles, nextFavorites),
        };
        return Promise.resolve(cloneStatus());
      }
      case "set_reasoning_effort": {
        const input = args.input as SetReasoningEffortInput;
        setEffortInputs.push(input);
        status = {
          ...status,
          reasoningEffort: input.effort,
        };
        return Promise.resolve(cloneStatus());
      }
      case "set_max_steps": {
        const input = args.input as SetMaxStepsInput;
        setMaxStepsInputs.push(input);
        status = {
          ...status,
          maxSteps: input.maxSteps,
        };
        return Promise.resolve(cloneStatus());
      }
      case "get_terminal_shells": {
        if (harness.failTerminalShells) {
          return Promise.reject(harness.failTerminalShells);
        }
        return Promise.resolve({
          selected: terminalShells.selected,
          effective: terminalShells.effective ? { ...terminalShells.effective } : null,
          selectedUnavailable: terminalShells.selectedUnavailable,
          options: terminalShells.options.map((opt) => ({ ...opt })),
        });
      }
      case "set_terminal_shell": {
        const input = args.input as SetTerminalShellInput;
        setTerminalShellInputs.push(input);
        if (harness.failNextSetTerminalShell) {
          const err = harness.failNextSetTerminalShell;
          harness.failNextSetTerminalShell = undefined;
          return Promise.reject(err);
        }
        if (input.shell === null) {
          const autoEffective =
            status.platform === "windows"
              ? (terminalShells.options.find((opt) => opt.id === "pwsh" && opt.available) ??
                terminalShells.options.find(
                  (opt) => opt.id === "windowsPowerShell" && opt.available,
                ) ??
                null)
              : {
                  id: "sh" as const,
                  label: "/bin/sh",
                  syntax: "posix" as const,
                  available: true,
                  path: "/bin/sh",
                };
          terminalShells = {
            ...terminalShells,
            selected: null,
            effective: autoEffective ? { ...autoEffective } : null,
            selectedUnavailable: false,
          };
        } else {
          const matched = terminalShells.options.find(
            (opt) => opt.id === input.shell && opt.available,
          );
          if (!matched) {
            return Promise.reject({
              code: "INVALID_INPUT",
              message: `当前系统未检测到可用的「${input.shell}」`,
              retryable: false,
            });
          }
          terminalShells = {
            ...terminalShells,
            selected: input.shell,
            effective: { ...matched },
            selectedUnavailable: false,
          };
        }
        return Promise.resolve({
          selected: terminalShells.selected,
          effective: terminalShells.effective ? { ...terminalShells.effective } : null,
          selectedUnavailable: terminalShells.selectedUnavailable,
          options: terminalShells.options.map((opt) => ({ ...opt })),
        });
      }
      case "sync_provider_models": {
        const input = args.input as SyncProviderModelsInput;
        syncModelsInputs.push(input);
        return Promise.resolve({
          models: harness.syncModelsResult ?? ["claude-sonnet-4-5", "claude-opus-4-1"],
        });
      }
      case "refresh_provider_models": {
        const input = args.input as RefreshProviderModelsInput;
        refreshModelsInputs.push(input);
        const buildRefreshedStatus = (models: string[], overrideName?: string): RuntimeStatusDto => {
          const nextProfiles = status.profiles.map((p) => {
            if (p.id !== input.profileId) return p;
            return {
              ...p,
              ...(overrideName !== undefined ? { name: overrideName } : {}),
              syncedModels: [...models],
            };
          });
          const updatedProfile = nextProfiles.find((p) => p.id === input.profileId);
          const available = updatedProfile
            ? [...updatedProfile.syncedModels, ...updatedProfile.customModels]
            : [];
          let nextActiveModel = status.activeModel;
          if (status.activeProfileId === input.profileId) {
            if (!nextActiveModel || !available.includes(nextActiveModel)) {
              nextActiveModel = available[0] ?? null;
            }
          }
          const nextStatus: RuntimeStatusDto = {
            ...cloneStatus(),
            profiles: nextProfiles,
            activeModel: nextActiveModel,
            favoriteModels: convergeRefs(nextProfiles, status.favoriteModels),
            recentModels: convergeRefs(nextProfiles, status.recentModels, 10),
          };
          status = nextStatus;
          return cloneStatus();
        };

        if (harness.deferRefresh) {
          return new Promise<RuntimeStatusDto>((resolve, reject) => {
            deferredRefreshes.push({
              profileId: input.profileId,
              resolve: (models, overrideName) => {
                resolve(
                  buildRefreshedStatus(
                    models ?? harness.refreshModelsResult ?? ["claude-sonnet-4-5", "claude-opus-4-1"],
                    overrideName,
                  ),
                );
              },
              reject: (error) => reject(error),
            });
          });
        }
        if (harness.failNextRefresh) {
          const err = harness.failNextRefresh;
          harness.failNextRefresh = undefined;
          return Promise.reject(err);
        }
        return Promise.resolve(
          buildRefreshedStatus(
            harness.refreshModelsResult ?? ["claude-sonnet-4-5", "claude-opus-4-1"],
          ),
        );
      }
      case "test_provider_model": {
        const input = args.input as TestProviderModelInput;
        testModelInputs.push(input);
        if (harness.failNextTestModel) {
          const err = harness.failNextTestModel;
          harness.failNextTestModel = undefined;
          return Promise.reject(err);
        }
        return Promise.resolve({
          model: input.model.trim(),
          latencyMs: harness.testModelLatencyMs ?? 142,
        });
      }
      case "send_message": {
        const input = args.input as SendMessageInput;
        sendInputs.push(input);
        if (harness.failNextSend) {
          const err = harness.failNextSend;
          harness.failNextSend = undefined;
          return Promise.reject(err);
        }
        const activeProfile = status.profiles.find((p) => p.id === status.activeProfileId) ?? null;
        if (!activeProfile || !status.activeModel) {
          return Promise.reject({
            code: "INVALID_INPUT",
            message: "尚未选择可用的模型连接配置",
            retryable: false,
          });
        }
        if (!activeProfile.apiKeyConfigured) {
          return Promise.reject({
            code: "MISSING_API_KEY",
            message: `系统钥匙串中未配置「${activeProfile.name}」的 API Key`,
            retryable: false,
          });
        }
        const runId = `run-${++runSeq}`;
        const sessionId = input.sessionId ?? `sess-${++sessionSeq}`;
        const now = Date.now();
        if (!sessionMap.has(sessionId)) {
          sessionMap.set(sessionId, {
            id: sessionId,
            title: input.content.trim().slice(0, 48) || "新对话",
            model: status.activeModel,
            ...(input.workspaceRoot ? { workspaceRoot: input.workspaceRoot } : {}),
            createdAtMs: now,
            updatedAtMs: now,
            isActive: true,
          });
          messagesMap.set(sessionId, []);
        } else {
          const existing = sessionMap.get(sessionId);
          if (existing) {
            sessionMap.set(sessionId, { ...existing, updatedAtMs: Math.max(existing.updatedAtMs, now) });
          }
        }
        const history = messagesMap.get(sessionId) ?? [];
        history.push({
          id: `persisted-u-${++msgSeq}`,
          role: "user",
          content: input.content,
          createdAtMs: now,
        });
        messagesMap.set(sessionId, history);

        activeRunSessions.add(sessionId);
        runAssistantBuffer.set(runId, { sessionId, text: "" });
        status = {
          ...status,
          recentModels: recordRecent(status.recentModels, activeProfile.id, status.activeModel),
        };

        const ch = args.onEvent as { toJSON: () => string };
        channels.set(runId, ch.toJSON());
        const ackWorkspace = sessionMap.get(sessionId)?.workspaceRoot;
        const ack: StartRunAck = {
          sessionId,
          runId,
          ...(ackWorkspace !== undefined ? { workspaceRoot: ackWorkspace } : {}),
        };
        if (harness.deferNextSend) {
          harness.deferNextSend = false;
          return new Promise<StartRunAck>((resolve) => {
            harness.resolveDeferredSend = () => {
              harness.resolveDeferredSend = undefined;
              resolve(ack);
            };
          });
        }
        return Promise.resolve(ack);
      }
      case "cancel_run": {
        const input = args.input as CancelRunInput;
        cancelInputs.push(input);
        return Promise.resolve({ accepted: true });
      }
      case "preview_rewind": {
        const input = args.input as RewindSessionInput;
        previewRewindInputs.push(input);
        if (harness.failNextPreviewRewind) {
          const err = harness.failNextPreviewRewind;
          harness.failNextPreviewRewind = undefined;
          return Promise.reject(err);
        }
        const history = messagesMap.get(input.sessionId) ?? [];
        const targetIdx = history.findIndex((item) => item.id === input.messageId);
        const target = targetIdx >= 0 ? history[targetIdx] : undefined;
        if (!target || target.role !== "user") {
          return Promise.reject({
            code: "INVALID_INPUT",
            message: "目标用户消息不存在",
            retryable: false,
          });
        }
        const removedUserTurns = history
          .slice(targetIdx)
          .filter((item) => item.role === "user").length;
        const preview: RewindPreviewDto = {
          sessionId: input.sessionId,
          messageId: input.messageId,
          targetContent: target.content,
          removedUserTurns,
          subsequentUserTurns: Math.max(0, removedUserTurns - 1),
          affectedFiles: [],
          hasTerminalExec: false,
          ...harness.rewindPreviews?.[input.messageId],
        };
        if (harness.deferNextPreviewRewind) {
          harness.deferNextPreviewRewind = false;
          return new Promise<RewindPreviewDto>((resolve, reject) => {
            harness.resolveDeferredPreviewRewind = () => {
              harness.resolveDeferredPreviewRewind = undefined;
              harness.rejectDeferredPreviewRewind = undefined;
              resolve(preview);
            };
            harness.rejectDeferredPreviewRewind = (error) => {
              harness.resolveDeferredPreviewRewind = undefined;
              harness.rejectDeferredPreviewRewind = undefined;
              reject(error);
            };
          });
        }
        return Promise.resolve(preview);
      }
      case "rewind_session": {
        const input = args.input as RewindSessionInput;
        rewindSessionInputs.push(input);
        if (harness.failNextRewindSession) {
          const err = harness.failNextRewindSession;
          harness.failNextRewindSession = undefined;
          return Promise.reject(err);
        }
        const session = sessionMap.get(input.sessionId);
        if (!session) {
          return Promise.reject({
            code: "INVALID_INPUT",
            message: `会话 \`${input.sessionId}\` 不存在`,
            retryable: false,
          });
        }
        const history = messagesMap.get(input.sessionId) ?? [];
        const targetIdx = history.findIndex((item) => item.id === input.messageId);
        const target = targetIdx >= 0 ? history[targetIdx] : undefined;
        if (!target || target.role !== "user") {
          return Promise.reject({
            code: "INVALID_INPUT",
            message: "目标用户消息不存在",
            retryable: false,
          });
        }
        const remaining = history.slice(0, targetIdx);
        messagesMap.set(input.sessionId, remaining);
        const lastTs =
          remaining.length > 0
            ? (remaining[remaining.length - 1]?.createdAtMs ?? session.createdAtMs)
            : session.createdAtMs;
        const updatedSession: SessionSummaryDto = {
          ...session,
          updatedAtMs: Math.max(session.createdAtMs, lastTs),
          isActive: false,
        };
        sessionMap.set(input.sessionId, updatedSession);
        const override = harness.rewindPreviews?.[input.messageId];
        const files = override?.affectedFiles ?? [];
        const result: RewindSessionResultDto = {
          detail: {
            session: updatedSession,
            messages: remaining.map((m) => ({
              ...m,
              ...(m.role === "assistant" && !m.status ? { status: "completed" as const } : {}),
            })),
            isActive: false,
          },
          restoredPrompt: target.content,
          restoredFileCount: files.filter((f) => f.action === "restore").length,
          deletedFileCount: files.filter((f) => f.action === "delete").length,
          skippedUnrestorableCount: files.filter((f) => f.action === "unrestorable").length,
        };
        return Promise.resolve(result);
      }
      case "plugin:window|is_maximized":
        return Promise.resolve(windowMaximized);
      case "plugin:window|toggle_maximize":
      case "plugin:window|internal_toggle_maximize":
        windowMaximized = !windowMaximized;
        return Promise.resolve(undefined);
      default:
        return Promise.resolve(undefined);
    }
  });

  const win = window as TauriTestWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = {
    invoke: harness.invoke,
    transformCallback(cb) {
      const id = nextCbId++;
      if (cb) callbacks.set(id, cb);
      nextIndices.set(id, 0);
      return id;
    },
    unregisterCallback(id) {
      callbacks.delete(id);
    },
    metadata: {
      currentWindow: { label: "main" },
      currentWebview: { label: "main", windowLabel: "main" },
    },
  };

  return harness;
}

export function resetDesktopTestEnv(): void {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
  window.localStorage.clear();
  delete document.documentElement.dataset.theme;
  window.history.replaceState(null, "", "/");
}

/** 单次 click + paste 填入文本，保留真实焦点与可用态检查，避免逐字符重渲染整棵 App 树。 */
export async function pasteInto(element: Element, value: string): Promise<void> {
  const user = userEvent.setup();
  await user.click(element);
  if (value) {
    await user.paste(value);
  }
}

/** 填入文本并触发真实 Enter 键提交（用于对话输入舱发送测试）。 */
export async function submitText(element: Element, value: string): Promise<void> {
  const user = userEvent.setup();
  await user.click(element);
  if (value) {
    await user.paste(value);
  }
  await user.keyboard("{Enter}");
}
