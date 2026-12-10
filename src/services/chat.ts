import { Channel, invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";

import type {
  CancelRunAck,
  CancelRunInput,
  ChatStreamEnvelope,
  CompactSessionInput,
  CompactSessionResultDto,
  DeleteSessionAck,
  RenameSessionInput,
  ResolveApprovalAck,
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
import type { IpcError, IpcErrorCode } from "@/types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type { SetTerminalShellInput, TerminalShellsDto } from "@/types/ipc-terminal";
import type {
  DeleteProviderProfileInput,
  RefreshProviderModelsInput,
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
} from "@/types/ipc-provider";

import { isTauriDesktop } from "./window";

const IPC_ERROR_CODES: ReadonlySet<IpcErrorCode> = new Set([
  "INVALID_INPUT",
  "INVALID_WORKSPACE",
  "MISSING_API_KEY",
  "CREDENTIAL_ERROR",
  "RUN_ALREADY_ACTIVE",
  "PROVIDER_ERROR",
  "STORAGE_ERROR",
  "INTERNAL_ERROR",
]);

function previewRuntimeUnavailableError(feature: string): IpcError {
  return {
    code: "INTERNAL_ERROR",
    message: `当前为浏览器预览模式，${feature}仅在桌面应用中可用`,
    retryable: false,
  };
}

export function isIpcError(value: unknown): value is IpcError {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.code === "string" &&
    IPC_ERROR_CODES.has(candidate.code as IpcErrorCode) &&
    typeof candidate.message === "string" &&
    typeof candidate.retryable === "boolean"
  );
}

export function normalizeIpcError(error: unknown): IpcError {
  if (isIpcError(error)) return error;
  if (error instanceof Error) {
    return {
      code: "INTERNAL_ERROR",
      message: error.message || "未知错误",
      retryable: false,
    };
  }
  if (typeof error === "string" && error.length > 0) {
    return {
      code: "INTERNAL_ERROR",
      message: error,
      retryable: false,
    };
  }
  return {
    code: "INTERNAL_ERROR",
    message: "发生未知错误",
    retryable: false,
  };
}

export async function getRuntimeStatus(): Promise<RuntimeStatusDto> {
  try {
    return await invoke<RuntimeStatusDto>("get_runtime_status");
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function saveProviderProfile(
  input: SaveProviderProfileInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("保存连接配置与钥匙串密钥");
  }
  try {
    return await invoke<RuntimeStatusDto>("save_provider_profile", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function deleteProviderProfile(
  input: DeleteProviderProfileInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("删除连接配置");
  }
  try {
    return await invoke<RuntimeStatusDto>("delete_provider_profile", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setActiveModel(input: SetActiveModelInput): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("切换激活模型");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_active_model", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setReasoningEffort(
  input: SetReasoningEffortInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置全局思考强度");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_reasoning_effort", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setModelFavorite(input: SetModelFavoriteInput): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("收藏或取消收藏模型");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_model_favorite", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setMaxSteps(input: SetMaxStepsInput): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置单轮最大步数");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_max_steps", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setCompactionSettings(
  input: SetCompactionSettingsInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置上下文自动压缩参数");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_compaction_settings", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function getTerminalShells(): Promise<TerminalShellsDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("读取受控终端 shell 配置");
  }
  try {
    return await invoke<TerminalShellsDto>("get_terminal_shells");
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setTerminalShell(input: SetTerminalShellInput): Promise<TerminalShellsDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置受控终端 shell");
  }
  try {
    return await invoke<TerminalShellsDto>("set_terminal_shell", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function syncProviderModels(
  input: SyncProviderModelsInput,
): Promise<SyncProviderModelsResult> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("同步远端模型列表");
  }
  try {
    return await invoke<SyncProviderModelsResult>("sync_provider_models", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function refreshProviderModels(
  input: RefreshProviderModelsInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("刷新远端模型列表");
  }
  try {
    return await invoke<RuntimeStatusDto>("refresh_provider_models", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function testProviderModel(
  input: TestProviderModelInput,
): Promise<TestProviderModelResult> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("测试模型连通性");
  }
  try {
    return await invoke<TestProviderModelResult>("test_provider_model", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function getSecurityPolicy(): Promise<SecurityPolicyDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("读取持久化安全策略");
  }
  try {
    return await invoke<SecurityPolicyDto>("get_security_policy");
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function saveSecurityPolicy(
  input: SaveSecurityPolicyInput,
): Promise<SecurityPolicyDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("保存安全策略配置");
  }
  try {
    return await invoke<SecurityPolicyDto>("save_security_policy", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export interface SendMessageStreamOptions {
  // 在首个流事件派发前同步回调，供调用方抢先绑定 activeSessionId 与 activeRunId。
  onAck?: (ack: StartRunAck) => void;
  onEvent: (envelope: ChatStreamEnvelope) => void;
  // 切换新会话时由调用方触发中止，立即摘除 Channel 监听并丢弃后续事件。
  signal?: AbortSignal;
}

export async function sendMessage(
  input: SendMessageInput,
  options: SendMessageStreamOptions,
): Promise<StartRunAck> {
  if (options.signal?.aborted) {
    throw normalizeIpcError("请求在发送前已取消");
  }

  const channel = new Channel<ChatStreamEnvelope>();
  let activeChannel: Channel<ChatStreamEnvelope> | null = channel;
  let boundRunId: string | null = null;
  let closed = false;
  const earlyBuffer: ChatStreamEnvelope[] = [];

  const handleAbort = () => {
    cleanup();
  };

  function cleanup(): void {
    if (closed) return;
    closed = true;
    options.signal?.removeEventListener("abort", handleAbort);
    if (activeChannel) {
      // Tauri 2 Rust 侧 Drop Channel 不会通知 JS 业务回调；显式置为空操作并丢弃引用以防残留引用与误触发。
      activeChannel.onmessage = () => {};
      activeChannel = null;
    }
    earlyBuffer.length = 0;
  }

  function dispatch(envelope: ChatStreamEnvelope): void {
    if (closed) return;
    if (boundRunId === null) {
      earlyBuffer.push(envelope);
      return;
    }
    if (envelope.runId !== boundRunId) return;
    options.onEvent(envelope);
    if (envelope.type === "run_finished") {
      cleanup();
    }
  }

  options.signal?.addEventListener("abort", handleAbort, { once: true });
  channel.onmessage = dispatch;

  try {
    const ack = await invoke<StartRunAck>("send_message", { input, onEvent: channel });
    if (closed) {
      return ack;
    }
    boundRunId = ack.runId;
    options.onAck?.(ack);
    const buffered = earlyBuffer.splice(0);
    for (const envelope of buffered) {
      dispatch(envelope);
    }
    return ack;
  } catch (error) {
    cleanup();
    throw normalizeIpcError(error);
  }
}

export async function cancelRun(input: CancelRunInput): Promise<CancelRunAck> {
  try {
    return await invoke<CancelRunAck>("cancel_run", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function listSessions(): Promise<SessionSummaryDto[]> {
  try {
    return await invoke<SessionSummaryDto[]>("list_sessions");
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function getSessionDetail(input: SessionIdInput): Promise<SessionDetailDto> {
  try {
    return await invoke<SessionDetailDto>("get_session_detail", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function renameSession(input: RenameSessionInput): Promise<SessionSummaryDto> {
  try {
    return await invoke<SessionSummaryDto>("rename_session", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function deleteSession(input: SessionIdInput): Promise<DeleteSessionAck> {
  try {
    return await invoke<DeleteSessionAck>("delete_session", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setSessionWorkspace(input: SetSessionWorkspaceInput): Promise<SessionSummaryDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("绑定本地工作区");
  }
  try {
    return await invoke<SessionSummaryDto>("set_session_workspace", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function resolveApproval(input: ResolveApprovalInput): Promise<ResolveApprovalAck> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("提交工具审批决策");
  }
  try {
    return await invoke<ResolveApprovalAck>("resolve_approval", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function previewRewind(input: RewindSessionInput): Promise<RewindPreviewDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("预览会话回退");
  }
  try {
    return await invoke<RewindPreviewDto>("preview_rewind", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function rewindSession(input: RewindSessionInput): Promise<RewindSessionResultDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("回退会话与文件");
  }
  try {
    return await invoke<RewindSessionResultDto>("rewind_session", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function compactSession(input: CompactSessionInput): Promise<CompactSessionResultDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("手动压缩会话上下文");
  }
  try {
    return await invoke<CompactSessionResultDto>("compact_session", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

// 浏览器预览下直接返回 null，绝不触发 tauri-plugin-dialog 插件调用（ADR-0012 第 3 节）。
export async function pickWorkspaceDirectory(): Promise<string | null> {
  if (!isTauriDesktop()) {
    return null;
  }
  try {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "选择会话工作区目录",
    });
    if (typeof selected === "string" && selected.length > 0) {
      return selected;
    }
    if (Array.isArray(selected) && typeof selected[0] === "string" && selected[0].length > 0) {
      return selected[0];
    }
    return null;
  } catch (error) {
    throw normalizeIpcError(error);
  }
}
