import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  TerminalRegistryEvent,
  TerminalSessionDto,
  TerminalSnapshotDto,
  TerminalStreamEvent,
} from "@/types/ipc-terminal";

import {
  attachTerminal,
  closeTerminal,
  createTerminal,
  listTerminalSessions,
  resizeTerminal,
  watchTerminalStatus,
  writeTerminalInput,
} from "./terminal";

interface ChannelMessagePacket {
  index: number;
  message?: unknown;
  end?: true;
}

interface TauriTestWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    transformCallback: (cb?: (payload: ChannelMessagePacket) => void) => number;
    unregisterCallback: (id: number) => void;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
}

function installTauriChannelMock() {
  const callbacks = new Map<number, (payload: ChannelMessagePacket) => void>();
  const nextIndices = new Map<number, number>();
  let nextId = 200;

  const invoke = vi.fn();
  const win = window as TauriTestWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = {
    invoke,
    transformCallback(cb) {
      const id = nextId++;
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

  function parseChannelId(channelToken: string): number {
    const match = /^__CHANNEL__:(\d+)$/.exec(channelToken);
    if (!match?.[1]) throw new Error(`无效 Channel 标记: ${channelToken}`);
    return Number(match[1]);
  }

  return {
    invoke,
    emitChannel(channelToken: string, message: unknown) {
      const id = parseChannelId(channelToken);
      const cb = callbacks.get(id);
      const index = nextIndices.get(id) ?? 0;
      nextIndices.set(id, index + 1);
      cb?.({ index, message });
    },
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

const SAMPLE_SESSION: TerminalSessionDto = {
  terminalId: "term_1",
  role: "user",
  shellKind: "bash",
  cwd: "/repo",
  cwdTrust: "verified",
  cols: 100,
  rows: 30,
  commandState: { kind: "idle" },
  alternateScreen: false,
  awaitingInput: false,
};

describe("terminal IPC 服务（ADR-0026 第 3～4 节）", () => {
  it("浏览器预览态下 7 项命令一律结构化拒登且零 IPC 调用", async () => {
    const spy = vi.fn();
    (window as TauriTestWindow).__TAURI_INTERNALS__ = {
      invoke: spy,
      transformCallback: () => 1,
      unregisterCallback: () => undefined,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    await expect(createTerminal()).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(attachTerminal({ terminalId: "term_1" }, { onEvent: vi.fn() })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(watchTerminalStatus({ onEvent: vi.fn() })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(writeTerminalInput({ terminalId: "term_1", data: "hi" })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(resizeTerminal({ terminalId: "term_1", cols: 80, rows: 24 })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(closeTerminal({ terminalId: "term_1" })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(listTerminalSessions()).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    expect(spy).not.toHaveBeenCalled();
  });

  it("attachTerminal 缓存早到事件、在 onSnapshot 后严格过滤 event.seq > snapshot.seq 并在 exited 或 abort 时清理监听", async () => {
    const mock = installTauriChannelMock();
    const order: string[] = [];
    let channelRef: { toJSON: () => string; onmessage: (ev: TerminalStreamEvent) => void } | null = null;

    mock.invoke.mockImplementationOnce((cmd: string, args: Record<string, unknown>) => {
      expect(cmd).toBe("terminal_attach");
      expect(args.input).toEqual({ terminalId: "term_1" });
      channelRef = args.onData as {
        toJSON: () => string;
        onmessage: (ev: TerminalStreamEvent) => void;
      };
      const token = channelRef.toJSON();
      // 模拟后台流抢在 invoke 返回快照前发出旧序号与新序号事件。
      mock.emitChannel(token, { kind: "data", seq: 4, data: "stale-dup" });
      mock.emitChannel(token, { kind: "data", seq: 5, data: "first-live" });
      const snapshot: TerminalSnapshotDto = {
        terminalId: "term_1",
        seq: 4,
        cols: 100,
        rows: 30,
        replayAnsi: "replay",
      };
      return Promise.resolve(snapshot);
    });

    const snap = await attachTerminal(
      { terminalId: "term_1" },
      {
        onSnapshot: (s) => order.push(`snap:${s.seq}`),
        onEvent: (ev) => order.push(ev.kind === "data" ? `data:${ev.seq}:${ev.data}` : `exit:${ev.seq}:${ev.exitCode}`),
      },
    );
    expect(snap.seq).toBe(4);
    expect(order).toEqual(["snap:4", "data:5:first-live"]);

    const ch = channelRef as unknown as { toJSON: () => string; onmessage: () => void };
    // 重复/倒退 seq 必须被丢弃；exited 送达后置空 onmessage。
    mock.emitChannel(ch.toJSON(), { kind: "data", seq: 5, data: "dup" });
    mock.emitChannel(ch.toJSON(), { kind: "exited", seq: 6, exitCode: 0 });
    mock.emitChannel(ch.toJSON(), { kind: "data", seq: 7, data: "after-exit" });
    expect(order).toEqual(["snap:4", "data:5:first-live", "exit:6:0"]);
    expect(ch.onmessage.toString()).toMatch(/^\(\)\s*=>\s*\{\s*\}$/);

    // AbortSignal 中止立即摘除监听，后续推送不再触发回调。
    const controller = new AbortController();
    const abortedEvents: TerminalStreamEvent[] = [];
    let abortChannelRef: { toJSON: () => string; onmessage: () => void } | null = null;
    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      abortChannelRef = args.onData as { toJSON: () => string; onmessage: () => void };
      return Promise.resolve<TerminalSnapshotDto>({
        terminalId: "term_2",
        seq: 1,
        cols: 80,
        rows: 24,
        replayAnsi: "",
      });
    });
    await attachTerminal(
      { terminalId: "term_2" },
      { onEvent: (ev) => abortedEvents.push(ev), signal: controller.signal },
    );
    controller.abort();
    const ach = abortChannelRef as unknown as { toJSON: () => string; onmessage: () => void };
    mock.emitChannel(ach.toJSON(), { kind: "data", seq: 2, data: "ignored" });
    expect(abortedEvents).toEqual([]);
    expect(ach.onmessage.toString()).toMatch(/^\(\)\s*=>\s*\{\s*\}$/);
  });

  it("watchTerminalStatus 在 onSnapshot 后按序回放早到状态事件，并在 abort 或 invoke 失败时清理监听", async () => {
    const mock = installTauriChannelMock();
    const order: string[] = [];
    const controller = new AbortController();
    let statusChannel: { toJSON: () => string; onmessage: () => void } | null = null;

    mock.invoke.mockImplementationOnce((cmd: string, args: Record<string, unknown>) => {
      expect(cmd).toBe("terminal_watch_status");
      statusChannel = args.onStatus as { toJSON: () => string; onmessage: () => void };
      const early: TerminalRegistryEvent = { kind: "closed", terminalId: "term_old" };
      mock.emitChannel(statusChannel.toJSON(), early);
      return Promise.resolve([SAMPLE_SESSION]);
    });

    const initial = await watchTerminalStatus({
      onSnapshot: (list) => order.push(`init:${list.length}`),
      onEvent: (ev) => order.push(`ev:${ev.kind}`),
      signal: controller.signal,
    });
    expect(initial).toEqual([SAMPLE_SESSION]);
    expect(order).toEqual(["init:1", "ev:closed"]);

    const ch = statusChannel as unknown as { toJSON: () => string; onmessage: () => void };
    controller.abort();
    mock.emitChannel(ch.toJSON(), { kind: "exited", terminalId: "term_1", exitCode: 0 });
    expect(order).toEqual(["init:1", "ev:closed"]);
    expect(ch.onmessage.toString()).toMatch(/^\(\)\s*=>\s*\{\s*\}$/);

    // invoke 拒登时同样清理 channel 并规范化结构化错误。
    let failCh: { onmessage: () => void } | null = null;
    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      failCh = args.onStatus as { onmessage: () => void };
      return Promise.reject({
        code: "INVALID_INPUT",
        message: "订阅失败",
        retryable: false,
      });
    });
    await expect(watchTerminalStatus({ onEvent: vi.fn() })).rejects.toEqual({
      code: "INVALID_INPUT",
      message: "订阅失败",
      retryable: false,
    });
    expect((failCh as unknown as { onmessage: () => void }).onmessage.toString()).toMatch(
      /^\(\)\s*=>\s*\{\s*\}$/,
    );
  });

  it("create/write/resize/close/list 命令名、参数与错误规范化严格对齐", async () => {
    const mock = installTauriChannelMock();
    mock.invoke
      .mockResolvedValueOnce(SAMPLE_SESSION)
      .mockResolvedValueOnce(undefined)
      .mockResolvedValueOnce(undefined)
      .mockResolvedValueOnce(undefined)
      .mockResolvedValueOnce([SAMPLE_SESSION])
      .mockRejectedValueOnce({
        code: "INVALID_INPUT",
        message: "单次终端输入超过上限 16384 字节",
        retryable: false,
      });

    await expect(createTerminal({ cwd: "/repo", cols: 100, rows: 30 })).resolves.toEqual(SAMPLE_SESSION);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      1,
      "terminal_create",
      { input: { cwd: "/repo", cols: 100, rows: 30 } },
      undefined,
    );

    await expect(writeTerminalInput({ terminalId: "term_1", data: "echo ok\r" })).resolves.toBeUndefined();
    expect(mock.invoke).toHaveBeenNthCalledWith(
      2,
      "terminal_write_input",
      { input: { terminalId: "term_1", data: "echo ok\r" } },
      undefined,
    );

    await expect(resizeTerminal({ terminalId: "term_1", cols: 120, rows: 40 })).resolves.toBeUndefined();
    expect(mock.invoke).toHaveBeenNthCalledWith(
      3,
      "terminal_resize",
      { input: { terminalId: "term_1", cols: 120, rows: 40 } },
      undefined,
    );

    await expect(closeTerminal({ terminalId: "term_1" })).resolves.toBeUndefined();
    expect(mock.invoke).toHaveBeenNthCalledWith(
      4,
      "terminal_close",
      { input: { terminalId: "term_1" } },
      undefined,
    );

    await expect(listTerminalSessions({ sessionId: "sess-1" })).resolves.toEqual([SAMPLE_SESSION]);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      5,
      "terminal_list_sessions",
      { input: { sessionId: "sess-1" } },
      undefined,
    );

    await expect(writeTerminalInput({ terminalId: "term_1", data: "x" })).rejects.toEqual({
      code: "INVALID_INPUT",
      message: "单次终端输入超过上限 16384 字节",
      retryable: false,
    });
  });
});
