// Tauri 2 IPC 模拟内核的公开与内部类型定义（仅使用 import type，零运行时外部依赖）。

import type { AppInfo } from "../../types/ipc-app-info";
import type { ChatMessageDto, ChatStreamEnvelope, ChatStreamEvent, ContextStatusDto, PickedImageFilesDto, RewindPreviewDto, RunFinishedOutcome, SessionAttachmentDto, SessionCompactionDto, SessionDetailDto, SessionSummaryDto, StartRunAck } from "../../types/ipc-chat";
import type { IpcError, Platform, RememberOption } from "../../types/ipc-common";
import type { SecurityPolicyDto } from "../../types/ipc-policy";
import type { EffectivePromptPreviewDto, ListPresetsResultDto, PromptAssetsSnapshotDto } from "../../types/ipc-prompts";
import type { ProviderPresetDto, RuntimeStatusDto } from "../../types/ipc-provider";
import type { TerminalRegistryEvent, TerminalSessionDto, TerminalShellsDto } from "../../types/ipc-terminal";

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

export interface TauriEventPluginInternals {
  unregisterListener: (event: string, eventId: number) => void;
}

export interface TauriInternalsBridge {
  invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  transformCallback: (cb?: (payload: ChannelPacket) => void) => number;
  unregisterCallback: (id: number) => void;
  convertFileSrc: (filePath: string, protocol?: string) => string;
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
  presets?: ListPresetsResultDto;
  promptAssets?: Partial<PromptAssetsSnapshotDto>;
  effectivePromptPreview?: EffectivePromptPreviewDto;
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
  pickedImagesQueue?: PickedImageFilesDto[];
  readImageFilesQueue?: PickedImageFilesDto[];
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
  createEventPluginInternals: () => TauriEventPluginInternals;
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

export interface ActiveMockRun {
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

/** 跨领域处理器共享的模拟内核状态与运行期工具。 */
export interface MockRuntimeContext {
  readonly config: TauriMockCoreConfig;
  readonly streamMode: "auto" | "manual";
  readonly normalizeAssistantStatusOnDetail: boolean;
  readonly defaultTestModelLatencyMs: number;
  readonly hooks: TauriMockHooks | undefined;
  readonly scheduleTimer: (fn: () => void, ms: number) => number;
  readonly clearTimer: (id: number) => void;
  readonly pushPacket: (channelId: number, packet: Omit<ChannelPacket, "index">) => void;
  status: RuntimeStatusDto;
  policy: SecurityPolicyDto;
  presets: ListPresetsResultDto;
  promptAssets: PromptAssetsSnapshotDto;
  terminalShells: TerminalShellsDto;
  readonly sessions: Map<string, SessionSummaryDto>;
  readonly messagesBySession: Map<string, ChatMessageDto[]>;
  readonly compactionsBySession: Map<string, SessionCompactionDto[]>;
  readonly contextStatusBySession: Map<string, ContextStatusDto>;
  readonly pickedImagesQueue: PickedImageFilesDto[];
  readonly readImageFilesQueue: PickedImageFilesDto[];
  readonly stagedBlobs: Map<string, SessionAttachmentDto>;
  attachmentCounter: number;
  readonly sendPlans: MockSendPlan[];
  readonly refreshModelsQueue: MockRefreshModelsOutcome[];
  readonly testModelQueue: MockTestModelOutcome[];
  readonly resolveApprovalOutcomes: MockResolveApprovalOutcome[];
  readonly channels: Map<string, string>;
  readonly runs: Map<string, ActiveMockRun>;
  readonly pendingApprovalSteps: Map<string, number>;
  readonly pendingApprovalOptions: Map<string, RememberOption[]>;
  runCounter: number;
  sessionCounter: number;
  messageCounter: number;
}
