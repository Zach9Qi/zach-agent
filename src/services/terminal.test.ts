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
  let nextId = 100;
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
  return {
    invoke,
    emitChannel<T>(channelToken: string, message: T): void {
      const match = /^__CHANNEL__:(\d+)$/.exec(channelToken);
      if (!match?.[1]) throw new Error(`无效 Channel 标记: ${channelToken}`);
      const id = Number(match[1]);
      const index = nextIndices.get(id) ?? 0;
      nextIndices.set(id, index + 1);
      callbacks.get(id)?.({ index, message });
    },
  };
}

interface MockChannelHandle<T> {
  toJSON: () => string;
  onmessage: (event: T) => void;
}

function makeSnapshot(seq: number): TerminalSnapshotDto {
  return { terminalId: "term-1", seq, cols: 80, rows: 24, replayAnsi: "init\r\n" };
}

function makeSession(terminalId = "term-1"): TerminalSessionDto {
  return {
    terminalId,
    shellKind: "bash",
    cwd: "/repo",
    cwdTrust: "verified",
    cols: 80,
    rows: 24,
    commandState: { kind: "idle" },
    alternateScreen: false,
    awaitingInput: false,
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

describe("terminal IPC Channel 状态机与预览守卫", () => {
  it("attachTerminal 按 onSnapshot -> earlyBuffer 顺序回放、按 seq 单调去重并在 exited 后停用监听", async () => {
    const mock = installTauriChannelMock();
    let channelObj: MockChannelHandle<TerminalStreamEvent> | null = null;
    const steps: string[] = [];

    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      channelObj = args.onData as MockChannelHandle<TerminalStreamEvent>;
      const token = channelObj.toJSON();
      // 快照 resolve 前先到三帧：<= snapshot.seq(5) 的历史重放须被丢弃，> 5 须在 onSnapshot 之后有序回放。
      mock.emitChannel<TerminalStreamEvent>(token, { kind: "data", seq: 4, data: "old-4" });
      mock.emitChannel<TerminalStreamEvent>(token, { kind: "data", seq: 5, data: "old-5" });
      mock.emitChannel<TerminalStreamEvent>(token, { kind: "data", seq: 6, data: "early-6" });
      return Promise.resolve(makeSnapshot(5));
    });

    await attachTerminal(
      { terminalId: "term-1" },
      {
        onSnapshot(snapshot) {
          steps.push(`snapshot:${snapshot.seq}`);
        },
        onEvent(event) {
          steps.push(event.kind === "data" ? `data:${event.seq}:${event.data}` : `exit:${event.seq}`);
        },
      },
    );

    if (!channelObj) throw new Error("expected channelObj");
    const token = (channelObj as MockChannelHandle<TerminalStreamEvent>).toJSON();
    // 附着后乱序/重复序号被丢弃，exited 后自动清理并屏蔽后续事件。
    mock.emitChannel<TerminalStreamEvent>(token, { kind: "data", seq: 6, data: "dup-6" });
    mock.emitChannel<TerminalStreamEvent>(token, { kind: "data", seq: 7, data: "live-7" });
    mock.emitChannel<TerminalStreamEvent>(token, { kind: "exited", seq: 8, exitCode: 0 });
    mock.emitChannel<TerminalStreamEvent>(token, { kind: "data", seq: 9, data: "after-exit" });

    expect(steps).toEqual(["snapshot:5", "data:6:early-6", "data:7:live-7", "exit:8"]);
  });

  it("attachTerminal 响应预取消、在途取消与 invoke 异常并完整清理监听", async () => {
    const mock = installTauriChannelMock();
    const preAborted = new AbortController();
    preAborted.abort();
    await expect(
      attachTerminal({ terminalId: "term-1" }, { onEvent: vi.fn(), signal: preAborted.signal }),
    ).rejects.toThrow("终端订阅在发起前已取消");
    expect(mock.invoke).not.toHaveBeenCalled();

    const controller = new AbortController();
    let resolveAttach!: (s: TerminalSnapshotDto) => void;
    let channelObj: MockChannelHandle<TerminalStreamEvent> | null = null;
    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      channelObj = args.onData as MockChannelHandle<TerminalStreamEvent>;
      mock.emitChannel<TerminalStreamEvent>(channelObj.toJSON(), { kind: "data", seq: 2, data: "early" });
      return new Promise<TerminalSnapshotDto>((res) => {
        resolveAttach = res;
      });
    });

    const onSnapshot = vi.fn();
    const onEvent = vi.fn();
    const pending = attachTerminal(
      { terminalId: "term-1" },
      { onSnapshot, onEvent, signal: controller.signal },
    );
    controller.abort();
    resolveAttach(makeSnapshot(1));
    await pending;

    expect(onSnapshot).not.toHaveBeenCalled();
    expect(onEvent).not.toHaveBeenCalled();

    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      const failedToken = (args.onData as MockChannelHandle<TerminalStreamEvent>).toJSON();
      mock.emitChannel<TerminalStreamEvent>(failedToken, { kind: "data", seq: 2, data: "dropped" });
      return Promise.reject(new Error("attach boom"));
    });
    await expect(attachTerminal({ terminalId: "term-1" }, { onEvent })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    expect(onEvent).not.toHaveBeenCalled();
  });

  it("watchTerminalStatus 等待 onSnapshot 后再回放早到注册表事件，并处理取消与异常清理", async () => {
    const mock = installTauriChannelMock();
    const steps: string[] = [];
    let channelObj: MockChannelHandle<TerminalRegistryEvent> | null = null;

    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      channelObj = args.onStatus as MockChannelHandle<TerminalRegistryEvent>;
      mock.emitChannel<TerminalRegistryEvent>(channelObj.toJSON(), {
        kind: "exited",
        terminalId: "term-1",
        exitCode: 0,
      });
      return Promise.resolve([makeSession("term-1")]);
    });

    await watchTerminalStatus({
      onSnapshot(list) {
        steps.push(`snapshot:${list.length}`);
      },
      onEvent(event) {
        steps.push(`event:${event.kind}:${event.kind === "exited" ? event.exitCode : ""}`);
      },
    });
    expect(steps).toEqual(["snapshot:1", "event:exited:0"]);

    const controller = new AbortController();
    const onSnapshot = vi.fn();
    const onEvent = vi.fn();
    let resolveWatch!: (list: TerminalSessionDto[]) => void;
    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      const token = (args.onStatus as MockChannelHandle<TerminalRegistryEvent>).toJSON();
      mock.emitChannel<TerminalRegistryEvent>(token, { kind: "closed", terminalId: "term-1" });
      return new Promise<TerminalSessionDto[]>((res) => {
        resolveWatch = res;
      });
    });

    const watching = watchTerminalStatus({ onSnapshot, onEvent, signal: controller.signal });
    controller.abort();
    resolveWatch([makeSession("term-1")]);
    await watching;
    expect(onSnapshot).not.toHaveBeenCalled();
    expect(onEvent).not.toHaveBeenCalled();
  });

  it("非桌面预览态下 7 项终端 IPC 均以预览不可用结构化错误拒绝且零 invoke", async () => {
    const invoke = vi.fn();
    const win = window as { __TAURI_INTERNALS__?: unknown; isTauri?: boolean };
    win.isTauri = false;
    win.__TAURI_INTERNALS__ = { invoke };

    const calls = [
      () => createTerminal(),
      () => attachTerminal({ terminalId: "term-1" }, { onEvent: vi.fn() }),
      () => watchTerminalStatus({ onEvent: vi.fn() }),
      () => writeTerminalInput({ terminalId: "term-1", data: "ls\n" }),
      () => resizeTerminal({ terminalId: "term-1", cols: 80, rows: 24 }),
      () => closeTerminal({ terminalId: "term-1" }),
      () => listTerminalSessions(),
    ];

    for (const run of calls) {
      await expect(run()).rejects.toMatchObject({
        code: "INTERNAL_ERROR",
        message: expect.stringContaining("浏览器预览模式"),
        retryable: false,
      });
    }
    expect(invoke).not.toHaveBeenCalled();
  });
});
