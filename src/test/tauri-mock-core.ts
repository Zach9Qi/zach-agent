// E2E（Chromium）与 Vitest（jsdom）共享的 Tauri 2 IPC 模拟内核。
// 约束：仅使用 `import type`（零运行时外部导入、零 Node API），服务商预设由调用方从黄金夹具传入，
// 使 e2e/tauri-mock.ts 可经 ts.transpileModule 直接注入浏览器，desktop-harness 可直接 ESM 导入。

import type { AppInfo } from "../types/ipc-app-info";
import type {
  CancelRunInput,
  ChatMessageDto,
  ChatStreamEnvelope,
  ChatStreamEvent,
  CompactSessionInput,
  CompactSessionResultDto,
  ContextStatusDto,
  RenameSessionInput,
  ResolveApprovalInput,
  RewindPreviewDto,
  RewindSessionInput,
  RewindSessionResultDto,
  RunFinishedOutcome,
  SendMessageInput,
  SessionCompactionDto,
  SessionDetailDto,
  SessionIdInput,
  SessionSummaryDto,
  SetSessionWorkspaceInput,
  StartRunAck,
} from "../types/ipc-chat";
import type { IpcError, Platform } from "../types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "../types/ipc-policy";
import type {
  DeleteProviderProfileInput,
  ModelOverrideDto,
  ModelRefDto,
  ProtocolKind,
  ProviderPresetDto,
  ProviderProfileDto,
  ReasoningEffort,
  RefreshProviderModelsInput,
  ResolvedModelMetaDto,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetActiveModelInput,
  SetCompactionSettingsInput,
  SetMaxStepsInput,
  SetModelFavoriteInput,
  SetReasoningEffortInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "../types/ipc-provider";
import type {
  SetTerminalShellInput,
  TerminalAttachInput,
  TerminalCloseInput,
  TerminalCreateInput,
  TerminalRegistryEvent,
  TerminalResizeInput,
  TerminalSessionDto,
  TerminalShellKind,
  TerminalShellOptionDto,
  TerminalShellsDto,
  TerminalSnapshotDto,
  TerminalStreamEvent,
  TerminalWriteInput,
} from "../types/ipc-terminal";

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
      // 为 true 时在发送完 chunks 后保持打开，等待 cancel_run 或测试显式调用 finish 结束。
      holdOpen?: boolean;
      outcome?: RunFinishedOutcome;
      error?: IpcError;
    };

export interface MockResolveApprovalOutcome {
  resolved?: boolean;
  error?: IpcError;
  // 为 true（默认）时在 auto 模式下同步发出 approval_resolved 事件。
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

export interface RecordedInvokeCall {
  cmd: string;
  args: unknown;
}

export interface ChannelPacket {
  index: number;
  message?: unknown;
  end?: true;
}

export interface TauriInternalsBridge {
  invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  transformCallback: (cb?: (payload: ChannelPacket) => void) => number;
  unregisterCallback: (id: number) => void;
  metadata: {
    currentWindow: { label: string };
    currentWebview: { label: string; windowLabel: string };
  };
}

export interface TauriMockHooks {
  /** 在默认命令路由前执行；返回非 undefined 时直接短路返回该 Promise（供单测注入一次性失败或延迟控制）。 */
  beforeInvoke?: (cmd: string, args: Record<string, unknown>) => Promise<unknown> | undefined;
  /** list_sessions 返回前拦截（供冷启动 deferInitialList 测试）。 */
  interceptListSessions?: (snapshot: SessionSummaryDto[]) => Promise<SessionSummaryDto[]> | undefined;
  /** get_session_detail 返回冻结快照前拦截（供并发乱序 deferDetailFor 测试）。 */
  interceptGetSessionDetail?: (
    sessionId: string,
    snapshot: SessionDetailDto,
  ) => Promise<SessionDetailDto> | undefined;
  /** refresh_provider_models 拦截（供单测 deferRefresh 手动控制解析顺序）。 */
  interceptRefreshModels?: (profileId: string) => Promise<RuntimeStatusDto> | undefined;
  /** send_message 构造完 ack 后拦截（供单测 deferNextSend）。 */
  interceptSendMessage?: (ack: StartRunAck) => Promise<StartRunAck> | undefined;
  /** preview_rewind 构造完 preview 后拦截（供单测 deferNextPreviewRewind）。 */
  interceptPreviewRewind?: (preview: RewindPreviewDto) => Promise<RewindPreviewDto> | undefined;
  /** 单测可在运行期动态覆盖的模型列表/延迟/回退预览读取器。 */
  getDynamicSyncModelsResult?: () => string[] | undefined;
  getDynamicRefreshModelsResult?: () => string[] | undefined;
  getDynamicTestModelLatencyMs?: () => number | undefined;
  getDynamicRewindPreviews?: () => Record<string, Partial<RewindPreviewDto>> | undefined;
}

export interface TauriMockCoreConfig {
  providerPresets: readonly ProviderPresetDto[];
  appInfo?: CommandOutcome<AppInfo>;
  platform?: Platform;
  apiKeyConfigured?: boolean;
  runtimeStatus?: Partial<RuntimeStatusDto>;
  initialStatus?: RuntimeStatusDto;
  terminalShells?: Partial<TerminalShellsDto>;
  securityPolicy?: Partial<SecurityPolicyDto>;
  syncModelsResponse?: string[] | IpcError;
  refreshModelsResponse?: string[] | IpcError;
  refreshModelsResponses?: MockRefreshModelsOutcome[];
  testModelResponse?: MockTestModelOutcome;
  testModelResponses?: MockTestModelOutcome[];
  initialSessions?: SessionSummaryDto[];
  initialMessages?: Record<string, ChatMessageDto[]>;
  initialCompactions?: Record<string, SessionCompactionDto[]>;
  initialContextStatus?: Record<string, ContextStatusDto>;
  initialTerminals?: TerminalSessionDto[];
  initialTerminalReplay?: Record<string, string>;
  terminalCreateError?: IpcError;
  sendPlans?: MockSendPlan[];
  dialogPaths?: Array<string | null>;
  invalidWorkspaces?: string[];
  resolveApprovalOutcomes?: MockResolveApprovalOutcome[];
  rewindPreviews?: Record<string, Partial<RewindPreviewDto>>;
  rewindError?: IpcError;
  /** "auto" 为 E2E 定时推流模式；"manual" 为 Vitest 手动 emit 模式。 */
  streamMode?: "auto" | "manual";
  /** 未知命令处理：E2E 严格拒绝，Vitest 容错返回 undefined。 */
  unknownCommandBehavior?: "reject" | "resolve-undefined";
  /** Vitest 兼容：get_session_detail 冻结快照时为助手消息补齐 status: "completed"。 */
  normalizeAssistantStatusOnDetail?: boolean;
  defaultTestModelLatencyMs?: number;
  /** 投递 Channel 回调时的包装器（Vitest 传入 act 包装）。 */
  onDeliverPacket?: (deliver: () => void) => void;
  scheduleTimer?: (fn: () => void, ms: number) => number;
  clearTimer?: (id: number) => void;
  hooks?: TauriMockHooks;
}

export interface TauriMockCore {
  invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  transformCallback: (cb?: (payload: ChannelPacket) => void) => number;
  unregisterCallback: (id: number) => void;
  createInternals: (invokeOverride?: TauriInternalsBridge["invoke"]) => TauriInternalsBridge;
  emit: (runId: string, envelope: ChatStreamEnvelope) => void;
  finish: (runId: string, outcome: RunFinishedOutcome, error?: IpcError) => void;
  emitTerminalData: (terminalId: string, data: string) => void;
  emitTerminalExited: (terminalId: string, exitCode: number) => void;
  emitTerminalRegistryEvent: (event: TerminalRegistryEvent) => void;
  getStatus: () => RuntimeStatusDto;
  setStatus: (next: RuntimeStatusDto) => void;
  applyRefreshedModels: (
    profileId: string,
    models: readonly string[],
    overrideName?: string,
  ) => RuntimeStatusDto;
  calls: string[];
  detailedCalls: RecordedInvokeCall[];
  channels: Map<string, string>;
  sessions: Map<string, SessionSummaryDto>;
  messagesBySession: Map<string, ChatMessageDto[]>;
  dialogPaths: Array<string | null>;
  resolveApprovalOutcomes: MockResolveApprovalOutcome[];
}

export const DEFAULT_DENIED_PATTERNS: readonly string[] = [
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

export const UNIVERSAL_EFFORTS: readonly ReasoningEffort[] = [
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
];

const DEFAULT_SYNCED_MODELS: readonly string[] = ["claude-sonnet-4-5", "claude-opus-4-1"];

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

function invalidInput(message: string): IpcError {
  return { code: "INVALID_INPUT", message, retryable: false };
}

function isIpcErrorLike(value: unknown): value is IpcError {
  return (
    typeof value === "object" &&
    value !== null &&
    "code" in value &&
    "message" in value &&
    "retryable" in value
  );
}

export function resolveAutoShellOption(
  platform: Platform,
  options: readonly TerminalShellOptionDto[],
): TerminalShellOptionDto | null {
  if (platform !== "windows") {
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

export function makeDefaultTerminalShells(
  platform: Platform,
  override?: Partial<TerminalShellsDto>,
): TerminalShellsDto {
  const defaultOptions: TerminalShellOptionDto[] =
    platform === "windows"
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

  const options = (override?.options ?? defaultOptions).map((o) => ({ ...o }));
  return {
    selected: override && "selected" in override ? (override.selected ?? null) : null,
    effective:
      override && "effective" in override
        ? (override.effective ? { ...override.effective } : null)
        : resolveAutoShellOption(platform, options),
    selectedUnavailable: override?.selectedUnavailable ?? false,
    options,
  };
}

export function makeDefaultSecurityPolicy(
  override?: Partial<SecurityPolicyDto>,
): SecurityPolicyDto {
  return {
    builtinDefaults: override?.builtinDefaults
      ? { ...override.builtinDefaults }
      : {
          fileRead: "allow",
          fileList: "allow",
          fileWrite: "allow",
          fileEdit: "allow",
          terminalExec: "allow",
          terminalList: "allow",
          terminalRead: "allow",
        },
    customRules: (override?.customRules ?? []).map((r) => ({ ...r })),
    deniedPathPatterns: [...(override?.deniedPathPatterns ?? DEFAULT_DENIED_PATTERNS)],
    defaultDeniedPathPatterns: [
      ...(override?.defaultDeniedPathPatterns ?? DEFAULT_DENIED_PATTERNS),
    ],
    enableHighRiskCommandBaseline: true,
  };
}

export function makeDefaultStatus(options: {
  platform: Platform;
  providerPresets: readonly ProviderPresetDto[];
  apiKeyConfigured?: boolean;
  runtimeStatus?: Partial<RuntimeStatusDto>;
}): RuntimeStatusDto {
  const providerPresets: ProviderPresetDto[] = (
    options.runtimeStatus?.providerPresets ?? options.providerPresets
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
    options.apiKeyConfigured !== undefined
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
            apiKeyConfigured: options.apiKeyConfigured,
            modelOverrides: {},
            resolvedModels: {},
          },
        ]
      : [];

  const initialProfiles: ProviderProfileDto[] = options.runtimeStatus?.profiles
    ? options.runtimeStatus.profiles.map((p) => ({
        ...p,
        ...(p.custom ? { custom: { ...p.custom } } : {}),
        syncedModels: [...p.syncedModels],
        customModels: [...p.customModels],
        modelOverrides: cloneModelOverrides(p.modelOverrides),
        resolvedModels: cloneResolvedModels(p.resolvedModels),
      }))
    : fallbackProfiles;

  const defaultActiveProfile = initialProfiles[0] ?? null;
  const defaultActiveModel =
    defaultActiveProfile?.syncedModels[0] ?? defaultActiveProfile?.customModels[0] ?? null;

  return {
    platform: options.platform,
    activeProfileId:
      options.runtimeStatus && "activeProfileId" in options.runtimeStatus
        ? (options.runtimeStatus.activeProfileId ?? null)
        : (defaultActiveProfile?.id ?? null),
    activeModel:
      options.runtimeStatus && "activeModel" in options.runtimeStatus
        ? (options.runtimeStatus.activeModel ?? null)
        : defaultActiveModel,
    reasoningEffort:
      options.runtimeStatus && "reasoningEffort" in options.runtimeStatus
        ? (options.runtimeStatus.reasoningEffort ?? null)
        : null,
    supportedReasoningEfforts: options.runtimeStatus?.supportedReasoningEfforts
      ? [...options.runtimeStatus.supportedReasoningEfforts]
      : [...UNIVERSAL_EFFORTS],
    maxSteps:
      options.runtimeStatus && "maxSteps" in options.runtimeStatus
        ? (options.runtimeStatus.maxSteps ?? null)
        : null,
    autoCompactEnabled:
      options.runtimeStatus && "autoCompactEnabled" in options.runtimeStatus
        ? (options.runtimeStatus.autoCompactEnabled ?? true)
        : true,
    autoCompactThresholdPercent:
      options.runtimeStatus && "autoCompactThresholdPercent" in options.runtimeStatus
        ? (options.runtimeStatus.autoCompactThresholdPercent ?? 85)
        : 85,
    providerPresets,
    favoriteModels: (options.runtimeStatus?.favoriteModels ?? []).map((item) => ({ ...item })),
    recentModels: (options.runtimeStatus?.recentModels ?? []).map((item) => ({ ...item })),
    profiles: initialProfiles,
  };
}

export function cloneStatus(status: RuntimeStatusDto): RuntimeStatusDto {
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
      modelOverrides: cloneModelOverrides(p.modelOverrides),
      resolvedModels: cloneResolvedModels(p.resolvedModels),
    })),
  };
}

export function clonePolicy(policy: SecurityPolicyDto): SecurityPolicyDto {
  return {
    builtinDefaults: { ...policy.builtinDefaults },
    customRules: policy.customRules.map((r) => ({ ...r })),
    deniedPathPatterns: [...policy.deniedPathPatterns],
    defaultDeniedPathPatterns: [...policy.defaultDeniedPathPatterns],
    enableHighRiskCommandBaseline: true,
  };
}

export function cloneTerminalShells(shells: TerminalShellsDto): TerminalShellsDto {
  return {
    selected: shells.selected,
    effective: shells.effective ? { ...shells.effective } : null,
    selectedUnavailable: shells.selectedUnavailable,
    options: shells.options.map((o) => ({ ...o })),
  };
}

export function convergeModelRefs(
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

export function recordRecentModel(
  refs: readonly ModelRefDto[],
  profileId: string,
  model: string,
): ModelRefDto[] {
  return [
    { profileId, model },
    ...refs.filter((item) => !(item.profileId === profileId && item.model === model)),
  ].slice(0, 10);
}

export function validateBaseUrl(raw: string): IpcError | null {
  let parsed: URL;
  try {
    parsed = new URL(raw);
  } catch {
    return invalidInput("baseUrl 格式无效");
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return invalidInput("baseUrl 仅允许 http:// 或 https:// 协议");
  }
  if (!parsed.hostname) {
    return invalidInput("baseUrl 缺少有效主机名");
  }
  if (parsed.username || parsed.password) {
    return invalidInput("baseUrl 不允许内嵌凭据");
  }
  return null;
}

export function hasControlChar(text: string): boolean {
  for (const ch of text) {
    const code = ch.codePointAt(0) ?? 0;
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) return true;
  }
  return false;
}

export function validateWorkspacePath(
  raw: string,
  invalidWorkspaces?: ReadonlySet<string>,
): IpcError | null {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.includes("\0") || hasControlChar(trimmed)) {
    return {
      code: "INVALID_WORKSPACE",
      message: "工作区路径无效或包含非法字符",
      retryable: false,
    };
  }
  const isAbsolute = trimmed.startsWith("/") || /^[A-Za-z]:[\\/]/.test(trimmed);
  if (!isAbsolute || trimmed.startsWith("\\\\") || trimmed.startsWith("//")) {
    return {
      code: "INVALID_WORKSPACE",
      message: `工作区路径必须为本地绝对目录：${trimmed}`,
      retryable: false,
    };
  }
  if (invalidWorkspaces?.has(trimmed)) {
    return {
      code: "INVALID_WORKSPACE",
      message: `工作区目录不存在或不可访问：${trimmed}`,
      retryable: false,
    };
  }
  return null;
}

export function parseChannelToken(raw: unknown): { token: string; id: number } {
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
  return { token: serialized, id: Number(match[1]) };
}

interface ResolvedProviderConnection {
  protocol: ProtocolKind;
  baseUrl: string;
  supportsModelListing: boolean;
}

function resolveProviderConnection(
  presets: readonly ProviderPresetDto[],
  preset: SaveProviderProfileInput["preset"],
  custom: SaveProviderProfileInput["custom"],
): { ok: true; value: ResolvedProviderConnection } | { ok: false; error: IpcError } {
  if (preset === "custom") {
    if (!custom) {
      return { ok: false, error: invalidInput("preset 为 custom 时必须提供 custom 连接配置") };
    }
    const urlErr = validateBaseUrl(custom.baseUrl);
    if (urlErr) return { ok: false, error: urlErr };
    return {
      ok: true,
      value: {
        protocol: custom.protocol,
        baseUrl: custom.baseUrl.trim().replace(/\/+$/, ""),
        supportsModelListing: true,
      },
    };
  }
  if (custom !== undefined) {
    return { ok: false, error: invalidInput("使用内置服务商预设时不能传入 custom 连接配置") };
  }
  const matchedPreset = presets.find((p) => p.id === preset);
  if (!matchedPreset) {
    return { ok: false, error: invalidInput(`未知的服务商预设：${preset}`) };
  }
  return {
    ok: true,
    value: {
      protocol: matchedPreset.protocol,
      baseUrl: matchedPreset.baseUrl,
      supportsModelListing: matchedPreset.supportsModelListing,
    },
  };
}

function cloneModelOverrides(
  raw: Readonly<Record<string, ModelOverrideDto>> | undefined,
): Record<string, ModelOverrideDto> {
  const out: Record<string, ModelOverrideDto> = {};
  if (!raw) return out;
  for (const [key, entry] of Object.entries(raw)) {
    out[key] = entry.pricing ? { ...entry, pricing: { ...entry.pricing } } : { ...entry };
  }
  return out;
}

function cloneResolvedModels(
  raw: Readonly<Record<string, ResolvedModelMetaDto>> | undefined,
): Record<string, ResolvedModelMetaDto> {
  const out: Record<string, ResolvedModelMetaDto> = {};
  if (!raw) return out;
  for (const [key, entry] of Object.entries(raw)) {
    out[key] = entry.pricing
      ? {
          ...entry,
          pricing: {
            ...entry.pricing,
            ...(entry.pricing.contextTiers
              ? { contextTiers: entry.pricing.contextTiers.map((t) => ({ ...t })) }
              : {}),
          },
        }
      : { ...entry };
  }
  return out;
}

function reconcileMockResolvedModels(
  availableModels: readonly string[],
  overrides: Readonly<Record<string, ModelOverrideDto>>,
  existingResolved: Readonly<Record<string, ResolvedModelMetaDto>> | undefined,
  existingOverrides: Readonly<Record<string, ModelOverrideDto>> | undefined,
): Record<string, ResolvedModelMetaDto> {
  const out: Record<string, ResolvedModelMetaDto> = {};
  const seen = new Set<string>();
  for (const modelId of availableModels) {
    if (seen.has(modelId)) continue;
    seen.add(modelId);
    const prev = existingResolved?.[modelId];
    const prevOv = existingOverrides?.[modelId];
    const ov = overrides[modelId];
    const preservedPrevWindow =
      prev && prev.contextWindowSource !== "override"
        ? { window: prev.contextWindow, source: prev.contextWindowSource }
        : undefined;
    const preservedPrevPricing =
      prev?.pricing && prev.pricingSource !== "override"
        ? {
            pricing: {
              ...prev.pricing,
              ...(prev.pricing.contextTiers
                ? { contextTiers: prev.pricing.contextTiers.map((t) => ({ ...t })) }
                : {}),
            },
            source: prev.pricingSource,
          }
        : undefined;
    if (!ov && !preservedPrevWindow && !preservedPrevPricing) continue;
    const preservedDisplayName =
      prev?.displayName !== undefined && prev.displayName !== prevOv?.displayName
        ? prev.displayName
        : undefined;
    const preservedMaxOutput =
      prev?.maxOutputTokens !== undefined && prev.maxOutputTokens !== prevOv?.maxOutputTokens
        ? prev.maxOutputTokens
        : undefined;
    const displayName = ov?.displayName ?? preservedDisplayName;
    const maxOutputTokens = ov?.maxOutputTokens ?? preservedMaxOutput;
    const contextWindow = ov?.contextWindow ?? preservedPrevWindow?.window ?? 32_768;
    const contextWindowSource =
      ov?.contextWindow !== undefined ? "override" : (preservedPrevWindow?.source ?? "default");
    const pricing = ov?.pricing ? { ...ov.pricing } : preservedPrevPricing?.pricing;
    const pricingSource =
      ov?.pricing !== undefined ? "override" : preservedPrevPricing?.source;
    out[modelId] = {
      ...(displayName !== undefined ? { displayName } : {}),
      contextWindow,
      contextWindowSource,
      ...(maxOutputTokens !== undefined ? { maxOutputTokens } : {}),
      ...(pricing !== undefined ? { pricing } : {}),
      ...(pricingSource !== undefined ? { pricingSource } : {}),
    };
  }
  return out;
}

function validateModelOverrides(
  raw: Record<string, ModelOverrideDto> | undefined,
): { ok: true; value: Record<string, ModelOverrideDto> } | { ok: false; error: IpcError } {
  const out: Record<string, ModelOverrideDto> = {};
  if (!raw) return { ok: true, value: out };
  for (const [rawModel, entry] of Object.entries(raw)) {
    const model = rawModel.trim();
    if (!model || hasControlChar(model)) {
      return { ok: false, error: invalidInput("模型名不能为空或包含控制字符") };
    }
    if (model in out) {
      return { ok: false, error: invalidInput(`模型 \`${model}\` 的覆写配置存在重复键`) };
    }
    const normalized: ModelOverrideDto = {};
    if (entry.displayName !== undefined) {
      const trimmedName = entry.displayName.trim();
      if (!trimmedName || hasControlChar(entry.displayName)) {
        return { ok: false, error: invalidInput(`模型 \`${model}\` 的展示名称无效`) };
      }
      normalized.displayName = trimmedName;
    }
    if (entry.contextWindow !== undefined) {
      const w = entry.contextWindow;
      if (!Number.isInteger(w) || w < 1024 || w > 10_000_000) {
        return {
          ok: false,
          error: invalidInput(
            `模型 \`${model}\` 的上下文窗口须在 1024 到 10000000 之间，当前为 ${String(w)}`,
          ),
        };
      }
      normalized.contextWindow = w;
    }
    if (entry.maxOutputTokens !== undefined) {
      const m = entry.maxOutputTokens;
      if (!Number.isInteger(m) || m < 1 || m > 2_000_000) {
        return {
          ok: false,
          error: invalidInput(`模型 \`${model}\` 的最大输出 Token 越界：${String(m)}`),
        };
      }
      normalized.maxOutputTokens = m;
    }
    if (entry.pricing !== undefined) {
      const p = entry.pricing;
      const prices = [
        p.inputPerMillion,
        p.outputPerMillion,
        ...(p.cacheReadPerMillion !== undefined ? [p.cacheReadPerMillion] : []),
        ...(p.cacheWritePerMillion !== undefined ? [p.cacheWritePerMillion] : []),
      ];
      if (prices.some((v) => !Number.isFinite(v) || v < 0 || v > 100_000)) {
        return { ok: false, error: invalidInput(`模型 \`${model}\` 的单价配置无效`) };
      }
      normalized.pricing = { ...p };
    }
    if (
      normalized.displayName !== undefined ||
      normalized.contextWindow !== undefined ||
      normalized.maxOutputTokens !== undefined ||
      normalized.pricing !== undefined
    ) {
      out[model] = normalized;
    }
  }
  return { ok: true, value: out };
}

function dedupeModelNames(models: readonly string[]): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const raw of models) {
    const normalized = raw.trim();
    if (normalized && !seen.has(normalized)) {
      seen.add(normalized);
      out.push(normalized);
    }
  }
  return out;
}

export function createTauriMockCore(config: TauriMockCoreConfig): TauriMockCore {
  const streamMode = config.streamMode ?? "auto";
  const unknownCommandBehavior = config.unknownCommandBehavior ?? "reject";
  const normalizeAssistantStatusOnDetail = config.normalizeAssistantStatusOnDetail ?? false;
  const defaultTestModelLatencyMs = config.defaultTestModelLatencyMs ?? 186;
  const hooks = config.hooks;
  const scheduleTimer =
    config.scheduleTimer ?? ((fn: () => void, ms: number) => Number(globalThis.setTimeout(fn, ms)));
  const clearTimer = config.clearTimer ?? ((id: number) => globalThis.clearTimeout(id));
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

  let status: RuntimeStatusDto = config.initialStatus
    ? cloneStatus(config.initialStatus)
    : makeDefaultStatus({
        platform: resolvedPlatform,
        providerPresets: config.providerPresets,
        ...(config.apiKeyConfigured !== undefined
          ? { apiKeyConfigured: config.apiKeyConfigured }
          : {}),
        ...(config.runtimeStatus ? { runtimeStatus: config.runtimeStatus } : {}),
      });

  let policy: SecurityPolicyDto = makeDefaultSecurityPolicy(config.securityPolicy);
  let terminalShells: TerminalShellsDto = makeDefaultTerminalShells(
    status.platform,
    config.terminalShells,
  );

  const calls: string[] = [];
  const detailedCalls: RecordedInvokeCall[] = [];
  const sessions = new Map<string, SessionSummaryDto>();
  const messagesBySession = new Map<string, ChatMessageDto[]>();
  const compactionsBySession = new Map<string, SessionCompactionDto[]>();
  const contextStatusBySession = new Map<string, ContextStatusDto>();
  for (const s of config.initialSessions ?? []) {
    sessions.set(s.id, { ...s });
    messagesBySession.set(s.id, [...(config.initialMessages?.[s.id] ?? [])]);
    compactionsBySession.set(s.id, [...(config.initialCompactions?.[s.id] ?? [])]);
    const ctx = config.initialContextStatus?.[s.id];
    if (ctx) {
      contextStatusBySession.set(s.id, { ...ctx });
    }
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
  const channels = new Map<string, string>();
  const runs = new Map<string, ActiveMockRun>();
  const pendingApprovalSteps = new Map<string, number>();

  const terminals = new Map<string, TerminalSessionDto>();
  const terminalReplays = new Map<string, string>();
  const terminalSeqs = new Map<string, number>();
  const terminalLineBuffers = new Map<string, string>();
  const terminalStatusChannelIds = new Set<number>();
  const terminalAttachChannelIds = new Map<string, Set<number>>();
  for (const term of config.initialTerminals ?? []) {
    terminals.set(term.terminalId, { ...term, commandState: { ...term.commandState } });
    terminalReplays.set(term.terminalId, config.initialTerminalReplay?.[term.terminalId] ?? "");
    terminalSeqs.set(term.terminalId, 1);
    terminalLineBuffers.set(term.terminalId, "");
  }

  let nextCallbackId = 1;
  let runCounter = 0;
  let sessionCounter = 0;
  let messageCounter = 0;
  let terminalCounter = terminals.size;
  let windowMaximized = false;

  function cloneTerminal(term: TerminalSessionDto): TerminalSessionDto {
    return { ...term, commandState: { ...term.commandState } };
  }

  function terminalBasename(cwd: string): string {
    const trimmed = cwd.replace(/[\\/]+$/, "");
    const parts = trimmed.split(/[\\/]/);
    return parts[parts.length - 1] || trimmed || "~";
  }

  function defaultTerminalShellKind(): TerminalShellKind {
    if (status.platform === "macos") return "zsh";
    if (status.platform === "windows") return "pwsh";
    return "bash";
  }

  function buildZshPrompt(cwd: string): string {
    const dir = terminalBasename(cwd);
    return `\x1b[1;32m➜\x1b[0m  \x1b[36m${dir}\x1b[0m \x1b[90mgit:(\x1b[31mmain\x1b[90m)\x1b[0m `;
  }

  function broadcastTerminalRegistry(event: TerminalRegistryEvent): void {
    const payload =
      event.kind === "created" || event.kind === "updated"
        ? { ...event, session: cloneTerminal(event.session) }
        : { ...event };
    for (const chId of terminalStatusChannelIds) {
      pushPacket(chId, { message: payload });
    }
  }

  function emitTerminalDataInternal(terminalId: string, data: string): void {
    if (!terminals.has(terminalId)) return;
    const nextSeq = (terminalSeqs.get(terminalId) ?? 0) + 1;
    terminalSeqs.set(terminalId, nextSeq);
    terminalReplays.set(terminalId, (terminalReplays.get(terminalId) ?? "") + data);
    const event: TerminalStreamEvent = { kind: "data", seq: nextSeq, data };
    for (const chId of terminalAttachChannelIds.get(terminalId) ?? []) {
      pushPacket(chId, { message: event });
    }
  }

  function emitTerminalExitedInternal(terminalId: string, exitCode: number): void {
    const existing = terminals.get(terminalId);
    if (!existing) return;
    const updated: TerminalSessionDto = {
      ...existing,
      commandState: { kind: "exited", exitCode },
      awaitingInput: false,
    };
    terminals.set(terminalId, updated);
    const nextSeq = (terminalSeqs.get(terminalId) ?? 0) + 1;
    terminalSeqs.set(terminalId, nextSeq);
    const streamEv: TerminalStreamEvent = { kind: "exited", seq: nextSeq, exitCode };
    for (const chId of terminalAttachChannelIds.get(terminalId) ?? []) {
      pushPacket(chId, { message: streamEv });
    }
    broadcastTerminalRegistry({ kind: "exited", terminalId, exitCode });
  }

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
    deliverPacket(() => cb({ index, ...packet }));
  }

  function persistAssistantBuffer(
    run: ActiveMockRun,
    outcome: RunFinishedOutcome,
    finishedAtMs: number,
  ): void {
    if (run.assistantText.length === 0 || !sessions.has(run.sessionId)) return;
    const list = messagesBySession.get(run.sessionId) ?? [];
    list.push({
      id: `mock-asst-${++messageCounter}`,
      role: "assistant",
      content: run.assistantText,
      createdAtMs: finishedAtMs,
      status: outcome,
    });
    messagesBySession.set(run.sessionId, list);
    const existing = sessions.get(run.sessionId);
    if (existing) {
      sessions.set(run.sessionId, {
        ...existing,
        updatedAtMs: Math.max(existing.updatedAtMs, finishedAtMs),
      });
    }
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
    } else if (envelope.type === "run_finished" && streamMode === "manual") {
      run.finished = true;
      persistAssistantBuffer(run, envelope.outcome, envelope.finishedAtMs);
    }
    pushPacket(run.channelId, { message: envelope });
  }

  function concludeRun(run: ActiveMockRun, outcome: RunFinishedOutcome, error?: IpcError): void {
    if (run.finished) return;
    run.finished = true;
    for (const timer of run.timers) {
      clearTimer(timer);
    }
    run.timers.length = 0;
    const finishedAtMs = Date.now();
    persistAssistantBuffer(run, outcome, finishedAtMs);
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

  function applyRefreshedModels(
    profileId: string,
    models: readonly string[],
    overrideName?: string,
  ): RuntimeStatusDto {
    const dedupedSynced = dedupeModelNames(models);
    const nextProfiles = status.profiles.map((p) => {
      if (p.id !== profileId) return p;
      return {
        ...p,
        ...(overrideName !== undefined ? { name: overrideName } : {}),
        syncedModels: dedupedSynced,
      };
    });
    const updatedProfile = nextProfiles.find((p) => p.id === profileId);
    const available = updatedProfile
      ? [...updatedProfile.syncedModels, ...updatedProfile.customModels]
      : [];
    const availableSet = new Set(available);
    let nextActiveModel = status.activeModel;
    if (status.activeProfileId === profileId) {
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
    return cloneStatus(status);
  }

  function resolveRewindPreviewOverride(messageId: string): Partial<RewindPreviewDto> | undefined {
    const dynamic = hooks?.getDynamicRewindPreviews?.();
    return dynamic?.[messageId] ?? config.rewindPreviews?.[messageId];
  }

  function handleSaveProviderProfile(input: SaveProviderProfileInput | undefined): Promise<unknown> {
    if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
    if (!input.id.trim()) return Promise.reject(invalidInput("profile id 不能为空"));
    if (!input.name.trim()) return Promise.reject(invalidInput("配置名称不能为空"));

    const conn = resolveProviderConnection(status.providerPresets, input.preset, input.custom);
    if (!conn.ok) return Promise.reject(conn.error);

    const overridesResult = validateModelOverrides(input.modelOverrides);
    if (!overridesResult.ok) return Promise.reject(overridesResult.error);

    const hasApiKey = input.apiKey !== undefined && input.apiKey !== null;
    if (hasApiKey && input.apiKey?.trim() === "") {
      return Promise.reject(invalidInput("apiKey 不能为空白字符串"));
    }
    if (hasApiKey && input.clearApiKey) {
      return Promise.reject(invalidInput("不能同时设置 apiKey 与 clearApiKey"));
    }

    const trimmedId = input.id.trim();
    const existingIdx = status.profiles.findIndex((p) => p.id === trimmedId);
    const existingProfile = existingIdx >= 0 ? status.profiles[existingIdx] : undefined;
    if (existingProfile && existingProfile.preset !== input.preset) {
      return Promise.reject(invalidInput("已有连接配置不允许变更服务商预设，请新建连接配置"));
    }
    const prevConfigured = existingProfile?.apiKeyConfigured ?? false;
    const nextProfile: ProviderProfileDto = {
      id: trimmedId,
      name: input.name.trim(),
      preset: input.preset,
      protocol: conn.value.protocol,
      baseUrl: conn.value.baseUrl,
      ...(input.preset === "custom" && input.custom
        ? { custom: { ...input.custom, baseUrl: conn.value.baseUrl } }
        : {}),
      maxOutputTokens:
        conn.value.protocol === "anthropic_messages" ? (input.maxOutputTokens ?? null) : null,
      syncedModels: [...input.syncedModels],
      customModels: [...input.customModels],
      supportsModelListing: conn.value.supportsModelListing,
      apiKeyConfigured: input.clearApiKey ? false : hasApiKey ? true : prevConfigured,
      modelOverrides: overridesResult.value,
      resolvedModels: reconcileMockResolvedModels(
        [...input.syncedModels, ...input.customModels],
        overridesResult.value,
        existingProfile?.resolvedModels,
        existingProfile?.modelOverrides,
      ),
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
    return Promise.resolve(cloneStatus(status));
  }

  function handleSyncProviderModels(input: SyncProviderModelsInput | undefined): Promise<unknown> {
    if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
    const conn = resolveProviderConnection(status.providerPresets, input.preset, input.custom);
    if (!conn.ok) return Promise.reject(conn.error);
    if (!conn.value.supportsModelListing) {
      return Promise.reject(invalidInput("当前服务商预设不支持自动拉取模型列表"));
    }
    const hasKey = input.apiKey !== undefined && input.apiKey !== null;
    if (hasKey) {
      if (input.apiKey?.trim() === "") {
        return Promise.reject(invalidInput("apiKey 不能为空白字符串"));
      }
    } else {
      const saved = status.profiles.find((p) => p.id === input.profileId);
      if (!saved) {
        return Promise.reject(invalidInput("未提供临时 API 密钥时必须指向已保存的连接配置"));
      }
      if (
        saved.preset !== input.preset ||
        saved.protocol !== conn.value.protocol ||
        saved.baseUrl !== conn.value.baseUrl
      ) {
        return Promise.reject(invalidInput("修改连接配置后同步模型必须提供新的 API 密钥"));
      }
      if (!saved.apiKeyConfigured) {
        return Promise.reject({
          code: "MISSING_API_KEY",
          message: `配置「${saved.name}」尚未配置 API 密钥`,
          retryable: false,
        });
      }
    }
    const dynamicModels = hooks?.getDynamicSyncModelsResult?.();
    if (dynamicModels) {
      const result: SyncProviderModelsResult = {
        models: [...dynamicModels],
        resolvedModels: {},
      };
      return Promise.resolve(result);
    }
    if (config.syncModelsResponse && !Array.isArray(config.syncModelsResponse)) {
      return Promise.reject(config.syncModelsResponse);
    }
    const result: SyncProviderModelsResult = {
      models: Array.isArray(config.syncModelsResponse)
        ? [...config.syncModelsResponse]
        : [...DEFAULT_SYNCED_MODELS],
      resolvedModels: {},
    };
    return Promise.resolve(result);
  }

  function handleRefreshProviderModels(
    input: RefreshProviderModelsInput | undefined,
  ): Promise<unknown> {
    if (!input || typeof input.profileId !== "string" || !input.profileId.trim()) {
      return Promise.reject(invalidInput("profileId 不能为空"));
    }
    const intercepted = hooks?.interceptRefreshModels?.(input.profileId);
    if (intercepted) return intercepted;

    const saved = status.profiles.find((p) => p.id === input.profileId);
    if (!saved) {
      return Promise.reject(invalidInput(`连接配置 \`${input.profileId}\` 不存在`));
    }
    if (!saved.supportsModelListing) {
      return Promise.reject(invalidInput("当前服务商预设不支持自动拉取模型列表"));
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
    const dynamicModels = hooks?.getDynamicRefreshModelsResult?.();
    const nextOutcome: MockRefreshModelsOutcome =
      refreshModelsQueue.shift() ??
      dynamicModels ??
      config.refreshModelsResponse ??
      [...DEFAULT_SYNCED_MODELS];

    let refreshError: IpcError | undefined;
    let refreshModels: string[] = [...DEFAULT_SYNCED_MODELS];
    let delayMs = 0;
    if (Array.isArray(nextOutcome)) {
      refreshModels = [...nextOutcome];
    } else if (isIpcErrorLike(nextOutcome)) {
      refreshError = nextOutcome;
    } else {
      refreshError = nextOutcome.error;
      if (nextOutcome.models !== undefined) {
        refreshModels = [...nextOutcome.models];
      }
      delayMs = nextOutcome.delayMs ?? 0;
    }

    const finishRefresh = (): Promise<RuntimeStatusDto> => {
      if (refreshError) return Promise.reject(refreshError);
      const current = status.profiles.find((p) => p.id === input.profileId);
      if (
        !current ||
        current.preset !== snapshotPreset ||
        current.protocol !== snapshotProtocol ||
        current.baseUrl !== snapshotBaseUrl
      ) {
        return Promise.reject(invalidInput("连接配置在同步期间已变更，请重试"));
      }
      return Promise.resolve(applyRefreshedModels(input.profileId, refreshModels));
    };

    if (delayMs > 0) {
      return new Promise<RuntimeStatusDto>((resolve, reject) => {
        scheduleTimer(() => {
          finishRefresh().then(resolve, reject);
        }, delayMs);
      });
    }
    return finishRefresh();
  }

  function handleTestProviderModel(input: TestProviderModelInput | undefined): Promise<unknown> {
    const model = typeof input?.model === "string" ? input.model.trim() : "";
    if (!input || !model) {
      return Promise.reject(invalidInput("模型名不能为空"));
    }
    const conn = resolveProviderConnection(status.providerPresets, input.preset, input.custom);
    if (!conn.ok) return Promise.reject(conn.error);

    const hasKey = input.apiKey !== undefined && input.apiKey !== null;
    if (hasKey) {
      if (!input.apiKey?.trim()) {
        return Promise.reject(invalidInput("API Key 不能为空或纯空白"));
      }
    } else {
      const saved = input.profileId
        ? status.profiles.find((p) => p.id === input.profileId)
        : undefined;
      if (!saved) {
        return Promise.reject(invalidInput("连接配置不存在"));
      }
      if (
        saved.preset !== input.preset ||
        saved.protocol !== conn.value.protocol ||
        saved.baseUrl !== conn.value.baseUrl
      ) {
        return Promise.reject(
          invalidInput(
            "修改服务商预设、协议或 Base URL 后须重新输入 API Key 或先保存配置，不允许跨地址复用已存密钥",
          ),
        );
      }
      if (!saved.apiKeyConfigured) {
        return Promise.reject({
          code: "MISSING_API_KEY",
          message: `连接配置 \`${saved.name}\` 尚未配置 API 密钥`,
          retryable: false,
        });
      }
    }

    const dynamicLatency = hooks?.getDynamicTestModelLatencyMs?.();
    const nextOutcome: MockTestModelOutcome =
      testModelQueue.shift() ??
      config.testModelResponse ??
      { latencyMs: dynamicLatency ?? defaultTestModelLatencyMs };
    let testError: IpcError | undefined;
    let latencyMs = dynamicLatency ?? defaultTestModelLatencyMs;
    let delayMs = 0;
    if (isIpcErrorLike(nextOutcome)) {
      testError = nextOutcome;
    } else {
      testError = nextOutcome.error;
      if (nextOutcome.latencyMs !== undefined) {
        latencyMs = nextOutcome.latencyMs;
      }
      delayMs = nextOutcome.delayMs ?? 0;
    }

    const finishTest = (): Promise<TestProviderModelResult> => {
      if (testError) return Promise.reject(testError);
      return Promise.resolve({ model, latencyMs });
    };

    if (delayMs > 0) {
      return new Promise<TestProviderModelResult>((resolve, reject) => {
        scheduleTimer(() => {
          finishTest().then(resolve, reject);
        }, delayMs);
      });
    }
    return finishTest();
  }

  function handleSendMessage(args: Record<string, unknown>): Promise<unknown> {
    const input = args.input as SendMessageInput | undefined;
    if (!input || !input.content.trim()) {
      return Promise.reject(invalidInput("消息内容不能为空"));
    }
    const activeProfile = status.profiles.find((p) => p.id === status.activeProfileId) ?? null;
    if (!activeProfile || !status.activeModel) {
      return Promise.reject(invalidInput("尚未配置激活的模型连接"));
    }
    if (!activeProfile.apiKeyConfigured) {
      return Promise.reject({
        code: "MISSING_API_KEY",
        message: `未配置「${activeProfile.name}」的 API Key`,
        retryable: false,
      });
    }

    const plan =
      streamMode === "auto"
        ? (sendPlans.shift() ?? {
            kind: "stream" as const,
            chunks: [{ delayMs: 20, delta: `已收到：${input.content}` }],
          })
        : undefined;
    if (plan?.kind === "reject") {
      return Promise.reject(plan.error);
    }

    const { token: channelToken, id: channelId } = parseChannelToken(args.onEvent);
    const sessionId =
      input.sessionId ?? (plan?.kind === "stream" ? plan.sessionId : undefined) ?? `sess-${++sessionCounter}`;
    if (streamMode === "auto" && isSessionRunning(sessionId)) {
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
        if (streamMode === "auto") {
          const wsErr = validateWorkspacePath(existing.workspaceRoot, invalidWorkspaces);
          if (wsErr) return Promise.reject(wsErr);
        }
        effectiveWorkspaceRoot = existing.workspaceRoot;
      }
    } else if (input.workspaceRoot !== undefined && input.workspaceRoot !== null) {
      if (streamMode === "auto") {
        const wsErr = validateWorkspacePath(input.workspaceRoot, invalidWorkspaces);
        if (wsErr) return Promise.reject(wsErr);
      }
      effectiveWorkspaceRoot = input.workspaceRoot.trim();
    }

    const now = Date.now();
    if (!sessions.has(sessionId)) {
      const firstLine = input.content.trim().split(/\r?\n/)[0]?.trim() ?? "";
      sessions.set(sessionId, {
        id: sessionId,
        title: Array.from(firstLine).slice(0, 48).join("") || "新对话",
        model: status.activeModel,
        ...(effectiveWorkspaceRoot !== undefined ? { workspaceRoot: effectiveWorkspaceRoot } : {}),
        createdAtMs: now,
        updatedAtMs: now,
        isActive: false,
      });
      messagesBySession.set(sessionId, []);
    } else {
      const existing = sessions.get(sessionId);
      if (existing) {
        sessions.set(sessionId, {
          ...existing,
          updatedAtMs: Math.max(existing.updatedAtMs, now),
        });
      }
    }

    const history = messagesBySession.get(sessionId) ?? [];
    const committedUserId = `mock-user-${++messageCounter}`;
    const turnSeq = history.length;
    history.push({
      id: committedUserId,
      role: "user",
      content: input.content,
      createdAtMs: now,
    });
    messagesBySession.set(sessionId, history);

    const runId = (plan?.kind === "stream" ? plan.runId : undefined) ?? `run-${++runCounter}`;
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
    channels.set(runId, channelToken);
    status = {
      ...status,
      recentModels: recordRecentModel(status.recentModels, activeProfile.id, status.activeModel),
    };

    if (streamMode === "auto" && plan?.kind === "stream") {
      let elapsed = 0;
      const startTimer = scheduleTimer(() => {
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
        const timer = scheduleTimer(() => {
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
        const finishTimer = scheduleTimer(() => {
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
    }

    const ackWorkspace = sessions.get(sessionId)?.workspaceRoot ?? effectiveWorkspaceRoot;
    const ack: StartRunAck = {
      sessionId,
      runId,
      ...(ackWorkspace !== undefined ? { workspaceRoot: ackWorkspace } : {}),
    };
    const intercepted = hooks?.interceptSendMessage?.(ack);
    if (intercepted) return intercepted;
    return Promise.resolve(ack);
  }

  function invoke(cmd: string, args: Record<string, unknown> = {}): Promise<unknown> {
    calls.push(cmd);
    let safeArgs: unknown;
    try {
      safeArgs = JSON.parse(JSON.stringify(args));
    } catch {
      safeArgs = args;
    }
    detailedCalls.push({ cmd, args: safeArgs });

    const preIntercepted = hooks?.beforeInvoke?.(cmd, args);
    if (preIntercepted !== undefined) return preIntercepted;

    if (cmd === "plugin:window|is_maximized") {
      return Promise.resolve(windowMaximized);
    }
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
        return Promise.resolve(cloneStatus(status));

      case "get_terminal_shells":
        return Promise.resolve(cloneTerminalShells(terminalShells));

      case "set_terminal_shell": {
        const input = args.input as SetTerminalShellInput | undefined;
        if (!input || !("shell" in input)) {
          return Promise.reject(invalidInput("缺少 shell 参数"));
        }
        if (input.shell === null) {
          terminalShells = {
            ...terminalShells,
            selected: null,
            effective: resolveAutoShellOption(status.platform, terminalShells.options),
            selectedUnavailable: false,
          };
          return Promise.resolve(cloneTerminalShells(terminalShells));
        }
        const matched = terminalShells.options.find(
          (o) => o.id === input.shell && o.available,
        );
        if (!matched) {
          return Promise.reject(
            invalidInput(`终端 shell \`${input.shell}\` 不可用或不适用于当前操作系统`),
          );
        }
        terminalShells = {
          ...terminalShells,
          selected: input.shell,
          effective: { ...matched },
          selectedUnavailable: false,
        };
        return Promise.resolve(cloneTerminalShells(terminalShells));
      }

      case "get_security_policy":
        return Promise.resolve(clonePolicy(policy));

      case "save_security_policy": {
        const raw = args.input as (SaveSecurityPolicyInput & Record<string, unknown>) | undefined;
        if (!raw) return Promise.reject(invalidInput("缺少 input 参数"));
        if ("enableHighRiskCommandBaseline" in raw) {
          return Promise.reject(invalidInput("不允许通过 IPC 修改高危命令拒绝基线"));
        }
        policy = {
          ...policy,
          builtinDefaults: { ...raw.builtinDefaults },
          customRules: raw.customRules.map((r) => ({ ...r })),
          deniedPathPatterns: [...raw.deniedPathPatterns],
          enableHighRiskCommandBaseline: true,
        };
        return Promise.resolve(clonePolicy(policy));
      }

      case "list_sessions": {
        const snapshot = listSortedSessions();
        const intercepted = hooks?.interceptListSessions?.(snapshot);
        return intercepted ?? Promise.resolve(snapshot);
      }

      case "get_session_detail": {
        const input = args.input as SessionIdInput | undefined;
        if (!input || !input.sessionId.trim()) {
          return Promise.reject(invalidInput("sessionId 不能为空"));
        }
        const found = sessions.get(input.sessionId);
        if (!found) {
          return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
        }
        const active = isSessionRunning(found.id);
        const rawMessages = messagesBySession.get(found.id) ?? [];
        const messages = normalizeAssistantStatusOnDetail
          ? rawMessages.map((m) => ({
              ...m,
              ...(m.role === "assistant" ? { status: "completed" as const } : {}),
            }))
          : [...rawMessages];
        const ctxStatus = contextStatusBySession.get(found.id);
        const snapshot: SessionDetailDto = {
          session: { ...found, isActive: active },
          messages,
          isActive: active,
          compactions: [...(compactionsBySession.get(found.id) ?? [])],
          ...(ctxStatus ? { contextStatus: { ...ctxStatus } } : {}),
        };
        const intercepted = hooks?.interceptGetSessionDetail?.(input.sessionId, snapshot);
        return intercepted ?? Promise.resolve(snapshot);
      }

      case "rename_session": {
        const input = args.input as RenameSessionInput | undefined;
        if (!input || !input.sessionId.trim()) {
          return Promise.reject(invalidInput("sessionId 不能为空"));
        }
        const trimmed = input.title.trim();
        if (!trimmed) return Promise.reject(invalidInput("会话标题不能为空"));
        if (Array.from(trimmed).length > 120) {
          return Promise.reject(invalidInput("会话标题不能超过 120 个字符"));
        }
        if (hasControlChar(trimmed)) {
          return Promise.reject(invalidInput("会话标题不能包含控制字符"));
        }
        const found = sessions.get(input.sessionId);
        if (!found) {
          return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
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
          return Promise.reject(invalidInput("sessionId 不能为空"));
        }
        if (isSessionRunning(input.sessionId)) {
          return Promise.reject({
            code: "RUN_ALREADY_ACTIVE",
            message: "会话正在生成中，无法删除",
            retryable: false,
          });
        }
        const deleted = sessions.delete(input.sessionId);
        messagesBySession.delete(input.sessionId);
        compactionsBySession.delete(input.sessionId);
        contextStatusBySession.delete(input.sessionId);
        return Promise.resolve({ deleted });
      }

      case "save_provider_profile":
        return handleSaveProviderProfile(args.input as SaveProviderProfileInput | undefined);

      case "delete_provider_profile": {
        const input = args.input as DeleteProviderProfileInput | undefined;
        if (!input || !input.profileId.trim()) {
          return Promise.reject(invalidInput("profileId 不能为空"));
        }
        if (!status.profiles.some((p) => p.id === input.profileId)) {
          return Promise.reject(invalidInput(`连接配置 \`${input.profileId}\` 不存在`));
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
        return Promise.resolve(cloneStatus(status));
      }

      case "set_active_model": {
        const input = args.input as SetActiveModelInput | undefined;
        if (!input || !input.profileId.trim() || !input.model.trim()) {
          return Promise.reject(invalidInput("profileId 与 model 不能为空"));
        }
        const profile = status.profiles.find((p) => p.id === input.profileId);
        if (!profile) {
          return Promise.reject(invalidInput(`连接配置 \`${input.profileId}\` 不存在`));
        }
        const nextModel = input.model.trim();
        const available = [...profile.syncedModels, ...profile.customModels];
        if (!available.includes(nextModel)) {
          return Promise.reject(invalidInput(`模型 \`${input.model}\` 不在配置可用列表中`));
        }
        status = {
          ...status,
          activeProfileId: profile.id,
          activeModel: nextModel,
        };
        return Promise.resolve(cloneStatus(status));
      }

      case "set_model_favorite": {
        const input = args.input as SetModelFavoriteInput | undefined;
        if (!input || !input.profileId.trim() || !input.model.trim()) {
          return Promise.reject(invalidInput("profileId 与 model 不能为空"));
        }
        const profile = status.profiles.find((p) => p.id === input.profileId);
        if (!profile) {
          return Promise.reject(invalidInput(`连接配置 \`${input.profileId}\` 不存在`));
        }
        const model = input.model.trim();
        const available = [...profile.syncedModels, ...profile.customModels];
        if (!available.includes(model)) {
          return Promise.reject(invalidInput(`模型 \`${model}\` 不在配置可用列表中`));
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
        return Promise.resolve(cloneStatus(status));
      }

      case "set_reasoning_effort": {
        const input = args.input as SetReasoningEffortInput | undefined;
        if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
        if (input.effort !== null && !status.supportedReasoningEfforts.includes(input.effort)) {
          return Promise.reject(invalidInput(`全局思考强度不支持 \`${input.effort}\``));
        }
        status = { ...status, reasoningEffort: input.effort };
        return Promise.resolve(cloneStatus(status));
      }

      case "set_max_steps": {
        const input = args.input as SetMaxStepsInput | undefined;
        if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
        if (
          input.maxSteps !== null &&
          (!Number.isInteger(input.maxSteps) || input.maxSteps < 1 || input.maxSteps > 1000)
        ) {
          return Promise.reject(invalidInput("单轮最大步数须为 1 到 1000 之间的整数"));
        }
        status = { ...status, maxSteps: input.maxSteps };
        return Promise.resolve(cloneStatus(status));
      }

      case "set_compaction_settings": {
        const input = args.input as SetCompactionSettingsInput | undefined;
        if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
        if (
          typeof input.autoCompactEnabled !== "boolean" ||
          !Number.isInteger(input.autoCompactThresholdPercent) ||
          input.autoCompactThresholdPercent < 50 ||
          input.autoCompactThresholdPercent > 85
        ) {
          return Promise.reject(invalidInput("自动压缩阈值须在 50 到 85 之间"));
        }
        status = {
          ...status,
          autoCompactEnabled: input.autoCompactEnabled,
          autoCompactThresholdPercent: input.autoCompactThresholdPercent,
        };
        return Promise.resolve(cloneStatus(status));
      }

      case "compact_session": {
        const input = args.input as CompactSessionInput | undefined;
        if (!input || !input.sessionId.trim()) {
          return Promise.reject(invalidInput("sessionId 不能为空"));
        }
        if (input.focus !== undefined && input.focus !== null) {
          if (hasControlChar(input.focus) || Array.from(input.focus.trim()).length > 1000) {
            return Promise.reject(invalidInput("focus 参数非法"));
          }
        }
        if (isSessionRunning(input.sessionId)) {
          return Promise.reject({
            code: "RUN_ALREADY_ACTIVE",
            message: "会话正在生成中，无法压缩上下文",
            retryable: false,
          });
        }
        const found = sessions.get(input.sessionId);
        if (!found) {
          return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
        }
        const ctxStatus = contextStatusBySession.get(found.id);
        const detail: SessionDetailDto = {
          session: { ...found, isActive: false },
          messages: [...(messagesBySession.get(found.id) ?? [])],
          isActive: false,
          compactions: [...(compactionsBySession.get(found.id) ?? [])],
          ...(ctxStatus ? { contextStatus: { ...ctxStatus } } : {}),
        };
        const result: CompactSessionResultDto = {
          status: "skipped",
          detail,
        };
        return Promise.resolve(result);
      }

      case "sync_provider_models":
        return handleSyncProviderModels(args.input as SyncProviderModelsInput | undefined);

      case "refresh_provider_models":
        return handleRefreshProviderModels(args.input as RefreshProviderModelsInput | undefined);

      case "test_provider_model":
        return handleTestProviderModel(args.input as TestProviderModelInput | undefined);

      case "set_session_workspace": {
        const input = args.input as SetSessionWorkspaceInput | undefined;
        if (!input || !input.sessionId.trim()) {
          return Promise.reject(invalidInput("sessionId 不能为空"));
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
          return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
        }
        let nextWorkspace: string | undefined;
        if (input.workspaceRoot !== null && input.workspaceRoot !== undefined) {
          const wsErr = validateWorkspacePath(input.workspaceRoot, invalidWorkspaces);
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
          return Promise.reject(invalidInput("审批决议参数不完整"));
        }
        const planned = resolveApprovalOutcomes.shift();
        if (planned?.error) return Promise.reject(planned.error);
        if (streamMode === "manual") {
          return Promise.resolve({ resolved: planned?.resolved ?? true });
        }
        const run = runs.get(input.runId);
        const activeMatch =
          run !== undefined && run.sessionId === input.sessionId && !run.finished;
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

      case "send_message":
        return handleSendMessage(args);

      case "cancel_run": {
        const input = args.input as CancelRunInput | undefined;
        if (streamMode === "manual") {
          return Promise.resolve({ accepted: true });
        }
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
          return Promise.reject(invalidInput("sessionId 与 messageId 不能为空"));
        }
        if (isSessionRunning(input.sessionId)) {
          return Promise.reject({
            code: "RUN_ALREADY_ACTIVE",
            message: "会话正在生成中，无法预览回退",
            retryable: false,
          });
        }
        if (!sessions.has(input.sessionId)) {
          return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
        }
        const list = messagesBySession.get(input.sessionId) ?? [];
        const targetIdx = list.findIndex((m) => m.id === input.messageId);
        const target = targetIdx >= 0 ? list[targetIdx] : undefined;
        if (!target || target.role !== "user") {
          return Promise.reject(invalidInput("目标消息不存在或不是用户消息"));
        }
        const removedUserTurns = list
          .slice(targetIdx)
          .filter((m) => m.role === "user").length;
        const preview: RewindPreviewDto = {
          sessionId: input.sessionId,
          messageId: input.messageId,
          targetContent: target.content,
          removedUserTurns,
          subsequentUserTurns: Math.max(0, removedUserTurns - 1),
          affectedFiles: [],
          hasTerminalExec: false,
          ...resolveRewindPreviewOverride(input.messageId),
        };
        const intercepted = hooks?.interceptPreviewRewind?.(preview);
        return intercepted ?? Promise.resolve(preview);
      }

      case "rewind_session": {
        const input = args.input as RewindSessionInput | undefined;
        if (!input || !input.sessionId.trim() || !input.messageId.trim()) {
          return Promise.reject(invalidInput("sessionId 与 messageId 不能为空"));
        }
        if (isSessionRunning(input.sessionId)) {
          return Promise.reject({
            code: "RUN_ALREADY_ACTIVE",
            message: "会话正在生成中，无法执行回退",
            retryable: false,
          });
        }
        if (config.rewindError) return Promise.reject(config.rewindError);
        const session = sessions.get(input.sessionId);
        if (!session) {
          return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
        }
        const list = messagesBySession.get(input.sessionId) ?? [];
        const targetIdx = list.findIndex((m) => m.id === input.messageId);
        const target = targetIdx >= 0 ? list[targetIdx] : undefined;
        if (!target || target.role !== "user") {
          return Promise.reject(invalidInput("目标消息不存在或不是用户消息"));
        }
        const remaining = list.slice(0, targetIdx);
        messagesBySession.set(input.sessionId, remaining);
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
        const override = resolveRewindPreviewOverride(input.messageId);
        const files = override?.affectedFiles ?? [];
        const result: RewindSessionResultDto = {
          detail: {
            session: updatedSession,
            messages: normalizeAssistantStatusOnDetail
              ? remaining.map((m) => ({
                  ...m,
                  ...(m.role === "assistant" && !m.status
                    ? { status: "completed" as const }
                    : {}),
                }))
              : [...remaining],
            isActive: false,
            compactions: [],
          },
          restoredPrompt: target.content,
          restoredFileCount: files.filter((f) => f.action === "restore").length,
          deletedFileCount: files.filter((f) => f.action === "delete").length,
          skippedUnrestorableCount: files.filter((f) => f.action === "unrestorable").length,
        };
        return Promise.resolve(result);
      }

      case "terminal_watch_status": {
        const { id } = parseChannelToken(args.onStatus);
        terminalStatusChannelIds.add(id);
        return Promise.resolve([...terminals.values()].map(cloneTerminal));
      }

      case "terminal_list_sessions": {
        return Promise.resolve([...terminals.values()].map(cloneTerminal));
      }

      case "terminal_create": {
        if (config.terminalCreateError) {
          return Promise.reject(config.terminalCreateError);
        }
        const input = (args.input as TerminalCreateInput | undefined) ?? {};
        if (input.cwd && input.cwd.includes("\0")) {
          return Promise.reject(invalidInput("终端工作目录包含非法字符"));
        }
        const terminalId = `term-${++terminalCounter}`;
        const defaultCwd =
          status.platform === "windows" ? "C:\\Users\\demo\\zach-agent" : "/Users/demo/zach-agent";
        const cwd = input.cwd?.trim() || defaultCwd;
        const session: TerminalSessionDto = {
          terminalId,
          shellKind: defaultTerminalShellKind(),
          cwd,
          cwdTrust: "verified",
          cols: input.cols ?? 80,
          rows: input.rows ?? 24,
          commandState: { kind: "idle" },
          alternateScreen: false,
          awaitingInput: false,
        };
        terminals.set(terminalId, session);
        terminalSeqs.set(terminalId, 1);
        terminalReplays.set(terminalId, buildZshPrompt(cwd));
        terminalLineBuffers.set(terminalId, "");
        broadcastTerminalRegistry({ kind: "created", session });
        return Promise.resolve(cloneTerminal(session));
      }

      case "terminal_attach": {
        const input = args.input as TerminalAttachInput | undefined;
        if (!input?.terminalId || !terminals.has(input.terminalId)) {
          return Promise.reject(invalidInput(`终端 \`${input?.terminalId ?? ""}\` 不存在`));
        }
        const { id } = parseChannelToken(args.onData);
        const set = terminalAttachChannelIds.get(input.terminalId) ?? new Set<number>();
        set.add(id);
        terminalAttachChannelIds.set(input.terminalId, set);
        const term = terminals.get(input.terminalId);
        const snapshot: TerminalSnapshotDto = {
          terminalId: input.terminalId,
          seq: terminalSeqs.get(input.terminalId) ?? 1,
          cols: term?.cols ?? 80,
          rows: term?.rows ?? 24,
          replayAnsi: terminalReplays.get(input.terminalId) ?? "",
        };
        return Promise.resolve(snapshot);
      }

      case "terminal_write_input": {
        const input = args.input as TerminalWriteInput | undefined;
        if (!input?.terminalId || !terminals.has(input.terminalId)) {
          return Promise.reject(invalidInput(`终端 \`${input?.terminalId ?? ""}\` 不存在`));
        }
        if (input.data.length > 16384) {
          return Promise.reject(invalidInput("单次终端输入超过上限 16384 字节"));
        }
        const term = terminals.get(input.terminalId);
        if (!term) return Promise.resolve(undefined);
        if (input.data === "\x03") {
          terminalLineBuffers.set(input.terminalId, "");
          emitTerminalDataInternal(input.terminalId, `^C\r\n${buildZshPrompt(term.cwd)}`);
          return Promise.resolve(undefined);
        }
        let line = terminalLineBuffers.get(input.terminalId) ?? "";
        let echo = "";
        for (const ch of input.data) {
          if (ch === "\r" || ch === "\n") {
            const cmd = line.trim();
            line = "";
            echo += "\r\n";
            if (cmd.startsWith("echo ")) {
              echo += `${cmd.slice(5)}\r\n`;
            } else if (cmd === "pwd") {
              echo += `${term.cwd}\r\n`;
            } else if (cmd.length > 0) {
              echo += `\x1b[32m✓\x1b[0m ${cmd}\r\n`;
            }
            echo += buildZshPrompt(term.cwd);
          } else if (ch === "\x7f" || ch === "\b") {
            if (line.length > 0) {
              line = line.slice(0, -1);
              echo += "\b \b";
            }
          } else if (ch === "\x1b") {
            // ESC 按键本身不回显可见文本
          } else {
            line += ch;
            echo += ch;
          }
        }
        terminalLineBuffers.set(input.terminalId, line);
        if (echo.length > 0) {
          emitTerminalDataInternal(input.terminalId, echo);
        }
        return Promise.resolve(undefined);
      }

      case "terminal_resize": {
        const input = args.input as TerminalResizeInput | undefined;
        if (!input?.terminalId || !terminals.has(input.terminalId)) {
          return Promise.reject(invalidInput(`终端 \`${input?.terminalId ?? ""}\` 不存在`));
        }
        const term = terminals.get(input.terminalId);
        if (term) {
          terminals.set(input.terminalId, { ...term, cols: input.cols, rows: input.rows });
        }
        return Promise.resolve(undefined);
      }

      case "terminal_close": {
        const input = args.input as TerminalCloseInput | undefined;
        if (!input?.terminalId || !terminals.has(input.terminalId)) {
          return Promise.reject(invalidInput(`终端 \`${input?.terminalId ?? ""}\` 不存在`));
        }
        terminals.delete(input.terminalId);
        terminalReplays.delete(input.terminalId);
        terminalSeqs.delete(input.terminalId);
        terminalLineBuffers.delete(input.terminalId);
        terminalAttachChannelIds.delete(input.terminalId);
        broadcastTerminalRegistry({ kind: "closed", terminalId: input.terminalId });
        return Promise.resolve(undefined);
      }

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
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };
  }

  return {
    invoke,
    transformCallback,
    unregisterCallback,
    createInternals,
    emit(runId, envelope) {
      const run = runs.get(runId);
      if (!run) {
        if (streamMode === "manual") {
          throw new Error(`未找到 runId=${runId} 对应的 Channel`);
        }
        return;
      }
      sendEnvelope(run, envelope);
    },
    finish(runId, outcome, error) {
      const run = runs.get(runId);
      if (!run) return;
      concludeRun(run, outcome, error);
    },
    emitTerminalData: emitTerminalDataInternal,
    emitTerminalExited: emitTerminalExitedInternal,
    emitTerminalRegistryEvent(event) {
      if (event.kind === "created" || event.kind === "updated") {
        const cloned = cloneTerminal(event.session);
        terminals.set(cloned.terminalId, cloned);
        if (!terminalReplays.has(cloned.terminalId)) {
          terminalReplays.set(cloned.terminalId, buildZshPrompt(cloned.cwd));
          terminalSeqs.set(cloned.terminalId, 1);
          terminalLineBuffers.set(cloned.terminalId, "");
        }
      } else if (event.kind === "closed") {
        terminals.delete(event.terminalId);
        terminalReplays.delete(event.terminalId);
        terminalSeqs.delete(event.terminalId);
        terminalLineBuffers.delete(event.terminalId);
        terminalAttachChannelIds.delete(event.terminalId);
      } else if (event.kind === "exited") {
        emitTerminalExitedInternal(event.terminalId, event.exitCode);
        return;
      }
      broadcastTerminalRegistry(event);
    },
    getStatus: () => cloneStatus(status),
    setStatus(next) {
      status = next;
    },
    applyRefreshedModels,
    calls,
    detailedCalls,
    channels,
    sessions,
    messagesBySession,
    dialogPaths,
    resolveApprovalOutcomes,
  };
}
