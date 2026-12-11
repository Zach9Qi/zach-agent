import { Channel, invoke } from "@tauri-apps/api/core";

import type { IpcError } from "@/types/ipc-common";
import type {
  TerminalAttachInput,
  TerminalCloseInput,
  TerminalCreateInput,
  TerminalListInput,
  TerminalRegistryEvent,
  TerminalResizeInput,
  TerminalSessionDto,
  TerminalSnapshotDto,
  TerminalStreamEvent,
  TerminalWriteInput,
} from "@/types/ipc-terminal";

import { normalizeIpcError } from "./chat";
import { isTauriDesktop } from "./window";

function previewTerminalUnavailableError(feature: string): IpcError {
  return {
    code: "INTERNAL_ERROR",
    message: `当前为浏览器预览模式，${feature}仅在桌面应用中可用`,
    retryable: false,
  };
}

export interface TerminalAttachOptions {
  /** 在首个增量事件派发前同步交付原子快照，供 xterm.js 先重放 replayAnsi 再接续增量。 */
  onSnapshot?: (snapshot: TerminalSnapshotDto) => void;
  onEvent: (event: TerminalStreamEvent) => void;
  signal?: AbortSignal;
}

export interface TerminalWatchStatusOptions {
  /** 在首个注册表变更事件派发前同步交付初始会话列表。 */
  onSnapshot?: (sessions: TerminalSessionDto[]) => void;
  onEvent: (event: TerminalRegistryEvent) => void;
  signal?: AbortSignal;
}

export async function createTerminal(input: TerminalCreateInput = {}): Promise<TerminalSessionDto> {
  if (!isTauriDesktop()) {
    throw previewTerminalUnavailableError("创建内置终端");
  }
  try {
    return await invoke<TerminalSessionDto>("terminal_create", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function attachTerminal(
  input: TerminalAttachInput,
  options: TerminalAttachOptions,
): Promise<TerminalSnapshotDto> {
  if (!isTauriDesktop()) {
    throw previewTerminalUnavailableError("订阅内置终端输出");
  }
  if (options.signal?.aborted) {
    throw normalizeIpcError("终端订阅在发起前已取消");
  }

  const channel = new Channel<TerminalStreamEvent>();
  let activeChannel: Channel<TerminalStreamEvent> | null = channel;
  let lastDeliveredSeq: number | null = null;
  let closed = false;
  const earlyBuffer: TerminalStreamEvent[] = [];

  const handleAbort = () => {
    cleanup();
  };

  function cleanup(): void {
    if (closed) return;
    closed = true;
    options.signal?.removeEventListener("abort", handleAbort);
    if (activeChannel) {
      activeChannel.onmessage = () => {};
      activeChannel = null;
    }
    earlyBuffer.length = 0;
  }

  function dispatch(event: TerminalStreamEvent): void {
    if (closed) return;
    if (lastDeliveredSeq === null) {
      earlyBuffer.push(event);
      return;
    }
    if (event.seq <= lastDeliveredSeq) return;
    lastDeliveredSeq = event.seq;
    options.onEvent(event);
    if (event.kind === "exited") {
      cleanup();
    }
  }

  options.signal?.addEventListener("abort", handleAbort, { once: true });
  channel.onmessage = dispatch;

  try {
    const snapshot = await invoke<TerminalSnapshotDto>("terminal_attach", {
      input,
      onData: channel,
    });
    if (closed) {
      return snapshot;
    }
    lastDeliveredSeq = snapshot.seq;
    options.onSnapshot?.(snapshot);
    const buffered = earlyBuffer.splice(0);
    for (const event of buffered) {
      dispatch(event);
    }
    return snapshot;
  } catch (error) {
    cleanup();
    throw normalizeIpcError(error);
  }
}

export async function watchTerminalStatus(
  options: TerminalWatchStatusOptions,
): Promise<TerminalSessionDto[]> {
  if (!isTauriDesktop()) {
    throw previewTerminalUnavailableError("监听终端状态");
  }
  if (options.signal?.aborted) {
    throw normalizeIpcError("终端状态监听在发起前已取消");
  }

  const channel = new Channel<TerminalRegistryEvent>();
  let activeChannel: Channel<TerminalRegistryEvent> | null = channel;
  let snapshotDelivered = false;
  let closed = false;
  const earlyBuffer: TerminalRegistryEvent[] = [];

  const handleAbort = () => {
    cleanup();
  };

  function cleanup(): void {
    if (closed) return;
    closed = true;
    options.signal?.removeEventListener("abort", handleAbort);
    if (activeChannel) {
      activeChannel.onmessage = () => {};
      activeChannel = null;
    }
    earlyBuffer.length = 0;
  }

  function dispatch(event: TerminalRegistryEvent): void {
    if (closed) return;
    if (!snapshotDelivered) {
      earlyBuffer.push(event);
      return;
    }
    options.onEvent(event);
  }

  options.signal?.addEventListener("abort", handleAbort, { once: true });
  channel.onmessage = dispatch;

  try {
    const initial = await invoke<TerminalSessionDto[]>("terminal_watch_status", {
      onStatus: channel,
    });
    if (closed) {
      return initial;
    }
    snapshotDelivered = true;
    options.onSnapshot?.(initial);
    const buffered = earlyBuffer.splice(0);
    for (const event of buffered) {
      dispatch(event);
    }
    return initial;
  } catch (error) {
    cleanup();
    throw normalizeIpcError(error);
  }
}

export async function writeTerminalInput(input: TerminalWriteInput): Promise<void> {
  if (!isTauriDesktop()) {
    throw previewTerminalUnavailableError("向内置终端写入输入");
  }
  try {
    await invoke("terminal_write_input", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function resizeTerminal(input: TerminalResizeInput): Promise<void> {
  if (!isTauriDesktop()) {
    throw previewTerminalUnavailableError("调整内置终端尺寸");
  }
  try {
    await invoke("terminal_resize", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function closeTerminal(input: TerminalCloseInput): Promise<void> {
  if (!isTauriDesktop()) {
    throw previewTerminalUnavailableError("关闭内置终端");
  }
  try {
    await invoke("terminal_close", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function listTerminalSessions(
  input: TerminalListInput = {},
): Promise<TerminalSessionDto[]> {
  if (!isTauriDesktop()) {
    throw previewTerminalUnavailableError("列举内置终端会话");
  }
  try {
    return await invoke<TerminalSessionDto[]>("terminal_list_sessions", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}
