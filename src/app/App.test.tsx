import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { StepTimeline } from "@/features/chat/StepTimeline";
import type * as StepTimelineModule from "@/features/chat/StepTimeline";
import { THEME_STORAGE_KEY } from "@/lib/theme";

vi.mock("@/features/chat/StepTimeline", async (importOriginal) => {
  const actual = await importOriginal<typeof StepTimelineModule>();
  return {
    ...actual,
    StepTimeline: vi.fn(actual.StepTimeline),
  };
});
import type {
  CancelRunInput,
  ChatMessageDto,
  ChatStreamEnvelope,
  RenameSessionInput,
  ResolveApprovalInput,
  SendMessageInput,
  SessionDetailDto,
  SessionIdInput,
  SessionSummaryDto,
  SetSessionWorkspaceInput,
  StartRunAck,
  TokenUsageDto,
} from "@/types/ipc-chat";
import type { IpcError, Platform } from "@/types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type {
  DeleteProviderProfileInput,
  ProtocolKind,
  ProviderPresetDto,
  ProviderProfileDto,
  ReasoningEffort,
  RefreshProviderModelsInput,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetActiveModelInput,
  SetMaxStepsInput,
  SetModelReasoningEffortInput,
  SyncProviderModelsInput,
  TestProviderModelInput,
} from "@/types/ipc-provider";

import { App } from "./App";
import APP_SOURCE from "./App.tsx?raw";

interface ChannelPacket {
  index: number;
  message?: unknown;
  end?: true;
}

interface TauriTestWindow extends Window {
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

interface DesktopTestHarness {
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
  setEffortInputs: SetModelReasoningEffortInput[];
  setMaxStepsInputs: SetMaxStepsInput[];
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

const DEFAULT_DENIED_PATTERNS = [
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

function supportedEffortsForProtocol(protocol: ProtocolKind): ReasoningEffort[] {
  return protocol === "anthropic_messages"
    ? ["low", "medium", "high", "xhigh", "max"]
    : ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
}

const TEST_PROVIDER_PRESETS: ProviderPresetDto[] = [
  { id: "anthropic", name: "Anthropic", protocol: "anthropic_messages", baseUrl: "https://api.anthropic.com", supportsModelListing: true, defaultModels: [] },
  { id: "openai", name: "OpenAI", protocol: "openai_responses", baseUrl: "https://api.openai.com", supportsModelListing: true, defaultModels: [] },
  { id: "deepseek", name: "DeepSeek", protocol: "openai_chat_completions", baseUrl: "https://api.deepseek.com", supportsModelListing: true, defaultModels: [] },
  { id: "openrouter", name: "OpenRouter", protocol: "openai_chat_completions", baseUrl: "https://openrouter.ai/api", supportsModelListing: true, defaultModels: [] },
  { id: "moonshot", name: "Moonshot（Kimi）", protocol: "openai_chat_completions", baseUrl: "https://api.moonshot.cn", supportsModelListing: true, defaultModels: [] },
  { id: "zhipu", name: "智谱", protocol: "openai_chat_completions", baseUrl: "https://open.bigmodel.cn/api/paas", supportsModelListing: false, defaultModels: ["glm-5.4"] },
  { id: "dashscope", name: "通义（DashScope）", protocol: "openai_chat_completions", baseUrl: "https://dashscope.aliyuncs.com/compatible-mode", supportsModelListing: false, defaultModels: ["qwen4-max", "qwen3.7-plus", "qwen3.8-flash"] },
];

function makeDefaultStatus(platform: Platform, apiKeyConfigured: boolean): RuntimeStatusDto {
  const presets = TEST_PROVIDER_PRESETS.map((preset) => ({
    ...preset,
    defaultModels: [...preset.defaultModels],
  }));
  const anthropicPreset = presets.find((preset) => preset.id === "anthropic");
  return {
    platform,
    activeProfileId: "anthropic-default",
    activeModel: "claude-sonnet-4-5",
    maxSteps: null,
    providerPresets: presets,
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
        reasoningEfforts: {},
        supportedReasoningEfforts: supportedEffortsForProtocol("anthropic_messages"),
        supportsModelListing: anthropicPreset?.supportsModelListing ?? true,
        apiKeyConfigured,
      },
    ],
  };
}

function setupDesktopMock(options?: {
  platform?: Platform;
  apiKeyConfigured?: boolean;
  initialStatus?: RuntimeStatusDto;
  initialPolicy?: SecurityPolicyDto;
  initialSessions?: SessionSummaryDto[];
  initialMessages?: Record<string, ChatMessageDto[]>;
  deferInitialList?: boolean;
  failRuntimeStatus?: IpcError;
  failSecurityPolicy?: IpcError;
  failNextListSessions?: IpcError;
  failNextDetail?: IpcError;
}): DesktopTestHarness {
  let status: RuntimeStatusDto =
    options?.initialStatus ??
    makeDefaultStatus(options?.platform ?? "windows", options?.apiKeyConfigured ?? true);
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
  const setEffortInputs: SetModelReasoningEffortInput[] = [];
  const setMaxStepsInputs: SetMaxStepsInput[] = [];
  const syncModelsInputs: SyncProviderModelsInput[] = [];
  const refreshModelsInputs: RefreshProviderModelsInput[] = [];
  const testModelInputs: TestProviderModelInput[] = [];
  const savePolicyInputs: SaveSecurityPolicyInput[] = [];
  const renameInputs: RenameSessionInput[] = [];
  const deleteInputs: SessionIdInput[] = [];
  const workspaceInputs: SetSessionWorkspaceInput[] = [];
  const resolveApprovalInputs: ResolveApprovalInput[] = [];
  const dialogPaths: Array<string | null> = [];
  const resolveApprovalQueue: Array<{ resolved?: boolean; error?: IpcError }> = [];
  const deferredDetails: DeferredDetailRequest[] = [];
  const deferredRefreshes: DeferredRefreshRequest[] = [];
  let nextCbId = 1;
  let runSeq = 0;
  let sessionSeq = 0;
  let msgSeq = 0;
  let deferFirstList = Boolean(options?.deferInitialList);

  function sortedSessions(): SessionSummaryDto[] {
    return [...sessionMap.values()]
      .map((s) => ({ ...s, isActive: activeRunSessions.has(s.id) }))
      .sort((a, b) => b.updatedAtMs - a.updatedAtMs || b.createdAtMs - a.createdAtMs || a.id.localeCompare(b.id));
  }

  function cloneStatus(): RuntimeStatusDto {
    return {
      ...status,
      providerPresets: status.providerPresets.map((preset) => ({
        ...preset,
        defaultModels: [...preset.defaultModels],
      })),
      profiles: status.profiles.map((p) => ({
        ...p,
        ...(p.custom ? { custom: { ...p.custom } } : {}),
        syncedModels: [...p.syncedModels],
        customModels: [...p.customModels],
        reasoningEfforts: { ...p.reasoningEfforts },
        supportedReasoningEfforts: [...p.supportedReasoningEfforts],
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
    setMaxStepsInputs,
    syncModelsInputs,
    refreshModelsInputs,
    testModelInputs,
    savePolicyInputs,
    renameInputs,
    deleteInputs,
    workspaceInputs,
    resolveApprovalInputs,
    dialogPaths,
    resolveApprovalQueue,
    deferredDetails,
    deferredRefreshes,
    failRuntimeStatus: options?.failRuntimeStatus,
    failSecurityPolicy: options?.failSecurityPolicy,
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
        const supported = supportedEffortsForProtocol(resolvedProtocol);
        const availableSet = new Set([...input.syncedModels, ...input.customModels]);
        const nextEfforts: Record<string, ReasoningEffort> = {};
        if (existingProfile) {
          for (const [model, effort] of Object.entries(existingProfile.reasoningEfforts)) {
            if (availableSet.has(model) && supported.includes(effort)) {
              nextEfforts[model] = effort;
            }
          }
        }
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
          reasoningEfforts: nextEfforts,
          supportedReasoningEfforts: supported,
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
      case "set_model_reasoning_effort": {
        const input = args.input as SetModelReasoningEffortInput;
        setEffortInputs.push(input);
        status = {
          ...status,
          profiles: status.profiles.map((p) => {
            if (p.id !== input.profileId) return p;
            const next: Record<string, ReasoningEffort> =
              input.effort === null
                ? Object.fromEntries(
                    Object.entries(p.reasoningEfforts).filter(([key]) => key !== input.model),
                  )
                : { ...p.reasoningEfforts, [input.model]: input.effort };
            return { ...p, reasoningEfforts: next };
          }),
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
        history.push({ id: `persisted-u-${++msgSeq}`, role: "user", content: input.content });
        messagesMap.set(sessionId, history);

        activeRunSessions.add(sessionId);
        runAssistantBuffer.set(runId, { sessionId, text: "" });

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

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
  window.localStorage.clear();
  delete document.documentElement.dataset.theme;
  window.history.replaceState(null, "", "/");
});

describe("App 入口与浏览器降级态", () => {
  it("无 Tauri 运行时访问 / 时渲染双栏降级工作台、隐藏三键且不挂载样板页", () => {
    render(<App />);

    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeInTheDocument();
    expect(screen.getByRole("banner")).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 1, name: "当前为浏览器预览模式" })).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("对话与本地工具仅在桌面应用中可用");
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();
    expect(document.querySelector("[data-design-specimen]")).toBeNull();
  });

  it("底部不渲染未开放占位入口且设置入口可用", async () => {
    render(<App />);

    for (const label of ["知识库", "插件", "用量与审计"]) {
      expect(screen.queryByRole("button", { name: new RegExp(label) })).not.toBeInTheDocument();
    }
    expect(screen.getByRole("button", { name: "设置" })).toBeEnabled();
    expect(screen.getByRole("heading", { level: 1, name: "当前为浏览器预览模式" })).toBeInTheDocument();
  });

  it("specimen 参数不是 1 时同样不挂载样板页", () => {
    window.history.replaceState(null, "", "/?specimen=true");
    render(<App />);

    expect(screen.getByRole("heading", { level: 1, name: "当前为浏览器预览模式" })).toBeInTheDocument();
    expect(document.querySelector("[data-design-specimen]")).toBeNull();
  });

  it("开发态访问 /?specimen=1 时懒加载样板页，且不渲染默认工作台", async () => {
    window.history.replaceState(null, "", "/?specimen=1");
    const { container } = render(<App />);

    expect(await screen.findByRole("group", { name: "主题" })).toBeInTheDocument();
    expect(container.querySelector("[data-design-specimen]")).not.toBeNull();
    expect(screen.queryByRole("heading", { level: 1, name: "当前为浏览器预览模式" })).not.toBeInTheDocument();
  });
});

describe("App 桌面工作台：跨平台窗口、设置、流式对话与多会话管理", () => {
  it("Windows 渲染三键，macOS 隐藏三键并在左栏与收折顶栏预留安全距", async () => {
    setupDesktopMock({ platform: "macos", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();

    const sidebar = screen.getByRole("navigation", { name: "侧栏" });
    expect(sidebar.querySelector("[data-tauri-drag-region]")).toHaveClass("pl-[72px]");

    await userEvent.click(screen.getByRole("button", { name: "收起侧栏" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).not.toBeInTheDocument();
    expect(screen.getByRole("banner")).toHaveClass("pl-[72px]");
    expect(screen.getByRole("button", { name: "展开侧栏" })).toBeInTheDocument();
  });

  it("独立设置页隐藏对话侧栏、支持多 Tab 与主题自定义 Select、钥匙串配置、报错保留状态且 localStorage 零密钥", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: false });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "尚未配置 API 密钥" });
    expect(screen.getByRole("button", { name: "最小化" })).toBeInTheDocument();

    // 从缺密钥空态点击“前往设置”直接进入独立设置全页并落到“模型广场”Tab，聊天侧栏隐藏。
    await userEvent.click(screen.getByRole("button", { name: "前往设置" }));
    expect(await screen.findByRole("heading", { level: 1, name: "模型广场" })).toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "侧栏" })).not.toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "设置导航" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "最小化" })).toBeInTheDocument();

    // 切到“关于”Tab 检查桌面运行时信息，再切到“通用”Tab 用主题预览卡切深色主题。
    await userEvent.click(screen.getByRole("tab", { name: "关于" }));
    expect(await screen.findByText("agent-core 0.1.0")).toBeVisible();

    await userEvent.click(screen.getByRole("tab", { name: "通用" }));
    const themeGroup = screen.getByRole("radiogroup", { name: "主题外观" });
    await userEvent.click(within(themeGroup).getByRole("radio", { name: "深色" }));
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");

    // 切回“模型广场”打开默认配置弹窗，保存密钥后自动关闭并校验重开密码框清空与 localStorage 零密钥。
    await userEvent.click(screen.getByRole("tab", { name: "模型广场" }));
    expect(screen.getByText("未配密钥")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    let editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await userEvent.type(within(editDialog).getByLabelText("API 密钥"), "sk-ant-super-secret-value");
    await userEvent.click(within(editDialog).getByRole("button", { name: "保存配置" }));

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(screen.queryByText("未配密钥")).toBeNull();
    for (let i = 0; i < window.localStorage.length; i += 1) {
      const k = window.localStorage.key(i) ?? "";
      const v = window.localStorage.getItem(k) ?? "";
      expect(k).toBe(THEME_STORAGE_KEY);
      expect(v).not.toContain("sk-ant");
    }

    await userEvent.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    expect((within(editDialog).getByLabelText("API 密钥") as HTMLInputElement).value).toBe("");
    expect(within(editDialog).getByLabelText("API 密钥")).toHaveAttribute(
      "placeholder",
      "已配置，留空保持不变",
    );
    expect(within(editDialog).getByRole("button", { name: "清除" })).toBeVisible();
    expect(within(editDialog).queryByLabelText("Base URL")).toBeNull();
    await userEvent.click(within(editDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    // 在新建自定义服务商弹窗中提交非法 Base URL，报错时弹窗保持打开并展示 role=alert。
    await userEvent.click(screen.getByRole("button", { name: "添加服务商" }));
    const customDialog = screen.getByRole("dialog", { name: "添加服务商" });
    await userEvent.click(within(customDialog).getByRole("combobox", { name: "服务商" }));
    await userEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: "自定义" }));
    harness.failNextSave = {
      code: "INVALID_INPUT",
      message: "baseUrl 仅允许 http:// 或 https:// 协议",
      retryable: false,
    };
    await userEvent.type(within(customDialog).getByLabelText("配置名称"), "自定义错误测试");
    const urlInput = within(customDialog).getByLabelText("Base URL");
    await userEvent.type(urlInput, "file:///etc/passwd");
    await userEvent.click(within(customDialog).getByRole("button", { name: "保存配置" }));

    expect(await within(customDialog).findByRole("alert")).toHaveTextContent(
      "baseUrl 仅允许 http:// 或 https:// 协议",
    );
    expect(screen.getByRole("dialog", { name: "添加服务商" })).toBeInTheDocument();
  });

  it("流式多轮对话、切设置返回保留转录、停止取消，以及新建会话保留后台流隔离且左栏显示呼吸点", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    const textarea = screen.getByLabelText("输入消息");
    await userEvent.type(textarea, "第一轮提问{enter}");

    await waitFor(() => {
      expect(harness.sendInputs).toEqual([{ sessionId: null, content: "第一轮提问" }]);
    });
    expect(screen.getByRole("button", { name: "停止生成" })).toBeInTheDocument();

    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "第一段回复\n\n第二段",
    });

    // 切到独立设置视图期间流继续抵达，返回后完整保留对话与流式结果。
    await userEvent.click(screen.getByRole("button", { name: "设置" }));
    expect(await screen.findByRole("heading", { level: 1, name: "通用" })).toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "侧栏" })).not.toBeInTheDocument();

    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 1,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "补充完成",
    });
    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 2,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 12, outputTokens: 20 },
    });

    await userEvent.click(screen.getByRole("button", { name: "返回对话" }));
    const transcript = screen.getByLabelText("对话记录");
    expect(within(transcript).getByText("第一轮提问")).toBeInTheDocument();
    expect(within(transcript).getByText("第一段回复")).toBeInTheDocument();
    expect(within(transcript).getByText("第二段补充完成")).toBeInTheDocument();

    const assistant = document.querySelector("[data-message-role='assistant']");
    expect(assistant).not.toBeNull();
    expect(assistant?.className).not.toMatch(/bg-surface-subtle|border|shadow/);

    // 第 2 轮携带 sessionId，并支持 Escape 触发 cancelRun 收敛。
    await userEvent.type(screen.getByLabelText("输入消息"), "第二轮继续{enter}");
    await waitFor(() => {
      expect(harness.sendInputs[1]).toEqual({ sessionId: "sess-1", content: "第二轮继续" });
    });

    await userEvent.keyboard("{Escape}");
    expect(harness.cancelInputs).toEqual([{ sessionId: "sess-1", runId: "run-2" }]);

    harness.emit("run-2", {
      sessionId: "sess-1",
      runId: "run-2",
      seq: 0,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 5, outputTokens: 1 },
    });
    expect(await screen.findByText("已停止生成")).toBeInTheDocument();

    // T-018 多会话独立运行态：第 3 轮流式进行中点击“新建会话”，不强制中断旧流，
    // 旧会话在左栏持续显示 6px 呼吸点并禁用删除，增量严格隔离不泄露至新会话。
    await userEvent.type(screen.getByLabelText("输入消息"), "第三轮流式{enter}");
    await waitFor(() => {
      expect(harness.sendInputs[2]).toEqual({ sessionId: "sess-1", content: "第三轮流式" });
    });
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));

    expect(harness.cancelInputs).toHaveLength(1);
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();

    const bgRow = document.querySelector("[data-session-id='sess-1']") as HTMLElement;
    expect(within(bgRow).getByLabelText("正在生成")).toHaveClass("size-1.5", "animate-breathe");
    expect(within(bgRow).getByRole("button", { name: "删除会话：第一轮提问" })).toBeDisabled();

    // 后台会话继续产出增量，绝不泄露到空白新会话中。
    harness.emit("run-3", {
      sessionId: "sess-1",
      runId: "run-3",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "后台持续生成的内容",
    });
    expect(screen.queryByText("后台持续生成的内容")).not.toBeInTheDocument();

    // 可并发在新会话中发起独立对话，互不串流。
    await userEvent.type(screen.getByLabelText("输入消息"), "第二个独立会话{enter}");
    await waitFor(() => {
      expect(harness.sendInputs[3]).toEqual({ sessionId: null, content: "第二个独立会话" });
    });
    harness.emit("run-4", {
      sessionId: "sess-2",
      runId: "run-4",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "会话二的独立回复",
    });
    expect(screen.getByText("会话二的独立回复")).toBeInTheDocument();
    expect(screen.queryByText("后台持续生成的内容")).not.toBeInTheDocument();

    // 切回 sess-1 立即看到后台累积的实时流内容，且收尾后呼吸点消失。
    await userEvent.click(within(bgRow).getByRole("button", { name: /^第一轮提问/ }));
    expect(screen.getByText("后台持续生成的内容")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "停止生成" })).toBeInTheDocument();

    harness.emit("run-3", {
      sessionId: "sess-1",
      runId: "run-3",
      seq: 1,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 9, outputTokens: 10 },
    });
    await waitFor(() => {
      expect(within(bgRow).queryByLabelText("正在生成")).not.toBeInTheDocument();
    });
    expect(within(bgRow).getByRole("button", { name: "删除会话：第一轮提问" })).not.toBeDisabled();
  });

  it("MISSING_API_KEY、RUN_ALREADY_ACTIVE 与 PROVIDER_ERROR 均在触发区附近内联展示 role=alert", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: false });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "尚未配置 API 密钥" });
    await userEvent.type(screen.getByLabelText("输入消息"), "测试报错{enter}");

    const missingAlert = await screen.findByRole("alert");
    expect(missingAlert).toHaveTextContent("尚未配置 API 密钥");
    expect(missingAlert).toHaveClass("bg-danger-soft", "text-danger", "text-ui", "rounded-sm");

    harness.setStatus(makeDefaultStatus("windows", true));
    harness.failNextSend = {
      code: "RUN_ALREADY_ACTIVE",
      message: "该会话已有正在运行的任务",
      retryable: false,
    };
    await userEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("当前会话仍在生成中");

    await userEvent.click(screen.getByRole("button", { name: "发送" }));
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 0, outputTokens: 0 },
      error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
    });

    expect(await screen.findByRole("alert")).toHaveTextContent("上游返回 503");
  });

  it("新会话 send_message 未决期间点击新建会话不会劫持界面，ack 到达后在后台运行", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    harness.deferNextSend = true;

    await userEvent.type(screen.getByLabelText("输入消息"), "未决新建会话测试{enter}");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(1);
    });

    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    expect(harness.cancelInputs).toHaveLength(0);

    act(() => {
      harness.resolveDeferredSend?.();
    });

    const bgRow = await waitFor(() => {
      const el = document.querySelector("[data-session-id='sess-1']");
      expect(el).not.toBeNull();
      return el as HTMLElement;
    });
    expect(within(bgRow).getByLabelText("正在生成")).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    expect(screen.queryByLabelText("对话记录")).not.toBeInTheDocument();
  });

  it("多轮对话续轮 send_message 未决期间按 Escape/停止，待 ack 返回后按真实 runId 取消，并支持 thinking_delta 与 max_steps_exceeded", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    await userEvent.type(screen.getByLabelText("输入消息"), "第一轮思考{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "thinking_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "内部推理",
    });
    expect(screen.getByRole("status")).toHaveTextContent("正在思考");

    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 1,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 1,
      delta: "正式回答",
    });
    expect(screen.getByRole("status")).toHaveTextContent("正在生成");

    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 2,
      type: "run_finished",
      outcome: "max_steps_exceeded",
      usage: { inputTokens: 8, outputTokens: 4 },
    });
    expect(await screen.findByText("已达到单轮最大步数上限")).toBeInTheDocument();

    harness.deferNextSend = true;
    await userEvent.type(screen.getByLabelText("输入消息"), "第二轮未决停止{enter}");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(2);
    });

    await userEvent.keyboard("{Escape}");
    expect(harness.cancelInputs).toHaveLength(0);

    act(() => {
      harness.resolveDeferredSend?.();
    });
    await waitFor(() => {
      expect(harness.cancelInputs).toEqual([{ sessionId: "sess-1", runId: "run-2" }]);
    });
  });

  it("冷启动自动加载 sessions[0]，并支持快速切换防乱序（loadSeq）、行内重命名同步顶栏与安全删除", async () => {
    const now = Date.now();
    const yesterday = now - 24 * 60 * 60 * 1000;
    const earlier = now - 5 * 24 * 60 * 60 * 1000;
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-today",
          title: "今天的工作会话",
          model: "claude-sonnet-4-5",
          createdAtMs: now - 1000,
          updatedAtMs: now,
          isActive: false,
        },
        {
          id: "s-yesterday",
          title: "昨天的重构方案",
          model: "claude-sonnet-4-5",
          createdAtMs: yesterday,
          updatedAtMs: yesterday,
          isActive: false,
        },
        {
          id: "s-earlier",
          title: "更早的设计评审",
          createdAtMs: earlier,
          updatedAtMs: earlier,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-today": [
          { id: "m1", role: "user", content: "今天进度如何" },
          { id: "m2", role: "assistant", content: "已完成存储层接入", status: "completed" },
        ],
        "s-yesterday": [
          { id: "m3", role: "user", content: "昨天的方案详情" },
          { id: "m4", role: "assistant", content: "这是昨天的完整回复", status: "completed" },
        ],
        "s-earlier": [
          { id: "m5", role: "user", content: "更早的评审记录" },
          { id: "m6", role: "assistant", content: "这是更早的最终结论", status: "completed" },
        ],
      },
    });

    render(<App />);

    // 冷启动自动加载 sessions[0]。
    expect(await screen.findByText("已完成存储层接入")).toBeInTheDocument();
    expect(screen.getByRole("banner")).toHaveTextContent("今天的工作会话");

    // 模拟快速连续点击：s-yesterday 延迟返回，随后立刻点击 s-earlier 并先返回，验证旧回包不覆盖新选中会话。
    harness.deferDetailFor = new Set(["s-yesterday"]);
    await userEvent.click(screen.getByRole("button", { name: "昨天的重构方案" }));
    await userEvent.click(screen.getByRole("button", { name: "更早的设计评审" }));

    expect(await screen.findByText("这是更早的最终结论")).toBeInTheDocument();
    expect(screen.getByRole("banner")).toHaveTextContent("更早的设计评审");

    // 迟到的 s-yesterday 回包到达后不得覆盖当前画布。
    expect(harness.deferredDetails).toHaveLength(1);
    act(() => {
      harness.deferredDetails[0]?.resolve();
    });
    await waitFor(() => {
      expect(screen.getByText("这是更早的最终结论")).toBeInTheDocument();
    });
    expect(screen.queryByText("这是昨天的完整回复")).not.toBeInTheDocument();

    // 左栏行内重命名：先提交空白触发 INVALID_INPUT 并以 text-danger 展示，再提交合法标题并同步顶栏。
    await userEvent.click(screen.getByRole("button", { name: "重命名会话：更早的设计评审" }));
    const renameInput = screen.getByLabelText("编辑会话标题");
    await userEvent.clear(renameInput);
    await userEvent.type(renameInput, "   {enter}");

    const sidebar = screen.getByRole("navigation", { name: "侧栏" });
    const sidebarAlert = await within(sidebar).findByRole("alert");
    expect(sidebarAlert).toHaveTextContent("会话标题不能为空");
    expect(sidebarAlert).toHaveClass("text-danger");
    expect(sidebarAlert.className).not.toContain("bg-danger-soft");

    await userEvent.clear(renameInput);
    await userEvent.type(renameInput, "最终架构定稿{enter}");
    await waitFor(() => {
      expect(screen.getByRole("banner")).toHaveTextContent("最终架构定稿");
    });
    expect(within(sidebar).queryByRole("alert")).not.toBeInTheDocument();

    // 删除当前选中会话：行内确认后从列表移除并回到空白新会话态。
    await userEvent.click(screen.getByRole("button", { name: "删除会话：最终架构定稿" }));
    await userEvent.click(screen.getByRole("button", { name: "确认删除" }));
    await waitFor(() => {
      expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    });
    expect(screen.queryByRole("button", { name: "最终架构定稿" })).not.toBeInTheDocument();
    expect(harness.deleteInputs).toEqual([{ sessionId: "s-earlier" }]);
  });

  it("T-055 标题栏展示当前会话按 Token 加权的缓存命中率，切到无缓存上报的会话后隐藏", async () => {
    const now = Date.now();
    const cachedStep = (id: string, stepIndex: number, usage: TokenUsageDto) => ({
      id,
      stepIndex,
      model: "claude-sonnet-4-5",
      durationMs: 900,
      usage,
      toolCalls: [],
      status: "completed" as const,
    });
    setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        { id: "s-cache", title: "缓存会话", createdAtMs: now - 10, updatedAtMs: now, isActive: false },
        { id: "s-plain", title: "无缓存会话", createdAtMs: now - 20, updatedAtMs: now - 20, isActive: false },
      ],
      initialMessages: {
        "s-cache": [
          { id: "c-u1", role: "user", content: "第一轮" },
          {
            id: "c-a1",
            role: "assistant",
            content: "第一轮完成",
            status: "completed",
            steps: [
              cachedStep("run-c1:step:0", 0, {
                inputTokens: 900,
                outputTokens: 200,
                cacheReadTokens: 420,
                cacheCreationTokens: 80,
              }),
              cachedStep("run-c1:step:1", 1, { inputTokens: 200, outputTokens: 100 }),
            ],
          },
          { id: "c-u2", role: "user", content: "第二轮" },
          {
            id: "c-a2",
            role: "assistant",
            content: "第二轮完成",
            status: "completed",
            steps: [cachedStep("run-c2:step:0", 0, { inputTokens: 1500, outputTokens: 30, cacheReadTokens: 1000 })],
          },
        ],
        "s-plain": [
          { id: "p-u1", role: "user", content: "无缓存" },
          {
            id: "p-a1",
            role: "assistant",
            content: "无缓存回复",
            status: "completed",
            steps: [cachedStep("run-p1:step:0", 0, { inputTokens: 300, outputTokens: 20 })],
          },
        ],
      },
    });

    render(<App />);
    const banner = screen.getByRole("banner");
    await waitFor(() => {
      expect(banner).toHaveTextContent("缓存会话");
      expect(banner.querySelector("[data-session-cache]")).not.toBeNull();
    });
    const indicator = banner.querySelector("[data-session-cache]") as HTMLElement;
    expect(indicator).toHaveTextContent("缓存命中 59%");
    expect(indicator).toHaveAttribute("data-tauri-drag-region");
    // Tauri 拖拽属性不向子元素传递：指示器内每个元素都须挂载，按住百分比也能拖动窗口。
    const indicatorChildren = indicator.querySelectorAll("*");
    expect(indicatorChildren.length).toBeGreaterThan(0);
    for (const child of indicatorChildren) {
      expect(child).toHaveAttribute("data-tauri-drag-region");
    }
    expect(indicator).toHaveAttribute(
      "title",
      "本会话缓存命中 59%：缓存读 1,420 / 上行 2,400 · 缓存写 80（统计 2 步）",
    );
    // T-056：标题栏整会话命中率与各回合汇总条本轮命中率共存且各自独立统计。
    const turnCaches = Array.from(document.querySelectorAll('[data-cache-scope="turn"]'));
    expect(turnCaches).toHaveLength(2);
    expect(turnCaches[0]).toHaveTextContent("缓存 47%");
    expect(turnCaches[0]).toHaveAttribute(
      "title",
      "本轮缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80（统计 1 步）",
    );
    expect(turnCaches[1]).toHaveTextContent("缓存 67%");
    expect(turnCaches[1]).toHaveAttribute(
      "title",
      "本轮缓存命中 67%：缓存读 1,000 / 上行 1,500（统计 1 步）",
    );

    await userEvent.click(screen.getByRole("button", { name: "无缓存会话" }));
    await waitFor(() => {
      expect(screen.getByRole("banner")).toHaveTextContent("无缓存会话");
      expect(document.querySelector('[data-timeline-step="run-p1:step:0"]')).not.toBeNull();
    });
    expect(screen.getByRole("banner").querySelector("[data-session-cache]")).toBeNull();
    expect(document.querySelector('[data-cache-scope="turn"]')).toBeNull();
  });

  it("冷启动 list_sessions 返回前用户已主动点击新建会话，返回后不得劫持画布", async () => {
    const now = Date.now();
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      deferInitialList: true,
      initialSessions: [
        {
          id: "s-existing",
          title: "已有历史会话",
          createdAtMs: now - 1000,
          updatedAtMs: now,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-existing": [
          { id: "m1", role: "user", content: "历史消息" },
          { id: "m2", role: "assistant", content: "历史回复", status: "completed" },
        ],
      },
    });

    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 用户在 list_sessions 尚未返回时已点击“新建会话”。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));

    act(() => {
      harness.resolveDeferredList?.();
    });

    expect(await screen.findByRole("button", { name: "已有历史会话" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    expect(screen.queryByText("历史回复")).not.toBeInTheDocument();
  });

  it("后台会话收到 run_finished(failed) 与 run_finished(cancelled) 结束后切回仍保留错误提示与终态", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.type(screen.getByLabelText("输入消息"), "后台失败测试{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });

    // 切离会话 A，随后会话 A 在后台零正文落盘即以 PROVIDER_ERROR 失败。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 0, outputTokens: 0 },
      error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
    });

    // 切回 sess-1（触发 get_session_detail）后仍必须保留 role="alert" 错误与“本次回复未完成”占位。
    const row = document.querySelector("[data-session-id='sess-1']") as HTMLElement;
    await userEvent.click(within(row).getByRole("button", { name: "后台失败测试" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("上游返回 503");
    expect(screen.getByText("本次回复未完成")).toBeInTheDocument();

    // 再发第 2 轮并切走，后台部分输出后 cancelled，切回后 get_session_detail 的静态 completed 不得覆盖“已停止生成”。
    await userEvent.type(screen.getByLabelText("输入消息"), "后台取消测试{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-2")).toBe(true);
    });
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));

    harness.emit("run-2", {
      sessionId: "sess-1",
      runId: "run-2",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "部分生成内容",
    });
    harness.emit("run-2", {
      sessionId: "sess-1",
      runId: "run-2",
      seq: 1,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 4, outputTokens: 2 },
    });

    await userEvent.click(within(row).getByRole("button", { name: "后台失败测试" }));
    expect(await screen.findByText("部分生成内容")).toBeInTheDocument();
    expect(await screen.findByText("已停止生成")).toBeInTheDocument();
  });

  it("实时归并步骤与工具流事件，正常完成后胶囊切为完成态汇总", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.type(screen.getByLabelText("输入消息"), "读一下 README{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", { ...base, seq: 1, type: "redacted_thinking", stepIndex: 0, blockIndex: 0 });
    harness.emit("run-1", {
      ...base,
      seq: 2,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-1",
      toolName: "read_file",
      arguments: { path: "README.md", api_key: "[REDACTED]" },
    });
    expect(screen.getByRole("status")).toHaveTextContent("正在执行 read_file README.md");

    harness.emit("run-1", {
      ...base,
      seq: 3,
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-1",
      toolName: "read_file",
      output: { content: [{ type: "text", text: "# 标题" }], isError: false },
      durationMs: 12,
    });
    harness.emit("run-1", {
      ...base,
      seq: 4,
      type: "step_finished",
      stepIndex: 0,
      durationMs: 1500,
      usage: { inputTokens: 100, outputTokens: 20 },
      stopReason: { kind: "tool_use" },
      model: "claude-sonnet-4-5",
    });
    harness.emit("run-1", { ...base, seq: 5, type: "step_started", stepIndex: 1 });
    harness.emit("run-1", { ...base, seq: 6, type: "text_delta", stepIndex: 1, blockIndex: 0, delta: "读取完成" });
    expect(screen.getByRole("status")).toHaveTextContent("正在生成");
    harness.emit("run-1", {
      ...base,
      seq: 7,
      type: "step_finished",
      stepIndex: 1,
      durationMs: 800,
      usage: { inputTokens: 150, outputTokens: 30 },
    });
    harness.emit("run-1", {
      ...base,
      seq: 8,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 250, outputTokens: 50 },
    });

    const capsule = await screen.findByRole("button", { name: "已完成 2 步 2.3s ↑250 ↓50" });
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
    // T-036：正常完成后外层自动收折、纯正文收尾步铺在画布底部且不重复。
    expect(capsule).toHaveAttribute("aria-expanded", "false");
    expect(screen.getAllByText("读取完成")).toHaveLength(1);
    await userEvent.click(capsule);
    const list = screen.getByRole("list", { name: "执行步骤" });
    const step1Header = within(list).getByRole("button", { name: "第 1 步 claude-sonnet-4-5 1.5s ↑100 ↓20" });
    const step2Header = within(list).getByRole("button", { name: "第 2 步 800ms ↑150 ↓30" });
    // T-052：终态按步回溯视图点开外层后全部步骤默认展开，无需逐个点开。
    expect(step1Header).toHaveAttribute("aria-expanded", "true");
    expect(step2Header).toHaveAttribute("aria-expanded", "true");
    expect(
      Array.from(list.querySelectorAll<HTMLElement>("[data-timeline-row]")).map(
        (item) => item.dataset.timelineRow,
      ),
    ).toEqual(["reasoning", "tool", "model"]);
    expect(within(list).getByRole("button", { name: /推理 内容已加密/ })).toBeInTheDocument();
    expect(within(list).getByRole("button", { name: /read_file README\.md\s*12ms/ })).toBeInTheDocument();
    expect(screen.getAllByText("读取完成")).toHaveLength(1);
  });

  it("工具执行中取消：run_finished 统一闭合 running 步与工具，呼吸点立即停止且不需要 step_finished（异常终态保持展开）", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.type(screen.getByLabelText("输入消息"), "跑个慢命令{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", {
      ...base,
      seq: 0,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-slow",
      toolName: "run_cmd",
      arguments: { cmd: "sleep 60" },
    });
    const transcript = screen.getByLabelText("对话记录");
    expect(transcript.querySelector(".animate-breathe")).not.toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "停止生成" }));
    await waitFor(() => {
      expect(harness.cancelInputs).toEqual([{ sessionId: "sess-1", runId: "run-1" }]);
    });
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 9, outputTokens: 1 },
    });

    const capsule = await screen.findByRole("button", { name: "已停止 1 步 ↑9 ↓1" });
    // T-036：取消终态外层与异常步保持展开，工具行直接可见。
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    expect(transcript.querySelector(".animate-breathe")).toBeNull();
    expect(screen.getByText("已停止生成")).toBeInTheDocument();
    const toolRow = screen.getByRole("button", { name: /run_cmd sleep 60/ });
    // 用户主动停止不是故障：被打断的工具行保持中性色，只有真正的报错行才切 text-danger。
    expect(toolRow.querySelector(".lucide-wrench")).toHaveClass("text-fg-secondary");
    expect(toolRow.querySelector(".lucide-wrench")).not.toHaveClass("text-danger");
    expect(toolRow.querySelector(".animate-breathe")).toBeNull();
    expect(screen.getByText("已中止", { selector: "p" })).toHaveClass("text-fg-secondary");
    expect(screen.getByLabelText("对话记录").querySelector("[data-step-timeline] .text-danger")).toBeNull();
  });

  it("工具执行中宿主报错：run_finished(failed) 把运行错误写进该工具行，失败原因在时间轴直接可见", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.type(screen.getByLabelText("输入消息"), "写入只读盘{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", {
      ...base,
      seq: 0,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-w",
      toolName: "write_file",
      arguments: { path: "/ro/out.txt" },
    });
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 3, outputTokens: 1 },
      error: { code: "INTERNAL_ERROR", message: "磁盘只读", retryable: false },
    });

    // T-036：失败终态保持展开，报错工具行直接可见。
    const capsule = await screen.findByRole("button", { name: /未完成 1 步/ });
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    const toolRow = screen.getByRole("button", { name: /write_file \/ro\/out\.txt/ });
    expect(toolRow.querySelector(".lucide-wrench")).toHaveClass("text-danger");
    const note = screen.getByText("磁盘只读", { selector: "p" });
    expect(note).toHaveClass("text-danger");
    await userEvent.click(toolRow);
    expect(screen.getByRole("region", { name: "write_file /ro/out.txt 的详情" })).toHaveTextContent("磁盘只读");
  });

  it("运行失败时把错误文案收口到仍在运行的步骤异常行（失败终态保持展开）", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.type(screen.getByLabelText("输入消息"), "触发上游错误{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 0, outputTokens: 0 },
      error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
    });

    const capsule = await screen.findByRole("button", { name: /未完成 1 步/ });
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    const list = screen.getByRole("list", { name: "执行步骤" });
    const abnormal = Array.from(list.querySelectorAll<HTMLElement>("[data-timeline-row]")).find(
      (item) => item.dataset.timelineRow === "abnormal",
    );
    expect(abnormal).toHaveTextContent("执行失败");
    expect(within(abnormal as HTMLElement).getByText("上游返回 503")).toHaveClass("text-danger");
  });

  it("冷启动 list_sessions 返回前发起新会话发送并收到 ack，列表返回后合并保留全部历史且关闭 loading", async () => {
    const now = Date.now();
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      deferInitialList: true,
      initialSessions: [
        {
          id: "s-hist-1",
          title: "历史会话一",
          createdAtMs: now - 5000,
          updatedAtMs: now - 5000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-hist-1": [
          { id: "mh-1", role: "user", content: "旧问题" },
          { id: "mh-2", role: "assistant", content: "旧回答", status: "completed" },
        ],
      },
    });

    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 冷启动 list_sessions 挂起期间直接发起新会话并完成 onAck。
    await userEvent.type(screen.getByLabelText("输入消息"), "冷启动抢先提问{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    expect(screen.getByRole("button", { name: /^冷启动抢先提问/ })).toBeInTheDocument();

    // 冷启动 list_sessions 随后返回：历史会话必须合并展示且不劫持当前会话。
    act(() => {
      harness.resolveDeferredList?.();
    });
    expect(await screen.findByRole("button", { name: "历史会话一" })).toBeInTheDocument();
    expect(within(screen.getByLabelText("对话记录")).getByText("冷启动抢先提问")).toBeInTheDocument();
    expect(screen.queryByText("旧回答")).not.toBeInTheDocument();

    // 结束并删除全部会话后左栏显示“暂无历史会话”而非卡死在“正在加载会话”。
    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 1, outputTokens: 1 },
    });
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "删除会话：冷启动抢先提问" })).not.toBeDisabled();
    });
    await userEvent.click(screen.getByRole("button", { name: "删除会话：冷启动抢先提问" }));
    await userEvent.click(screen.getByRole("button", { name: "确认删除" }));
    await userEvent.click(screen.getByRole("button", { name: "删除会话：历史会话一" }));
    await userEvent.click(screen.getByRole("button", { name: "确认删除" }));

    expect(await screen.findByText("暂无历史会话")).toBeInTheDocument();
    expect(screen.queryByText("正在加载会话")).not.toBeInTheDocument();
  });

  it("重访已缓存会话期间 get_session_detail 尚未返回即发送并完成新消息，迟到的旧详情不得覆盖新轮次", async () => {
    const now = Date.now();
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-1",
          title: "会话一",
          createdAtMs: now - 2000,
          updatedAtMs: now - 1000,
          isActive: false,
        },
        {
          id: "s-2",
          title: "会话二",
          createdAtMs: now - 4000,
          updatedAtMs: now - 3000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-1": [
          { id: "m1", role: "user", content: "第一轮旧问" },
          { id: "m2", role: "assistant", content: "第一轮旧答", status: "completed" },
        ],
        "s-2": [
          { id: "m3", role: "user", content: "会话二提问" },
          { id: "m4", role: "assistant", content: "会话二回复", status: "completed" },
        ],
      },
    });

    render(<App />);
    expect(await screen.findByText("第一轮旧答")).toBeInTheDocument();

    // 切到会话二，再切回会话一时让 get_session_detail 挂起（捕获旧快照）。
    await userEvent.click(screen.getByRole("button", { name: "会话二" }));
    expect(await screen.findByText("会话二回复")).toBeInTheDocument();

    harness.deferDetailFor = new Set(["s-1"]);
    await userEvent.click(screen.getByRole("button", { name: "会话一" }));
    expect(harness.deferredDetails).toHaveLength(1);

    // 趁旧详情未返回，在会话一发出第二轮并快速完成。
    await userEvent.type(screen.getByLabelText("输入消息"), "第二轮新问{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    harness.emit("run-1", {
      sessionId: "s-1",
      runId: "run-1",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "第二轮新答",
    });
    harness.emit("run-1", {
      sessionId: "s-1",
      runId: "run-1",
      seq: 1,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 6, outputTokens: 6 },
    });
    expect(screen.getByText("第二轮新答")).toBeInTheDocument();

    // 迟到的旧快照回包到达后，绝不得把第二轮新问与新答抹掉。
    act(() => {
      harness.deferredDetails[0]?.resolve();
    });
    await waitFor(() => {
      expect(screen.getByText("第二轮新问")).toBeInTheDocument();
      expect(screen.getByText("第二轮新答")).toBeInTheDocument();
    });
  });

  it("新会话 send_message 未决期间点击新建会话，新空白页可立即发送独立消息且按 Escape 不误取消旧请求", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    harness.deferNextSend = true;

    await userEvent.type(screen.getByLabelText("输入消息"), "第一个未决新会话{enter}");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(1);
    });
    expect(screen.getByRole("button", { name: "停止生成" })).toBeInTheDocument();

    // 点击“新建会话”切入全新空白页：不再显示停止按钮、按 Escape 不误伤旧请求、且可立即发起第二个新会话。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    expect(screen.queryByRole("button", { name: "停止生成" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送" })).toBeInTheDocument();

    await userEvent.keyboard("{Escape}");
    expect(harness.cancelInputs).toHaveLength(0);

    await userEvent.type(screen.getByLabelText("输入消息"), "第二个并发新会话{enter}");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(2);
    });
    const transcript2 = await screen.findByLabelText("对话记录");
    expect(within(transcript2).getByText("第二个并发新会话")).toBeInTheDocument();

    // 释放第一个未决请求的 ack：静默入栏并显示呼吸点，不劫持当前 sess-2 也不触发误取消。
    act(() => {
      harness.resolveDeferredSend?.();
    });
    const firstRow = await waitFor(() => {
      const el = document.querySelector("[data-session-id='sess-1']");
      expect(el).not.toBeNull();
      return el as HTMLElement;
    });
    expect(within(firstRow).getByLabelText("正在生成")).toBeInTheDocument();
    expect(within(screen.getByLabelText("对话记录")).getByText("第二个并发新会话")).toBeInTheDocument();
    expect(harness.cancelInputs).toHaveLength(0);
  });

  it("空白新会话预绑工作区随首次 send_message 透传，INVALID_WORKSPACE 就地重选后重试成功", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.dialogPaths.push("C:\\work\\stale-dir", "C:\\work\\valid-dir");
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 在空白新会话打开工作区浮层并选定预绑目录（不提供手填输入框）。
    await userEvent.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    const workspaceDialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(within(workspaceDialog).queryByRole("textbox")).toBeNull();
    await userEvent.click(within(workspaceDialog).getByRole("button", { name: "打开文件夹..." }));
    expect(screen.getByRole("button", { name: "当前工作区：C:\\work\\stale-dir" })).toBeInTheDocument();
    // 尚未建会话，不调用 set_session_workspace。
    expect(harness.workspaceInputs).toHaveLength(0);

    // 首次发送模拟后端返回 INVALID_WORKSPACE：展示内联“重选工作区/解除绑定”。
    harness.failNextSend = {
      code: "INVALID_WORKSPACE",
      message: "目录不存在",
      retryable: false,
    };
    await userEvent.type(screen.getByLabelText("输入消息"), "读取仓库 README{enter}");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("工作区路径不可用");
    expect(harness.sendInputs[0]).toEqual({
      sessionId: null,
      content: "读取仓库 README",
      workspaceRoot: "C:\\work\\stale-dir",
    });

    // 点击“重选工作区”更新预绑路径并清除报错条，再次发送携带新 workspaceRoot。
    await userEvent.click(within(alert).getByRole("button", { name: "重选工作区" }));
    await waitFor(() => {
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    });
    expect(screen.getByRole("button", { name: "当前工作区：C:\\work\\valid-dir" })).toBeInTheDocument();

    await userEvent.type(screen.getByLabelText("输入消息"), "{enter}");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(2);
    });
    expect(harness.sendInputs[1]).toEqual({
      sessionId: null,
      content: "读取仓库 README",
      workspaceRoot: "C:\\work\\valid-dir",
    });
    expect(screen.getByRole("button", { name: "当前工作区：C:\\work\\valid-dir" })).toBeDisabled();
  });

  it("resolve_approval 报错恢复待审重试、返回 resolved: false 收敛为已中止，且已结束会话切回不残留孤立审批卡", async () => {
    const now = Date.now();
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-one",
          title: "审批恢复会话",
          model: "claude-sonnet-4-5",
          workspaceRoot: "C:\\work\\repo",
          createdAtMs: now - 1000,
          updatedAtMs: now,
          isActive: false,
        },
        {
          id: "s-two",
          title: "对照会话",
          model: "claude-sonnet-4-5",
          createdAtMs: now - 2000,
          updatedAtMs: now - 1000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-two": [{ id: "m-s2", role: "user", content: "对照历史消息" }],
      },
    });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.type(screen.getByLabelText("输入消息"), "执行双审批校验{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });

    const base = { sessionId: "s-one", runId: "run-1" };

    // 卡 1：首次 resolve_approval 抛 INVALID_INPUT -> 恢复 pending 并展示卡片内 alert -> 再次点击成功收敛。
    harness.emit("run-1", {
      ...base,
      seq: 0,
      type: "approval_requested",
      stepIndex: 0,
      toolUseId: "tu-retry",
      toolName: "file_write",
      arguments: { path: "C:\\work\\repo\\a.txt" },
      reason: "写入文件需审批",
      riskLevel: "medium",
    });

    const card1 = (await screen.findByText("请求写入文件")).closest("[data-approval-card]") as HTMLElement;
    harness.resolveApprovalQueue.push({
      error: { code: "INVALID_INPUT", message: "高风险策略拒绝升级", retryable: false },
    });
    await userEvent.click(within(card1).getByRole("button", { name: "本会话始终允许" }));

    const cardAlert = await within(card1).findByRole("alert");
    expect(cardAlert).toHaveTextContent("高风险策略拒绝升级");
    expect(card1).toHaveAttribute("data-approval-status", "pending");

    harness.resolveApprovalQueue.push({ resolved: true });
    await userEvent.click(within(card1).getByRole("button", { name: "仅本次允许" }));
    await waitFor(() => {
      expect(harness.resolveApprovalInputs).toHaveLength(2);
    });
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "approval_resolved",
      stepIndex: 0,
      toolUseId: "tu-retry",
      approved: true,
    });
    // 审批通过后卡片直接退场并从会话状态清理，不再滞留大框占位。
    expect(document.querySelector('[data-approval-card="tu-retry"]')).toBeNull();
    expect(screen.queryByText("已允许本次")).toBeNull();

    // 卡 2：后端因竞态返回 { resolved: false } -> 立即从 submitting 收敛为无框单行 aborted（已中止），不永久置灰卡死。
    harness.emit("run-1", {
      ...base,
      seq: 2,
      type: "approval_requested",
      stepIndex: 0,
      toolUseId: "tu-stale",
      toolName: "terminal_exec",
      arguments: { command: "git status" },
      reason: "终端命令需审批",
      riskLevel: "medium",
    });
    const card2 = (await screen.findByText("请求执行终端命令")).closest("[data-approval-card]") as HTMLElement;
    harness.resolveApprovalQueue.push({ resolved: false });
    await userEvent.click(within(card2).getByRole("button", { name: "仅本次允许" }));
    await waitFor(() => {
      const converged = document.querySelector('[data-approval-card="tu-stale"]') as HTMLElement;
      expect(converged).not.toBeNull();
      expect(converged).toHaveAttribute("data-approval-status", "aborted");
      expect(converged).toHaveAttribute("role", "status");
      expect(converged).not.toHaveClass("border-border-strong");
      expect(converged.querySelector("pre")).toBeNull();
      expect(converged).toHaveTextContent("已中止");
      expect(within(converged).queryAllByRole("button")).toHaveLength(0);
    });

    // 完成第 1 轮并再完成第 2 轮普通问答；切到 s-two 再切回 s-one（重拉无 runId 的持久化消息），
    // 第 1 轮历史已决/已中止审批卡必须被清理，绝不落入 orphanApprovals 堆积在对话底部。
    harness.emit("run-1", { ...base, seq: 3, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "第一轮完成" });
    harness.emit("run-1", {
      ...base,
      seq: 4,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 10, outputTokens: 5 },
    });
    await screen.findByText("第一轮完成");

    await userEvent.type(screen.getByLabelText("输入消息"), "第二轮普通问答{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-2")).toBe(true);
    });
    harness.emit("run-2", {
      sessionId: "s-one",
      runId: "run-2",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "第二轮回复",
    });
    harness.emit("run-2", {
      sessionId: "s-one",
      runId: "run-2",
      seq: 1,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 8, outputTokens: 4 },
    });
    await screen.findByText("第二轮回复");

    await userEvent.click(
      within(document.querySelector("[data-session-id='s-two']") as HTMLElement).getByRole("button", {
        name: "对照会话",
      }),
    );
    await screen.findByText("对照历史消息");

    await userEvent.click(
      within(document.querySelector("[data-session-id='s-one']") as HTMLElement).getByRole("button", {
        name: "审批恢复会话",
      }),
    );
    await screen.findByText("第二轮回复");
    expect(document.querySelectorAll("[data-approval-card]")).toHaveLength(0);
  });

  it("支持同协议多配置新增、/v1/models 同步、持久化安全策略保存与输入舱 ModelSwitcher 跨配置切换", async () => {
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
    });
    harness.syncModelsResult = ["claude-sonnet-4-5", "claude-opus-4-1"];
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 从输入舱 ModelSwitcher 底部直达独立设置页“模型广场”Tab。
    await userEvent.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    await userEvent.click(screen.getByRole("button", { name: "前往模型广场..." }));
    await screen.findByRole("heading", { level: 1, name: "模型广场" });

    // 新增同协议第二个 Anthropic 中转配置（自定义），并先加自定义模型再同步。
    await userEvent.click(screen.getByRole("button", { name: "添加服务商" }));
    await userEvent.click(screen.getByRole("combobox", { name: "服务商" }));
    await userEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: "自定义" }));
    await userEvent.type(screen.getByLabelText("配置名称"), "Anthropic 中转");
    const urlInput = screen.getByLabelText("Base URL");
    await userEvent.clear(urlInput);
    await userEvent.type(urlInput, "https://relay.example.com");
    await userEvent.type(screen.getByLabelText("API 密钥"), "sk-ant-relay-key");
    await userEvent.type(screen.getByLabelText("手动添加模型"), "claude-custom-fast");
    await userEvent.click(screen.getByRole("button", { name: "添加" }));
    await userEvent.click(screen.getByRole("button", { name: "同步模型" }));

    await waitFor(() => {
      expect(harness.syncModelsInputs).toHaveLength(1);
    });
    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));
    await waitFor(() => {
      expect(harness.saveProfileInputs).toHaveLength(1);
    });
    expect(harness.saveProfileInputs[0]).toMatchObject({
      name: "Anthropic 中转",
      preset: "custom",
      custom: {
        protocol: "anthropic_messages",
        baseUrl: "https://relay.example.com",
        authMode: "api_key",
      },
      syncedModels: ["claude-sonnet-4-5", "claude-opus-4-1"],
      customModels: ["claude-custom-fast"],
    });

    // 通过设置搜索跨 Tab 定位并修改写入文件默认工具权限（即时自动保存，无需再点保存按钮）。
    await userEvent.type(screen.getByRole("searchbox", { name: "搜索设置" }), "file_write");
    const writeGroup = screen.getByRole("radiogroup", { name: "写入文件" });
    await userEvent.click(within(writeGroup).getByRole("radio", { name: "询问" }));
    await waitFor(() => {
      expect(harness.savePolicyInputs).toHaveLength(1);
    });
    expect(harness.savePolicyInputs[0]?.builtinDefaults.fileWrite).toBe("ask");

    // 返回对话并在 ModelSwitcher 切换到新配置同步出来的 claude-opus-4-1 模型。
    await userEvent.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.getByRole("button", { name: "模型配置：claude-custom-fast" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "模型配置：claude-custom-fast" }));
    const switcher = screen.getByRole("dialog", { name: "切换模型" });
    await userEvent.click(within(switcher).getByRole("button", { name: "claude-opus-4-1" }));
    await waitFor(() => {
      expect(harness.setActiveModelInputs).toHaveLength(1);
    });
    expect(harness.setActiveModelInputs[0]?.model).toBe("claude-opus-4-1");
    expect(screen.getByRole("button", { name: "模型配置：claude-opus-4-1" })).toBeInTheDocument();
  });

  it("macOS 独立设置页隐藏窗口三键并在设置导航顶部预留 72px 交通灯安全距", async () => {
    setupDesktopMock({ platform: "macos", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.click(screen.getByRole("button", { name: "设置" }));

    const settingsNav = await screen.findByRole("navigation", { name: "设置导航" });
    const dragBar = settingsNav.querySelector("[data-tauri-drag-region]");
    expect(dragBar).toHaveClass("pl-[72px]");
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();
  });

  it("空白新会话经目录选择器选定的工作区在取消或新建会话后仍可在同进程选择器列表中点选复用且不写 localStorage", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.dialogPaths.push("C:\\work\\ephemeral-dir");
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 空白新会话下通过“打开文件夹...”选择目录（尚未建会话，不写 SQLite）。
    await userEvent.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    await userEvent.click(screen.getByRole("button", { name: "打开文件夹..." }));
    expect(screen.getByRole("button", { name: "当前工作区：C:\\work\\ephemeral-dir" })).toBeInTheDocument();

    // 选回“不使用工作区”退回纯对话，再点击“新建会话”。
    await userEvent.click(screen.getByRole("button", { name: "当前工作区：C:\\work\\ephemeral-dir" }));
    await userEvent.click(screen.getByRole("button", { name: /不使用工作区/ }));
    expect(screen.getByRole("button", { name: "绑定会话工作区" })).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));

    // 再次打开工作区选择器，本进程记忆的 ephemeral-dir 仍在可选列表中且可一键复用绑定。
    await userEvent.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    const dialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(dialog).toHaveTextContent("C:\\work\\ephemeral-dir");
    await userEvent.click(within(dialog).getByRole("button", { name: /ephemeral-dir/ }));
    expect(screen.getByRole("button", { name: "当前工作区：C:\\work\\ephemeral-dir" })).toBeInTheDocument();

    // 严禁把工作区路径写入 localStorage。
    for (let i = 0; i < window.localStorage.length; i += 1) {
      const k = window.localStorage.key(i) ?? "";
      const v = window.localStorage.getItem(k) ?? "";
      expect(k).toBe(THEME_STORAGE_KEY);
      expect(v).not.toContain("ephemeral-dir");
    }
  });

  it("App 端到端串联 ModelSwitcher 推理强度写入与设置页单轮最大步数保存", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 输入舱 ModelSwitcher 展开默认模型行并设置推理强度为“极高”，验证调用 set_model_reasoning_effort 与触发按钮更新。
    await userEvent.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    const switcher = screen.getByRole("dialog", { name: "切换模型" });
    await userEvent.click(
      within(switcher).getByRole("button", { name: "设置 claude-sonnet-4-5 推理强度：默认" }),
    );
    await userEvent.click(within(switcher).getByRole("radio", { name: "极高" }));
    await waitFor(() => {
      expect(harness.setEffortInputs).toEqual([
        { profileId: "anthropic-default", model: "claude-sonnet-4-5", effort: "xhigh" },
      ]);
    });
    expect(
      screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 极高" }),
    ).toBeInTheDocument();

    // 进入设置页“通用”关闭“不限”开关并保存 40 步，验证调用 set_max_steps。
    await userEvent.click(screen.getByRole("button", { name: "设置" }));
    const unlimitedSwitch = await screen.findByRole("switch", { name: "不限" });
    await userEvent.click(unlimitedSwitch);
    await userEvent.type(screen.getByLabelText("单轮步数上限"), "40");
    await userEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => {
      expect(harness.setMaxStepsInputs).toEqual([{ maxSteps: 40 }]);
    });
  });

  it("后台会话收到的 tool_output_delta 静默归并不抢焦点，切回后可见；取消前同步刷新并在切回历史后显示已中止", async () => {
    const now = Date.now();
    const historySession: SessionSummaryDto = {
      id: "sess-other",
      title: "历史会话",
      model: "claude-sonnet-4-5",
      createdAtMs: now - 10_000,
      updatedAtMs: now - 5_000,
      isActive: false,
    };
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [historySession],
      initialMessages: {
        "sess-other": [
          { id: "h-u1", role: "user", content: "旧消息" },
          { id: "h-a1", role: "assistant", content: "旧回复", status: "completed" },
        ],
      },
    });
    render(<App />);

    await screen.findByText("旧回复");
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    const composer = screen.getByLabelText("输入消息");
    await userEvent.type(composer, "跑编译检查{enter}");
    await waitFor(() => {
      expect(harness.channels.size).toBe(1);
    });

    const runId = [...harness.channels.keys()][0] as string;
    const bgSessionId = "sess-1";
    harness.emit(runId, { sessionId: bgSessionId, runId, seq: 0, type: "run_started" });
    harness.emit(runId, { sessionId: bgSessionId, runId, seq: 1, type: "step_started", stepIndex: 0 });
    harness.emit(runId, {
      sessionId: bgSessionId,
      runId,
      seq: 2,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-bg",
      toolName: "terminal_exec",
      arguments: { command: "cargo check" },
    });

    // 切往“历史会话”，让刚发起的会话在后台运行并接收增量。
    await userEvent.click(screen.getByRole("button", { name: "历史会话" }));
    await screen.findByText("旧回复");

    harness.emit(runId, {
      sessionId: bgSessionId,
      runId,
      seq: 3,
      type: "tool_output_delta",
      stepIndex: 0,
      toolUseId: "tu-bg",
      channel: "stdout",
      text: "Checking background-crate\n",
    });

    // 后台增量不抢焦点：当前仍停留在历史会话。
    expect(screen.getByText("旧回复")).toBeInTheDocument();

    // 切回后台会话：T-036 流式时间轴默认展开，已归并的实时输出直接可见。
    await userEvent.click(screen.getByRole("button", { name: /^跑编译检查/ }));
    const capsule = await screen.findByRole("button", { name: /正在运行 cargo check/ });
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    const detail = await screen.findByRole("region", { name: "运行 cargo check 的详情" });
    await waitFor(() => {
      expect(detail).toHaveTextContent("Checking background-crate");
    });

    // 同一帧内推送大量增量后立即收到 run_finished(cancelled)，增量必须先同步刷新再收口保留在当屏。
    for (let i = 0; i < 50; i += 1) {
      harness.emit(runId, {
        sessionId: bgSessionId,
        runId,
        seq: 4 + i,
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-bg",
        channel: "stdout",
        text: `batch-line-${i}\n`,
      });
    }
    harness.emit(runId, {
      sessionId: bgSessionId,
      runId,
      seq: 54,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 10, outputTokens: 2 },
    });

    // 取消后由过程流切入终态按步回溯视图，带实时输出的被中止终端保持展开以便继续阅读输出。
    await waitFor(() => {
      expect(screen.getByRole("region", { name: "运行 cargo check 的详情" })).toHaveTextContent(
        "batch-line-49",
      );
    });
    expect(screen.getByRole("button", { name: /^已停止 1 步/ })).toHaveAttribute("aria-expanded", "true");

    // 切离再切回该已取消会话：异常终态默认展开，历史投影显示“已中止”且不再保留已剥离的实时文本。
    await userEvent.click(screen.getByRole("button", { name: "历史会话" }));
    await screen.findByText("旧回复");
    await userEvent.click(screen.getByRole("button", { name: /^跑编译检查/ }));
    const stoppedCapsule = await screen.findByRole("button", { name: /^已停止 1 步/ });
    expect(stoppedCapsule).toHaveAttribute("aria-expanded", "true");
    const execRow = screen.getByRole("button", { name: /^运行 cargo check/ });
    await userEvent.click(execRow);
    const reloadedDetail = screen.getByRole("region", { name: "运行 cargo check 的详情" });
    expect(reloadedDetail).toHaveTextContent("已中止");
    expect(reloadedDetail).not.toHaveTextContent("Checking background-crate");
    expect(reloadedDetail).not.toHaveTextContent("batch-line-49");
  });

  it("T-036 跨块与跨步实时 text_delta 以 \\n\\n 同构拼接，流中按步展开，完成后自动收折且尊重手动切换", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.type(screen.getByLabelText("输入消息"), "分步分析代码{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", { ...base, seq: 1, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "第一段说明" });
    harness.emit("run-1", { ...base, seq: 2, type: "text_delta", stepIndex: 0, blockIndex: 1, delta: "第二段说明" });
    harness.emit("run-1", {
      ...base,
      seq: 3,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-a",
      toolName: "file_read",
      arguments: { path: "src/app/App.tsx" },
    });
    harness.emit("run-1", {
      ...base,
      seq: 4,
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-a",
      toolName: "file_read",
      output: { content: [{ type: "text", text: "1| ok" }], isError: false },
      durationMs: 5,
    });
    harness.emit("run-1", {
      ...base,
      seq: 5,
      type: "step_finished",
      stepIndex: 0,
      durationMs: 300,
      usage: { inputTokens: 40, outputTokens: 10 },
      stopReason: { kind: "tool_use" },
      model: "claude-sonnet-4-5",
    });
    harness.emit("run-1", { ...base, seq: 6, type: "step_started", stepIndex: 1 });
    harness.emit("run-1", { ...base, seq: 7, type: "text_delta", stepIndex: 1, blockIndex: 0, delta: "最终整理答复" });

    // T-052：流中默认过程叙事流直接左对齐分段呈现跨块与跨步文本；切至按步视图可核对精确归步。
    expect(screen.getByText("第一段说明")).toBeVisible();
    expect(screen.getByText("第二段说明")).toBeVisible();
    expect(screen.getByText("最终整理答复")).toBeVisible();
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const step0El = document.querySelector('[data-timeline-step="run-1:step:0"]') as HTMLElement;
    const step1El = document.querySelector('[data-timeline-step="run-1:step:1"]') as HTMLElement;
    expect(within(step0El).getByText("第一段说明")).toBeInTheDocument();
    expect(within(step0El).getByText("第二段说明")).toBeInTheDocument();
    expect(within(step1El).getByText("最终整理答复")).toBeVisible();

    harness.emit("run-1", {
      ...base,
      seq: 8,
      type: "step_finished",
      stepIndex: 1,
      durationMs: 200,
      usage: { inputTokens: 60, outputTokens: 20 },
      stopReason: { kind: "end_turn" },
      model: "claude-sonnet-4-5",
    });
    harness.emit("run-1", {
      ...base,
      seq: 9,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 100, outputTokens: 30 },
    });

    const summary = await screen.findByRole("button", { name: "已完成 2 步 500ms ↑100 ↓30" });
    expect(summary).toHaveAttribute("aria-expanded", "false");
    expect(screen.getAllByText("最终整理答复")).toHaveLength(1);
    const finalNode = screen.getByText("最终整理答复");
    expect(finalNode.closest("[data-step-timeline]")).toBeNull();

    // 第 2 轮：验证流中用户手动切换外层与单步后，run_finished(completed) 尊重用户选择不被抢夺，
    // 且实时 message.content 按 "\n\n" 同步（后续 thinking_delta 期间不误回落“正在思考”，失败时也不误现“本次回复未完成”）。
    await userEvent.type(screen.getByLabelText("输入消息"), "第二轮手动切换测试{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-2")).toBe(true);
    });
    const base2 = { sessionId: "sess-1", runId: "run-2" };
    harness.emit("run-2", { ...base2, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-2", { ...base2, seq: 1, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "手动轮段一" });
    harness.emit("run-2", { ...base2, seq: 2, type: "text_delta", stepIndex: 0, blockIndex: 1, delta: "手动轮段二" });
    harness.emit("run-2", { ...base2, seq: 3, type: "thinking_delta", stepIndex: 0, blockIndex: 2, delta: "继续推理" });
    // message.content 已同步为非空（"手动轮段一\n\n手动轮段二"），状态条保持“正在生成”而非“正在思考”。
    expect(screen.getByRole("status")).toHaveTextContent("正在生成");

    const liveOuter = within(screen.getByRole("status")).getByRole("button", { name: /正在生成/ });
    await userEvent.click(liveOuter);
    expect(liveOuter).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(liveOuter);
    expect(liveOuter).toHaveAttribute("aria-expanded", "true");

    harness.emit("run-2", {
      ...base2,
      seq: 4,
      type: "step_finished",
      stepIndex: 0,
      durationMs: 150,
      usage: { inputTokens: 20, outputTokens: 10 },
      stopReason: { kind: "end_turn" },
      model: "claude-sonnet-4-5",
    });
    harness.emit("run-2", {
      ...base2,
      seq: 5,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 20, outputTokens: 10 },
    });

    const manualSummary = await screen.findByRole("button", { name: "已完成 1 步 150ms ↑20 ↓10" });
    expect(manualSummary).toHaveAttribute("aria-expanded", "true");
    // 底部正文以 "\n\n" 分为两段渲染且时间轴内不重复。
    expect(screen.getAllByText("手动轮段一")).toHaveLength(1);
    expect(screen.getAllByText("手动轮段二")).toHaveLength(1);
  });

  it("T-036 mergeDetailWithTerminal 对磁盘 fallback_step 去重并恢复异常/中止步态，补齐断流失败前正文/加密推理并同步 content", async () => {
    const now = Date.now();
    const otherSession: SessionSummaryDto = {
      id: "sess-other",
      title: "其他会话",
      model: "claude-sonnet-4-5",
      createdAtMs: now - 10_000,
      updatedAtMs: now - 5_000,
      isActive: false,
    };
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [otherSession],
      initialMessages: {
        "sess-other": [
          { id: "o-u1", role: "user", content: "hi" },
          { id: "o-a1", role: "assistant", content: "hello", status: "completed" },
        ],
      },
    });
    render(<App />);

    await screen.findByText("hello");
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    await userEvent.type(screen.getByLabelText("输入消息"), "场景一兜底去重{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    // 切离到其他会话，后台步骤收到思考/正文/工具后因 append_traces 失败结束，磁盘仅落盘 fallback_step（m-fb:step）。
    await userEvent.click(screen.getByRole("button", { name: "其他会话" }));
    await screen.findByText("hello");

    const base1 = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base1, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", { ...base1, seq: 1, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "内存思考" });
    harness.emit("run-1", { ...base1, seq: 2, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "内存正文" });
    harness.emit("run-1", {
      ...base1,
      seq: 3,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-fb",
      toolName: "file_read",
      arguments: { path: "a.rs" },
    });
    harness.emit("run-1", {
      ...base1,
      seq: 4,
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-fb",
      toolName: "file_read",
      output: { content: [{ type: "text", text: "1| ok" }], isError: false },
      durationMs: 6,
    });
    harness.emit("run-1", {
      ...base1,
      seq: 5,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 10, outputTokens: 5 },
      error: { code: "STORAGE_ERROR", message: "Trace 写入失败", retryable: false },
    });

    // 模拟磁盘 get_session_detail 返回 id 为 ":step" 的 fallback_step（append_messages 含工具结果已落盘，
    // 但 append_traces 失败导致硬编码 status: "completed"，合并必须恢复 failed 步态以展示步骤报错）。
    harness.messagesBySession.set("sess-1", [
      { id: "u-fb", role: "user", content: "场景一兜底去重" },
      {
        id: "m-fb",
        role: "assistant",
        content: "磁盘正文",
        status: "completed",
        steps: [
          {
            id: "m-fb:step",
            stepIndex: 0,
            thinkingText: "磁盘脱敏思考 [REDACTED]",
            text: "磁盘正文",
            toolCalls: [
              {
                toolUseId: "tu-fb",
                toolName: "file_read",
                arguments: { path: "a.rs", api_key: "[REDACTED]" },
                output: { content: [{ type: "text", text: "1| ok" }], isError: false },
                status: "completed",
              },
            ],
            status: "completed",
          },
        ],
      },
    ]);

    await userEvent.click(screen.getByRole("button", { name: /^场景一兜底去重/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Trace 写入失败");
    // 去重后只渲染 1 步（绝不把 run-1:step:0 重复追加成第 2 步），恢复 failed 步态使时间轴内可见“执行失败”+错误原因，
    // 并保留磁盘脱敏思考与正文。
    expect(document.querySelectorAll("[data-timeline-step]")).toHaveLength(1);
    expect(screen.getByText("磁盘正文")).toBeVisible();
    expect(screen.getByRole("button", { name: /推理 磁盘脱敏思考 \[REDACTED\]/ })).toBeVisible();
    const fallbackTimeline = document.querySelector("[data-step-timeline]") as HTMLElement;
    expect(within(fallbackTimeline).getByText("执行失败")).toBeVisible();
    expect(within(fallbackTimeline).getByText("Trace 写入失败")).toBeVisible();

    // 场景一b：后台工具执行中被取消且未落 Trace（磁盘产出无出参 fallback_step），切回后工具恢复 cancelled 显示“已中止”。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    await userEvent.type(screen.getByLabelText("输入消息"), "场景一b取消兜底{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-2")).toBe(true);
    });
    await userEvent.click(screen.getByRole("button", { name: "其他会话" }));
    await screen.findByText("hello");

    const base1b = { sessionId: "sess-2", runId: "run-2" };
    harness.emit("run-2", { ...base1b, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-2", {
      ...base1b,
      seq: 1,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-cut",
      toolName: "terminal_exec",
      arguments: { command: "sleep 60" },
    });
    harness.emit("run-2", {
      ...base1b,
      seq: 2,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 8, outputTokens: 1 },
    });
    harness.messagesBySession.set("sess-2", [
      { id: "u-cut-fb", role: "user", content: "场景一b取消兜底" },
      {
        id: "m-cut-fb",
        role: "assistant",
        content: "",
        status: "completed",
        steps: [
          {
            id: "m-cut-fb:step",
            stepIndex: 0,
            toolCalls: [
              {
                toolUseId: "tu-cut",
                toolName: "terminal_exec",
                arguments: { command: "sleep 60", api_key: "[REDACTED]" },
                status: "completed",
              },
            ],
            status: "completed",
          },
        ],
      },
    ]);

    await userEvent.click(screen.getByRole("button", { name: /^场景一b取消兜底/ }));
    expect(await screen.findByText("已停止生成")).toBeVisible();
    expect(document.querySelectorAll("[data-timeline-step]")).toHaveLength(1);
    const cancelTimeline = document.querySelector("[data-step-timeline]") as HTMLElement;
    expect(within(cancelTimeline).getByText("已中止", { selector: "p" })).toHaveClass("text-fg-secondary");

    // 场景二：新建第 3 个后台会话，MessageStop 前断流失败，磁盘返回空 content 与无 text/thinking 的残缺 TraceEntry。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    await userEvent.type(screen.getByLabelText("输入消息"), "场景二断流补全{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-3")).toBe(true);
    });
    await userEvent.click(screen.getByRole("button", { name: "其他会话" }));
    await screen.findByText("hello");

    const base2 = { sessionId: "sess-3", runId: "run-3" };
    harness.emit("run-3", { ...base2, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-3", { ...base2, seq: 1, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "断流前推理" });
    harness.emit("run-3", { ...base2, seq: 2, type: "redacted_thinking", stepIndex: 0, blockIndex: 1 });
    harness.emit("run-3", { ...base2, seq: 3, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "断流前段一" });
    harness.emit("run-3", { ...base2, seq: 4, type: "text_delta", stepIndex: 0, blockIndex: 1, delta: "断流前段二" });
    harness.emit("run-3", {
      ...base2,
      seq: 5,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 12, outputTokens: 4 },
      error: { code: "PROVIDER_ERROR", message: "流式连接中断", retryable: true },
    });

    harness.messagesBySession.set("sess-3", [
      { id: "u-cut", role: "user", content: "场景二断流补全" },
      {
        id: "run-3:step:0",
        role: "assistant",
        content: "",
        status: "failed",
        steps: [
          {
            id: "run-3:step:0",
            stepIndex: 0,
            durationMs: 250,
            toolCalls: [],
            status: "failed",
          },
        ],
      },
    ]);

    await userEvent.click(screen.getByRole("button", { name: /^场景二断流补全/ }));
    expect(await screen.findByText("断流前段一")).toBeVisible();
    expect(screen.getByText("断流前段二")).toBeVisible();
    // mergeDetailWithTerminal 必须同步更新 message.content，失败态不得误渲染“本次回复未完成”。
    expect(screen.queryByText("本次回复未完成")).toBeNull();
    // 展开推理行验证 hasRedactedThinking 已从快照完整恢复。
    await userEvent.click(screen.getByRole("button", { name: /推理 断流前推理/ }));
    expect(screen.getByRole("region", { name: "推理与 Token 详情" })).toHaveTextContent(
      "部分推理内容已由模型加密，无法查看",
    );
  });

  it("T-036 跨会话 approval_requested 不抢当前会话焦点，切回被手动收折的后台会话时穿透折叠并聚焦拒绝", async () => {
    const now = Date.now();
    const fgSession: SessionSummaryDto = {
      id: "sess-fg",
      title: "前台输入会话",
      model: "claude-sonnet-4-5",
      createdAtMs: now - 10_000,
      updatedAtMs: now - 5_000,
      isActive: false,
    };
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [fgSession],
      initialMessages: {
        "sess-fg": [
          { id: "fg-u1", role: "user", content: "前台问题" },
          { id: "fg-a1", role: "assistant", content: "前台回复", status: "completed" },
        ],
      },
    });
    render(<App />);

    await screen.findByText("前台回复");
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    await userEvent.type(screen.getByLabelText("输入消息"), "后台待审批任务{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", { ...base, seq: 1, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "检查文件" });

    // 先在后台会话切到按步视图并手动收折第 1 步与外层时间轴，再切去前台会话并聚焦输入框。
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    await userEvent.click(screen.getByRole("button", { name: /^第 1 步/ }));
    const outerBeforeSwitch = within(screen.getByRole("status")).getByRole("button", { name: /正在思考/ });
    await userEvent.click(outerBeforeSwitch);
    expect(outerBeforeSwitch).toHaveAttribute("aria-expanded", "false");

    await userEvent.click(screen.getByRole("button", { name: "前台输入会话" }));
    await screen.findByText("前台回复");
    const composer = screen.getByLabelText("输入消息");
    await userEvent.click(composer);
    expect(composer).toHaveFocus();

    // 后台会话触发审批请求：不得抢走前台输入框焦点，也不得在前台渲染审批卡。
    harness.emit("run-1", {
      ...base,
      seq: 2,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-cross",
      toolName: "terminal_exec",
      arguments: { command: "cargo test" },
    });
    harness.emit("run-1", {
      ...base,
      seq: 3,
      type: "approval_requested",
      stepIndex: 0,
      toolUseId: "tu-cross",
      toolName: "terminal_exec",
      arguments: { command: "cargo test" },
      reason: "需要审批终端命令",
      riskLevel: "medium",
    });
    expect(composer).toHaveFocus();
    expect(document.querySelector('[data-approval-card="tu-cross"]')).toBeNull();

    // 切回后台会话：待审批卡穿透折叠并自动聚焦“拒绝”，仅汇总条显示唯一中性“等待审批”；切至按步视图可验步骤锁定态。
    await userEvent.click(screen.getByRole("button", { name: /^后台待审批任务/ }));
    const card = document.querySelector('[data-approval-card="tu-cross"]') as HTMLElement;
    expect(card).not.toBeNull();
    expect(within(card).getByRole("button", { name: "拒绝" })).toHaveFocus();
    const outerBtn = within(screen.getByRole("status")).getByRole("button", { name: /^等待审批/ });
    expect(outerBtn).toHaveAttribute("aria-expanded", "true");
    expect(outerBtn).toHaveAttribute("aria-disabled", "true");
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const step0 = document.querySelector('[data-timeline-step="run-1:step:0"]') as HTMLElement;
    expect(step0.querySelector('[data-approval-card="tu-cross"]')).not.toBeNull();
    const stepBtn = screen.getByRole("button", { name: /^第 1 步(?: \d+\.\ds)?$/ });
    expect(stepBtn).toHaveAttribute("aria-expanded", "true");
    expect(stepBtn).toHaveAttribute("aria-disabled", "true");
    expect(stepBtn).not.toHaveTextContent("等待审批");
    expect(stepBtn.querySelector(".animate-breathe")).toBeNull();
  });

  it("T-037 收到 step_started(model) 与 model_finished 后在 step_finished 前立即同步模型名与用量到界面", async () => {
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
    });
    render(<App />);

    await screen.findByText("开始新对话");
    await userEvent.type(screen.getByLabelText("输入消息"), "验证实时模型刷新{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", {
      ...base,
      seq: 0,
      type: "step_started",
      stepIndex: 0,
      model: "router-auto",
    });

    // 切至按步视图核查 step_started 即时显示初始模型与 model_finished 实时刷新上游快照模型与用量。
    await userEvent.click(await screen.findByRole("button", { name: "切换为按步查看" }));
    expect(await screen.findByRole("button", { name: /模型响应 router-auto/ })).toBeInTheDocument();

    // model_finished 到达（尚未收到 step_finished），界面立即刷新为上游快照模型名与用量。
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "model_finished",
      stepIndex: 0,
      model: "claude-sonnet-4-5-20250929",
      firstTokenMs: 240,
      modelDurationMs: 920,
      usage: { inputTokens: 120, outputTokens: 45 },
      stopReason: { kind: "tool_use" },
    });

    expect(
      await screen.findByRole("button", { name: /模型响应 claude-sonnet-4-5-20250929/ }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /模型响应 router-auto/ })).toBeNull();
    // T-038/T-040：步头亦在 model_finished 到达后立即刷新为上游模型、TTFT、tok/s 与 ↑/↓。
    expect(
      screen.getByRole("button", {
        name: /^第 1 步 claude-sonnet-4-5-20250929 \d+\.\ds 首字 240ms 66\.2 tok\/s ↑120 ↓45$/,
      }),
    ).toBeVisible();
  });

  it("T-038 步 0 有落盘 Trace + 步 1 为 fallback_step 切回会话时补齐步指标并重算消息级 ↑/↓ 汇总条", async () => {
    const now = Date.now();
    const otherSession: SessionSummaryDto = {
      id: "sess-bg-other",
      title: "切换目标会话",
      model: "claude-sonnet-4-5",
      createdAtMs: now - 10_000,
      updatedAtMs: now - 5_000,
      isActive: false,
    };
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [otherSession],
      initialMessages: {
        "sess-bg-other": [
          { id: "o-u1", role: "user", content: "对比会话" },
          { id: "o-a1", role: "assistant", content: "对比回复", status: "completed" },
        ],
      },
    });
    render(<App />);

    await screen.findByText("对比回复");
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    await userEvent.type(screen.getByLabelText("输入消息"), "两步部分落盘{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    // 切离到其他会话，后台完成步 0 后在步 1 取消，切回时触发 get_session_detail + mergeDetailWithTerminal。
    await userEvent.click(screen.getByRole("button", { name: "切换目标会话" }));
    await screen.findByText("对比回复");

    const base = { sessionId: "sess-1", runId: "run-1" };
    // 第 0 步完整结束（100/50）；第 1 步模型完成（200/80）后工具阶段取消。
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" });
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "step_finished",
      stepIndex: 0,
      durationMs: 900,
      firstTokenMs: 200,
      modelDurationMs: 700,
      usage: { inputTokens: 100, outputTokens: 50 },
      stopReason: { kind: "tool_use" },
      model: "claude-sonnet-4-5",
    });
    harness.emit("run-1", { ...base, seq: 2, type: "step_started", stepIndex: 1, model: "claude-sonnet-4-5" });
    harness.emit("run-1", { ...base, seq: 3, type: "text_delta", stepIndex: 1, blockIndex: 0, delta: "正在执行第二步" });
    harness.emit("run-1", {
      ...base,
      seq: 4,
      type: "model_finished",
      stepIndex: 1,
      model: "claude-sonnet-4-5-20250929",
      firstTokenMs: 300,
      modelDurationMs: 1100,
      usage: { inputTokens: 200, outputTokens: 80 },
      stopReason: { kind: "tool_use" },
    });
    harness.emit("run-1", {
      ...base,
      seq: 5,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 300, outputTokens: 130 },
    });

    // 模拟磁盘落盘：步 0 有 Trace（磁盘消息级 usage 仅统计了步 0 的 100/50），步 1 仅消息落盘产出 fallback_step。
    harness.messagesBySession.set("sess-1", [
      { id: "m-u1", role: "user", content: "两步部分落盘" },
      {
        id: "m-a1",
        role: "assistant",
        content: "正在执行第二步",
        status: "cancelled",
        usage: { inputTokens: 100, outputTokens: 50 },
        steps: [
          {
            id: "run-1:step:0",
            stepIndex: 0,
            model: "claude-sonnet-4-5",
            durationMs: 900,
            firstTokenMs: 200,
            modelDurationMs: 700,
            usage: { inputTokens: 100, outputTokens: 50 },
            stopReason: { kind: "tool_use" },
            toolCalls: [],
            status: "completed",
          },
          {
            id: "m-a2:step",
            stepIndex: 1,
            text: "正在执行第二步",
            toolCalls: [],
            status: "completed",
          },
        ],
      },
    ]);

    // 切回触发 get_session_detail + mergeDetailWithTerminal。
    await userEvent.click(screen.getByRole("button", { name: /^两步部分落盘/ }));

    // 外层汇总条须同步重算为 100 tok/s 与 ↑300 ↓130（而非停在残缺的 ↑100 ↓50），且第 2 步补齐上游模型、首字、速率与 ↑200 ↓80。
    expect(await screen.findByRole("button", { name: "已停止 2 步 900ms 100 tok/s ↑300 ↓130" })).toBeVisible();
    expect(
      screen.getByRole("button", {
        name: "第 1 步 claude-sonnet-4-5 900ms 首字 200ms 100 tok/s ↑100 ↓50",
      }),
    ).toBeVisible();
    expect(
      screen.getByRole("button", {
        name: "第 2 步 claude-sonnet-4-5-20250929 首字 300ms 100 tok/s ↑200 ↓80",
      }),
    ).toBeVisible();
  });

  it("T-039 App 实时处理 model_progress 刷新模型与首字，approval 挂起/恢复与取消收口保持无错误与状态同步", async () => {
    const timelineSpy = vi.mocked(StepTimeline);
    const latestStep = () => {
      const lastCall = timelineSpy.mock.calls[timelineSpy.mock.calls.length - 1];
      return lastCall?.[0].steps[0];
    };
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.type(screen.getByLabelText("输入消息"), "验证实时进度接入{enter}");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });

    const nowSpy = vi.spyOn(Date, "now");
    try {
      const base = { sessionId: "sess-1", runId: "run-1" };
      nowSpy.mockReturnValue(1000);
      harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0, model: "router-auto" });
      await userEvent.click(await screen.findByRole("button", { name: "切换为按步查看" }));
      expect(
        await screen.findByRole("button", { name: /^第 1 步 router-auto \d+\.\ds 等待首字 \d+\.\ds$/ }),
      ).toBeVisible();
      expect(screen.getByRole("status")).toHaveTextContent("等待模型响应");
      expect(latestStep()?.startedAtMs).toBe(1000);

      // 1. model_progress 在 model_finished 之前即刻刷新上游模型名、liveUsage（无 ↓0）与首字耗时。
      nowSpy.mockReturnValue(1100);
      harness.emit("run-1", {
        ...base,
        seq: 1,
        type: "model_progress",
        stepIndex: 0,
        model: "claude-sonnet-4-5-20250929",
        usage: { inputTokens: 1500, cacheReadTokens: 1000 },
      });
      nowSpy.mockReturnValue(1320);
      harness.emit("run-1", {
        ...base,
        seq: 2,
        type: "model_progress",
        stepIndex: 0,
        firstTokenMs: 320,
      });
      expect(
        await screen.findByRole("button", {
          name: /^第 1 步 claude-sonnet-4-5-20250929 \d+\.\ds 首字 320ms ↑1.5k 缓存 67%$/,
        }),
      ).toBeVisible();
      expect(document.querySelector('[data-token-direction="output"]')).toBeNull();
      expect(latestStep()?.liveUsage).toEqual({ inputTokens: 1500, cacheReadTokens: 1000 });
      expect(latestStep()?.firstTokenMs).toBe(320);

      // 2. 触发审批挂起与恢复均必须经 App.tsx syncSteps() 即时把 pausedAtMs / excludedWaitMs 推入 StepTimeline。
      nowSpy.mockReturnValue(2000);
      harness.emit("run-1", {
        ...base,
        seq: 3,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-live-app",
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
      });
      await waitFor(() => {
        expect(latestStep()?.toolCalls[0]?.startedAtMs).toBe(2000);
      });

      nowSpy.mockReturnValue(5000);
      harness.emit("run-1", {
        ...base,
        seq: 4,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-live-app",
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
        reason: "执行测试需审批",
        riskLevel: "medium",
      });
      expect(await screen.findByText("请求执行终端命令")).toBeVisible();
      expect(screen.getByRole("status")).toHaveTextContent("等待审批");
      await waitFor(() => {
        expect(latestStep()?.pausedAtMs).toBe(5000);
        expect(latestStep()?.toolCalls[0]?.pausedAtMs).toBe(5000);
      });

      nowSpy.mockReturnValue(9500);
      harness.emit("run-1", {
        ...base,
        seq: 5,
        type: "approval_resolved",
        stepIndex: 0,
        toolUseId: "tu-live-app",
        approved: true,
      });
      await waitFor(() => {
        expect(latestStep()?.pausedAtMs).toBeUndefined();
        expect(latestStep()?.excludedWaitMs).toBe(4500);
        expect(latestStep()?.toolCalls[0]?.pausedAtMs).toBeUndefined();
        expect(latestStep()?.toolCalls[0]?.excludedWaitMs).toBe(4500);
      });

      // 3. 流中途取消收口后立即清空 liveUsage 与全部瞬态计时字段，且未收敛 0/0 不渲染虚构 Token 组。
      nowSpy.mockReturnValue(10_000);
      harness.emit("run-1", {
        ...base,
        seq: 6,
        type: "run_finished",
        outcome: "cancelled",
        usage: { inputTokens: 0, outputTokens: 0 },
      });
      expect(await screen.findByText("已停止生成")).toBeVisible();
      expect(screen.getByRole("button", { name: "已停止 1 步" })).toBeVisible();
      expect(document.querySelector('[data-token-scope="summary"]')).toBeNull();
      await waitFor(() => {
        const closed = latestStep();
        expect(closed?.status).toBe("cancelled");
        expect("liveUsage" in (closed ?? {})).toBe(false);
        expect("startedAtMs" in (closed ?? {})).toBe(false);
        expect("pausedAtMs" in (closed ?? {})).toBe(false);
        expect("excludedWaitMs" in (closed ?? {})).toBe(false);
      });
    } finally {
      nowSpy.mockRestore();
    }
  });

  it("设置页保存有效 API 密钥后经 onApiKeyReady 自动清除空白新会话与已有会话的 MISSING_API_KEY 报错且不误清其他错误", async () => {
    const user = userEvent.setup();
    const harness = setupDesktopMock({
      apiKeyConfigured: false,
      initialSessions: [
        { id: "s-1", title: "缺密钥会话", createdAtMs: 2000, updatedAtMs: 2000, isActive: false },
        { id: "s-2", title: "工作区报错会话", createdAtMs: 1000, updatedAtMs: 1000, isActive: false },
      ],
      initialMessages: {
        "s-1": [{ id: "m-1", role: "user", content: "旧提问一" }],
        "s-2": [{ id: "m-2", role: "user", content: "旧提问二" }],
      },
    });
    render(<App />);

    await screen.findByText("旧提问一");

    // 1. 已有会话 s-1 触发 MISSING_API_KEY。
    harness.failNextSend = {
      code: "MISSING_API_KEY",
      message: "请先在设置中配置密钥",
      retryable: false,
    };
    await user.type(screen.getByLabelText("输入消息"), "s1 尝试发送");
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("尚未配置 API 密钥");

    // 2. 已有会话 s-2 触发 INVALID_WORKSPACE（不应被后续保存密钥误清）。
    await user.click(screen.getByRole("button", { name: "工作区报错会话" }));
    await screen.findByText("旧提问二");
    harness.failNextSend = {
      code: "INVALID_WORKSPACE",
      message: "绑定目录已删除",
      retryable: false,
    };
    await user.type(screen.getByLabelText("输入消息"), "s2 尝试发送");
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("工作区路径不可用");

    // 3. 新建空白会话触发 newSessionError = MISSING_API_KEY。
    await user.click(screen.getByRole("button", { name: "新建会话" }));
    harness.failNextSend = {
      code: "MISSING_API_KEY",
      message: "新会话未配置密钥",
      retryable: false,
    };
    await user.type(screen.getByLabelText("输入消息"), "新会话尝试发送");
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("尚未配置 API 密钥");

    // 4. 前往设置页走完整 saveProviderProfile 链路保存新密钥后返回对话。
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(screen.getByRole("tab", { name: "模型广场" }));
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    const dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-valid-123");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(await screen.findByText("配置已保存，已同步 2 个模型")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.queryByRole("alert")).toBeNull();

    // s-1 的 MISSING_API_KEY 已被清除。
    await user.click(screen.getByRole("button", { name: "缺密钥会话" }));
    await screen.findByText("旧提问一");
    expect(screen.queryByRole("alert")).toBeNull();

    // s-2 的 INVALID_WORKSPACE 必须完整保留。
    await user.click(screen.getByRole("button", { name: "工作区报错会话" }));
    await screen.findByText("旧提问二");
    expect(screen.getByRole("alert")).toHaveTextContent("工作区路径不可用：绑定目录已删除");
  });

  it("桌面冷启动 get_runtime_status 与 get_security_policy 拒绝时，macOS 回退预留 72px 安全距且设置页退出 loading 展示读取失败 alert", async () => {
    const user = userEvent.setup();
    const uaSpy = vi.spyOn(window.navigator, "userAgent", "get");
    uaSpy.mockReturnValue("Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5)");
    try {
      setupDesktopMock({
        failRuntimeStatus: {
          code: "STORAGE_ERROR",
          message: "connection.json 损坏",
          retryable: false,
        },
        failSecurityPolicy: {
          code: "STORAGE_ERROR",
          message: "policy.json 损坏",
          retryable: false,
        },
      });
      render(<App />);

      // 等冷启动失败生效，左栏顶部拖拽区因回退 macos 平台应用 pl-[72px]。
      await waitFor(() => {
        const nav = screen.getByRole("navigation", { name: "侧栏" });
        const dragBar = nav.querySelector("[data-tauri-drag-region]");
        expect(dragBar).toHaveClass("pl-[72px]");
      });

      await user.click(screen.getByRole("button", { name: "设置" }));
      await user.click(screen.getByRole("tab", { name: "模型广场" }));
      expect(screen.queryByText("正在读取服务商配置")).toBeNull();
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "无法读取服务商配置：connection.json 损坏",
      );

      await user.click(screen.getByRole("tab", { name: "安全与权限" }));
      expect(screen.queryByText("正在读取持久化安全策略")).toBeNull();
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "无法读取安全策略：policy.json 损坏",
      );
    } finally {
      uaSpy.mockRestore();
    }
  });

  it("已有会话存在 INVALID_WORKSPACE 时重选工作区写盘失败，同步更新 workspaceError 与对话区错误并收口目录选择异常", async () => {
    const user = userEvent.setup();
    const harness = setupDesktopMock({
      initialSessions: [
        {
          id: "s-ws",
          title: "工作区会话",
          workspaceRoot: "/old/missing",
          createdAtMs: 1000,
          updatedAtMs: 1000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-ws": [{ id: "m-ws", role: "user", content: "检查工程" }],
      },
    });
    render(<App />);
    await screen.findByText("检查工程");

    // 1. 先在已有会话触发 INVALID_WORKSPACE。
    harness.failNextSend = {
      code: "INVALID_WORKSPACE",
      message: "原路径不存在",
      retryable: false,
    };
    await user.type(screen.getByLabelText("输入消息"), "读取 README");
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("工作区路径不可用：原路径不存在");

    // 2. 通过目录选择器重选工作区，但 set_session_workspace 拒绝：workspaceError 与对话区 alert 均须刷新为新错误。
    harness.dialogPaths.push("/bad/new-dir");
    harness.failNextWorkspace = {
      code: "INVALID_WORKSPACE",
      message: "新路径不可访问",
      retryable: false,
    };
    await user.click(screen.getByRole("button", { name: "当前工作区：/old/missing" }));
    const wsDialog1 = screen.getByRole("dialog", { name: "会话工作区" });
    await user.click(within(wsDialog1).getByRole("button", { name: "打开文件夹..." }));

    await waitFor(() => {
      expect(harness.workspaceInputs).toContainEqual({
        sessionId: "s-ws",
        workspaceRoot: "/bad/new-dir",
      });
      const alerts = screen.getAllByRole("alert").map((el) => el.textContent ?? "");
      expect(alerts.some((t) => t.includes("工作区路径不可用：新路径不可访问"))).toBe(true);
      expect(alerts.some((t) => t.includes("原路径不存在"))).toBe(false);
    });

    // 3. plugin:dialog|open 本身抛错时，workspaceError 准确展示异常提示。
    harness.failNextDialogOpen = {
      code: "INTERNAL_ERROR",
      message: "系统目录对话框不可用",
      retryable: true,
    };
    const wsDialog2 =
      screen.queryByRole("dialog", { name: "会话工作区" }) ??
      (await (async () => {
        await user.click(screen.getByRole("button", { name: "当前工作区：/old/missing" }));
        return screen.getByRole("dialog", { name: "会话工作区" });
      })());
    await user.click(within(wsDialog2).getByRole("button", { name: "打开文件夹..." }));
    await waitFor(() => {
      const alerts = screen.getAllByRole("alert").map((el) => el.textContent ?? "");
      expect(alerts.some((t) => t.includes("系统目录对话框不可用"))).toBe(true);
    });
  });

  it("list_sessions、get_session_detail（冷启动与切换）与 delete_session 拒绝时退出 loading 并在侧栏展示报错", async () => {
    const user = userEvent.setup();

    // 1. 冷启动 list_sessions 拒绝：侧栏退出加载态并展示 alert。
    setupDesktopMock({
      failNextListSessions: {
        code: "STORAGE_ERROR",
        message: "会话索引表不可读",
        retryable: false,
      },
    });
    const firstRender = render(<App />);
    const nav1 = screen.getByRole("navigation", { name: "侧栏" });
    expect(await within(nav1).findByRole("alert")).toHaveTextContent("会话索引表不可读");
    firstRender.unmount();

    // 2. 冷启动 list_sessions 成功但首个 get_session_detail 拒绝：退出 loading 并展示侧栏 alert。
    const harness2 = setupDesktopMock({
      initialSessions: [
        { id: "s-1", title: "会话一", createdAtMs: 2000, updatedAtMs: 2000, isActive: false },
        { id: "s-2", title: "会话二", createdAtMs: 1000, updatedAtMs: 1000, isActive: false },
      ],
      initialMessages: {
        "s-1": [{ id: "m-1", role: "user", content: "消息一" }],
        "s-2": [{ id: "m-2", role: "user", content: "消息二" }],
      },
      failNextDetail: {
        code: "STORAGE_ERROR",
        message: "冷启动读取会话详情失败",
        retryable: false,
      },
    });
    render(<App />);
    const nav2 = screen.getByRole("navigation", { name: "侧栏" });
    expect(await within(nav2).findByRole("alert")).toHaveTextContent("冷启动读取会话详情失败");
    expect(screen.queryByText("正在加载会话...")).toBeNull();

    // 3. 点击切换到会话二但 get_session_detail 拒绝：退出会话 loading 并展示侧栏 alert。
    harness2.failNextDetail = {
      code: "STORAGE_ERROR",
      message: "切换读取会话详情失败",
      retryable: false,
    };
    await user.click(within(nav2).getByRole("button", { name: "会话二" }));
    expect(await within(nav2).findByRole("alert")).toHaveTextContent("切换读取会话详情失败");
    expect(screen.queryByText("正在加载会话...")).toBeNull();

    // 4. 删除会话二但 delete_session 拒绝：会话保留在侧栏并展示侧栏 alert。
    harness2.failNextDelete = {
      code: "STORAGE_ERROR",
      message: "删除会话写入失败",
      retryable: false,
    };
    await user.click(within(nav2).getByRole("button", { name: "删除会话：会话二" }));
    await user.click(within(nav2).getByRole("button", { name: "确认删除" }));
    expect(await within(nav2).findByRole("alert")).toHaveTextContent("删除会话写入失败");
    await user.click(within(nav2).getByRole("button", { name: "取消删除" }));
    expect(within(nav2).getByRole("button", { name: "会话二" })).toBeInTheDocument();
  });

  it("保存后自动同步乱序防护：后发 B 胜出时先发 A 的失败、旧模型列表（含返回对话卸载设置页）与改名后迟到刷新均不回写", async () => {
    const user = userEvent.setup();
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.deferRefresh = true;
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(screen.getByRole("tab", { name: "模型广场" }));

    // ---- 路径 (a)：同一配置两次保存触发 deferred A、B -> 先 resolve B 成功、再 reject A 失败 ----
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    let dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-A");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(await screen.findByText("配置已保存，正在同步模型…")).toBeVisible();
    expect(harness.deferredRefreshes).toHaveLength(1);

    // 刷新 A 挂起期间不阻塞操作，再次打开编辑器换新密钥保存触发 B。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-B");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(2);

    const refreshA = harness.deferredRefreshes[0];
    const refreshB = harness.deferredRefreshes[1];
    expect(refreshA).toBeDefined();
    expect(refreshB).toBeDefined();

    // 先 resolve B 成功（2 个模型），再 reject A 失败 -> 反馈区保持 B 的成功条数且无 role=alert。
    await act(async () => {
      refreshB?.resolve(["claude-b-1", "claude-b-2"]);
    });
    expect(await screen.findByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");

    await act(async () => {
      refreshA?.reject({
        code: "PROVIDER_ERROR",
        message: "先发 A 超时",
        retryable: true,
      });
    });
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");
    expect(screen.queryByRole("alert")).toBeNull();

    // ---- 路径 (b-1)：留在设置页时先 resolve D（3 个新模型）、再 resolve C（1 个旧模型） ----
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-C");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-D");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(4);

    const refreshC = harness.deferredRefreshes[2];
    const refreshD = harness.deferredRefreshes[3];

    await act(async () => {
      refreshD?.resolve(["claude-d-1", "claude-d-2", "claude-d-3"]);
    });
    expect(await screen.findByRole("status")).toHaveTextContent("配置已保存，已同步 3 个模型");

    await act(async () => {
      refreshC?.resolve(["claude-c-stale"]);
    });
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，已同步 3 个模型");

    // ---- 路径 (b-2)：再次触发两次刷新 E、F -> 先 resolve F -> 点击“返回对话”卸载设置页 -> 再 resolve E ----
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-E");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-F");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(6);

    const refreshE = harness.deferredRefreshes[4];
    const refreshF = harness.deferredRefreshes[5];

    await act(async () => {
      refreshF?.resolve(["claude-f-latest", "claude-f-mini"]);
    });
    expect(await screen.findByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");

    // 点击“返回对话”卸载 SettingsView 与 ProviderProfilesSection，随后过期 E 返回旧模型列表。
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    await act(async () => {
      refreshE?.resolve(["claude-e-stale-overwrite"]);
    });

    // 打开 ModelSwitcher 验证全局 runtimeStatus 与列表仍保持 F 的新模型，不被 E 回写。
    await user.click(screen.getByRole("button", { name: /模型配置：/ }));
    const switcher = screen.getByRole("dialog", { name: "切换模型" });
    expect(within(switcher).getByText("claude-f-latest")).toBeVisible();
    expect(within(switcher).getByText("claude-f-mini")).toBeVisible();
    expect(within(switcher).queryByText("claude-e-stale-overwrite")).toBeNull();

    // ---- 路径 (c)：刷新进行中对同一配置仅改名保存（递增序号不触发新刷新），迟到旧刷新不得把配置名回写 ----
    await user.click(within(switcher).getByRole("button", { name: "前往模型广场..." }));
    await screen.findByRole("heading", { level: 1, name: "模型广场" });
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-G");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(7);
    const refreshG = harness.deferredRefreshes[6];

    // 仅改名保存，不触发新的 refresh，但 handleSaveProfile 递增该配置序号使 G 过期。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    const nameInput = within(dialog).getByLabelText("配置名称");
    await user.clear(nameInput);
    await user.type(nameInput, "Anthropic 改名后");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(7);
    expect(screen.getByText("Anthropic 改名后")).toBeVisible();
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");

    await act(async () => {
      refreshG?.resolve(["claude-g-stale"], "Anthropic 默认");
    });
    expect(screen.getByText("Anthropic 改名后")).toBeVisible();
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");
  });

  it("刷新进行中删除同一配置递增序号：迟到的在途刷新失败或返回均不弹窗报错也不复活已删配置", async () => {
    const user = userEvent.setup();
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.deferRefresh = true;
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(screen.getByRole("tab", { name: "模型广场" }));

    // 1. 触发在途 refresh_provider_models（deferred）。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await user.type(within(editDialog).getByLabelText("API 密钥"), "sk-ant-before-delete");
    await user.click(within(editDialog).getByRole("button", { name: "保存配置" }));
    expect(await screen.findByText("配置已保存，正在同步模型…")).toBeVisible();
    expect(harness.deferredRefreshes).toHaveLength(1);
    const inFlightRefresh = harness.deferredRefreshes[0];

    // 2. 在刷新挂起期间删除并确认删除该配置（handleDeleteProfile 递增该配置序号）。
    await user.click(screen.getByRole("button", { name: "删除 Anthropic 默认" }));
    const confirmDialog = screen.getByRole("dialog", { name: "删除服务商" });
    await user.click(within(confirmDialog).getByRole("button", { name: "确认删除" }));
    expect(await screen.findByRole("status")).toHaveTextContent("已删除服务商并清除密钥");
    expect(screen.queryByRole("button", { name: "编辑 Anthropic 默认" })).toBeNull();

    // 3. 迟到在途刷新因后端检测到已删而 reject，须被序号守卫忽略，页面无 role=alert 且配置不复活。
    await act(async () => {
      inFlightRefresh?.reject({
        code: "INVALID_INPUT",
        message: "连接配置在同步期间已变更，请重试",
        retryable: false,
      });
    });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("已删除服务商并清除密钥");
    expect(screen.queryByRole("button", { name: "编辑 Anthropic 默认" })).toBeNull();
  });

  it("App 端到端串联模型广场卡片实际连通测试（成功展示耗时与失败展示行下告警）", async () => {
    const user = userEvent.setup();
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.testModelLatencyMs = 186;
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(screen.getByRole("tab", { name: "模型广场" }));

    // 当前激活服务商默认展开，点击模型测试按钮直连 test_provider_model。
    await user.click(screen.getByRole("button", { name: "测试模型 claude-sonnet-4-5 连通性" }));
    expect(await screen.findByText("已连通 · 186ms")).toBeVisible();
    expect(harness.testModelInputs).toEqual([
      {
        profileId: "anthropic-default",
        preset: "anthropic",
        model: "claude-sonnet-4-5",
      },
    ]);

    // 复测失败展示“连接失败”及紧凑行下告警。
    harness.failNextTestModel = {
      code: "PROVIDER_ERROR",
      message: "上游模型返回 401 未授权",
      retryable: false,
    };
    await user.click(
      screen.getByRole("button", { name: /重新测试模型 claude-sonnet-4-5 连通性/ }),
    );
    expect(await screen.findByText("连接失败")).toBeVisible();
    expect(screen.getByRole("alert")).toHaveTextContent("上游模型返回 401 未授权");
  });
});

// vitest 里 DEV 恒为 true，上面的用例测不到生产分支；这里锁住源码形态，产物本身由 CI 的 dist 检查兜底。
describe("App 对样板页的引用方式", () => {
  const source: string = APP_SOURCE;

  it("不静态 import 样板页模块", () => {
    expect(source).not.toMatch(/^\s*import\s[^;]*["']@\/features\/design-specimen/m);
  });

  it("只在 import.meta.env.DEV 为真的分支里用 lazy 动态 import", () => {
    expect(source).toMatch(
      /import\.meta\.env\.DEV\s*\?\s*lazy\(\s*\(\)\s*=>\s*import\(\s*["']@\/features\/design-specimen\//,
    );
    expect(source.match(/@\/features\/design-specimen/g)).toHaveLength(1);
  });
});
