import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";

import type {
  CancelRunAck,
  CancelRunInput,
  ChatStreamEnvelope,
  CompactSessionInput,
  CompactSessionResultDto,
  CopyImageInput,
  DeleteSessionAck,
  PickedImageFilesDto,
  PickImageFilesInput,
  ReadImageFilesInput,
  RenameSessionInput,
  ResolveApprovalAck,
  ResolveApprovalInput,
  ResumeSessionInput,
  RewindPreviewDto,
  RewindSessionInput,
  RewindSessionResultDto,
  SaveImageAck,
  SaveImageInput,
  SendMessageInput,
  SessionDetailDto,
  SessionIdInput,
  SessionSummaryDto,
  SetSessionApprovalModeInput,
  SetSessionWorkspaceInput,
  SkipRetryWaitAck,
  SkipRetryWaitInput,
  StartRunAck,
} from "@/types/ipc-chat";

import { normalizeIpcError, previewRuntimeUnavailableError } from "./ipc-error";
import { isTauriDesktop } from "./window";

export { normalizeIpcError } from "./ipc-error";

export interface SendMessageStreamOptions {
  // 在首个流事件派发前同步回调，供调用方抢先绑定 activeSessionId 与 activeRunId。
  onAck?: (ack: StartRunAck) => void;
  onEvent: (envelope: ChatStreamEnvelope) => void;
  // 切换新会话时由调用方触发中止，立即摘除 Channel 监听并丢弃后续事件。
  signal?: AbortSignal;
}

async function startStreamedRun(
  invokeRun: (channel: Channel<ChatStreamEnvelope>) => Promise<StartRunAck>,
  options: SendMessageStreamOptions,
): Promise<StartRunAck> {
  if (options.signal?.aborted) {
    throw normalizeIpcError("请求在发送前已取消");
  }

  const channel = new Channel<ChatStreamEnvelope>();
  let activeChannel: Channel<ChatStreamEnvelope> | null = channel;
  let boundRunId: string | null = null;
  let lastDeliveredSeq: number | null = null;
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
    // 单调 seq 水位线去重与乱序防护（ADR-0010）：丢弃重复或倒退的过期事件，防止增量文本/工具输出重复拼接。
    if (lastDeliveredSeq !== null && envelope.seq <= lastDeliveredSeq) return;
    lastDeliveredSeq = envelope.seq;
    options.onEvent(envelope);
    if (envelope.type === "run_finished") {
      cleanup();
    }
  }

  options.signal?.addEventListener("abort", handleAbort, { once: true });
  channel.onmessage = dispatch;

  try {
    const ack = await invokeRun(channel);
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

export function sendMessage(
  input: SendMessageInput,
  options: SendMessageStreamOptions,
): Promise<StartRunAck> {
  return startStreamedRun(
    (onEvent) => invoke<StartRunAck>("send_message", { input, onEvent }),
    options,
  );
}

export function resumeSession(
  input: ResumeSessionInput,
  options: SendMessageStreamOptions,
): Promise<StartRunAck> {
  return startStreamedRun(
    (onEvent) => invoke<StartRunAck>("resume_session", { input, onEvent }),
    options,
  );
}

export async function skipRetryWait(input: SkipRetryWaitInput): Promise<SkipRetryWaitAck> {
  try {
    return await invoke<SkipRetryWaitAck>("skip_retry_wait", { input });
  } catch (error) {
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

export async function setSessionWorkspace(
  input: SetSessionWorkspaceInput,
): Promise<SessionSummaryDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("绑定本地工作区");
  }
  try {
    return await invoke<SessionSummaryDto>("set_session_workspace", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setSessionApprovalMode(
  input: SetSessionApprovalModeInput,
): Promise<SessionSummaryDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("切换会话审批模式");
  }
  try {
    return await invoke<SessionSummaryDto>("set_session_approval_mode", { input });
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

const ATTACHMENT_SHA256_RE = /^[0-9a-f]{64}$/;
const ATTACHMENT_EXT_BY_MIME: Readonly<Record<string, string>> = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/webp": "webp",
  "image/gif": "gif",
};

interface WindowWithTauriConvert extends Window {
  __TAURI_INTERNALS__?: {
    convertFileSrc?: unknown;
  };
}

/** 构造经安全校验的 Tauri attachment:// 原图地址；非桌面环境、缺桥接或非法元数据返回 null。 */
export function attachmentUrl(sha256: string, mediaType: string): string | null {
  if (!ATTACHMENT_SHA256_RE.test(sha256)) return null;
  const ext = ATTACHMENT_EXT_BY_MIME[mediaType.trim().toLowerCase()];
  if (!ext) return null;
  if (!isTauriDesktop() || typeof window === "undefined") return null;
  const internals = (window as WindowWithTauriConvert).__TAURI_INTERNALS__;
  if (typeof internals?.convertFileSrc !== "function") return null;
  return convertFileSrc(`${sha256}.${ext}`, "attachment");
}

export async function pickImageFiles(input: PickImageFilesInput = {}): Promise<PickedImageFilesDto> {
  if (!isTauriDesktop()) return { files: [], rejectedCount: 0 };
  try {
    return await invoke<PickedImageFilesDto>("pick_image_files", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function copyImage(input: CopyImageInput): Promise<void> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("复制图片到剪贴板");
  }
  try {
    await invoke("copy_image", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function saveImage(input: SaveImageInput): Promise<SaveImageAck> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("保存图片到本地磁盘");
  }
  try {
    return await invoke<SaveImageAck>("save_image", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

type ImageDropCallbackEvent =
  | { kind: "enter" }
  | { kind: "leave" }
  | ({ kind: "drop" } & PickedImageFilesDto);

export async function watchImageDrops(options: {
  onEvent: (event: ImageDropCallbackEvent) => void;
  signal?: AbortSignal;
}): Promise<void> {
  if (!isTauriDesktop() || options.signal?.aborted) return;

  let unlisten: (() => void) | null = null;
  let closed = false;
  const cleanup = () => {
    if (closed) return;
    closed = true;
    options.signal?.removeEventListener("abort", cleanup);
    const fn = unlisten;
    unlisten = null;
    if (fn) {
      void Promise.resolve(fn()).catch(() => undefined);
    }
  };
  options.signal?.addEventListener("abort", cleanup, { once: true });

  try {
    const registered = await getCurrentWebview().onDragDropEvent((event) => {
      if (closed) return;
      if (event.payload.type === "enter") {
        options.onEvent({ kind: "enter" });
      } else if (event.payload.type === "leave") {
        options.onEvent({ kind: "leave" });
      } else if (event.payload.type === "drop") {
        const paths = event.payload.paths;
        if (paths.length === 0) {
          options.onEvent({ kind: "drop", files: [], rejectedCount: 0 });
          return;
        }
        const input: ReadImageFilesInput = { paths };
        void invoke<PickedImageFilesDto>("read_image_files", { input })
          .then((picked) => {
            if (!closed) options.onEvent({ kind: "drop", ...picked });
          })
          .catch((error: unknown) => {
            if (!closed) {
              options.onEvent({
                kind: "drop",
                files: [],
                rejectedCount: paths.length,
                errors: [normalizeIpcError(error).message],
              });
            }
          });
      }
    });
    if (closed || options.signal?.aborted) {
      closed = true;
      options.signal?.removeEventListener("abort", cleanup);
      await Promise.resolve(registered()).catch(() => undefined);
      return;
    }
    unlisten = registered;
  } catch (error) {
    cleanup();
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
