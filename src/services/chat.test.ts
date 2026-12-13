import { afterEach, describe, expect, it, vi } from "vitest";

import type { ChatStreamEnvelope, StartRunAck } from "@/types/ipc-chat";

import {
  compactSession,
  pickWorkspaceDirectory,
  sendMessage,
  setSessionWorkspace,
} from "./chat";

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
    emitChannel(channelToken: string, envelope: ChatStreamEnvelope) {
      const match = /^__CHANNEL__:(\d+)$/.exec(channelToken);
      if (!match?.[1]) throw new Error(`无效 Channel 标记: ${channelToken}`);
      const id = Number(match[1]);
      const index = nextIndices.get(id) ?? 0;
      nextIndices.set(id, index + 1);
      callbacks.get(id)?.({ index, message: envelope });
    },
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

describe("chat IPC 流式 Channel 与预览守卫", () => {
  it("sendMessage 按单调 seq 去重、缓冲早到事件并在 onAck 后回放，隔离过期 runId 并在 run_finished 后置空监听", async () => {
    const mock = installTauriChannelMock();
    let channelObj: { toJSON: () => string; onmessage: (msg: ChatStreamEnvelope) => void } | null = null;
    const order: string[] = [];

    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      channelObj = args.onEvent as { toJSON: () => string; onmessage: (msg: ChatStreamEnvelope) => void };
      const token = channelObj.toJSON();
      // 早到缓冲期：过期 runId 的高 seq 不得污染当前 runId 水位线，同 runId 重复 seq=0 仅保留首条。
      mock.emitChannel(token, {
        sessionId: "s-seq",
        runId: "r-stale",
        seq: 99,
        type: "text_delta",
        stepIndex: 0,
        blockIndex: 0,
        delta: "过期运行高序号",
      });
      mock.emitChannel(token, {
        sessionId: "s-seq",
        runId: "r-seq",
        seq: 0,
        type: "text_delta",
        stepIndex: 0,
        blockIndex: 0,
        delta: "A",
      });
      mock.emitChannel(token, {
        sessionId: "s-seq",
        runId: "r-seq",
        seq: 0,
        type: "text_delta",
        stepIndex: 0,
        blockIndex: 0,
        delta: "A-dup",
      });
      return Promise.resolve<StartRunAck>({
        sessionId: "s-seq",
        runId: "r-seq",
        approvalMode: "auto_edit",
      });
    });

    await sendMessage(
      { sessionId: "s-seq", content: "seq 去重测试" },
      {
        onAck: (ack) => order.push(`ack:${ack.runId}`),
        onEvent: (env) => order.push(`${env.seq}:${env.type}:${env.type === "text_delta" ? env.delta : ""}`),
      },
    );

    const ch = channelObj as unknown as { toJSON: () => string; onmessage: () => void };
    const token = ch.toJSON();
    mock.emitChannel(token, { sessionId: "s-seq", runId: "r-seq", seq: 2, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "B" });
    mock.emitChannel(token, { sessionId: "s-seq", runId: "r-seq", seq: 1, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "out-of-order" });
    mock.emitChannel(token, { sessionId: "s-seq", runId: "r-seq", seq: 2, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "B-dup" });
    mock.emitChannel(token, { sessionId: "s-seq", runId: "r-stale", seq: 3, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "stale-run" });
    mock.emitChannel(token, {
      sessionId: "s-seq",
      runId: "r-seq",
      seq: 3,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 1, outputTokens: 2 },
      finishedAtMs: 1_733_100_050_000,
    });
    mock.emitChannel(token, { sessionId: "s-seq", runId: "r-seq", seq: 4, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "after-end" });

    expect(order).toEqual(["ack:r-seq", "0:text_delta:A", "2:text_delta:B", "3:run_finished:"]);
    expect(ch.onmessage.toString()).toMatch(/^\(\)\s*=>\s*\{\s*\}$/);
  });

  it("sendMessage 在预中止、invoke 未决期中止与 invoke 失败时清理监听且不误触发回调", async () => {
    const preAborted = new AbortController();
    preAborted.abort();
    await expect(sendMessage({ content: "取消" }, { onEvent: vi.fn(), signal: preAborted.signal })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
      message: "请求在发送前已取消",
    });

    const mock = installTauriChannelMock();
    let failedCh: { onmessage: () => void } | null = null;
    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      failedCh = args.onEvent as { onmessage: () => void };
      return Promise.reject({ code: "MISSING_API_KEY", message: "未配置密钥", retryable: false });
    });
    await expect(sendMessage({ content: "你好" }, { onEvent: vi.fn() })).rejects.toEqual({
      code: "MISSING_API_KEY",
      message: "未配置密钥",
      retryable: false,
    });
    expect((failedCh as unknown as { onmessage: () => void }).onmessage.toString()).toMatch(/^\(\)\s*=>\s*\{\s*\}$/);

    // invoke 尚未返回期间中止：清理 Channel 并跳过 onAck/onEvent，仍返回 ack 供上层取消孤儿运行。
    let resolveInvoke: (ack: StartRunAck) => void = () => undefined;
    let pendingCh: { toJSON: () => string; onmessage: () => void } | null = null;
    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      pendingCh = args.onEvent as { toJSON: () => string; onmessage: () => void };
      return new Promise<StartRunAck>((resolve) => {
        resolveInvoke = resolve;
      });
    });

    const controller = new AbortController();
    const onAck = vi.fn();
    const onEvent = vi.fn();
    const pending = sendMessage({ sessionId: null, content: "未决" }, { onAck, onEvent, signal: controller.signal });

    const ch = pendingCh as unknown as { toJSON: () => string; onmessage: () => void };
    mock.emitChannel(ch.toJSON(), { sessionId: "s-p", runId: "r-p", seq: 0, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "early" });
    controller.abort();
    expect(ch.onmessage.toString()).toMatch(/^\(\)\s*=>\s*\{\s*\}$/);

    resolveInvoke({ sessionId: "s-p", runId: "r-p", approvalMode: "auto_edit" });
    await expect(pending).resolves.toEqual({ sessionId: "s-p", runId: "r-p", approvalMode: "auto_edit" });
    expect(onAck).not.toHaveBeenCalled();
    expect(onEvent).not.toHaveBeenCalled();
  });

  it("浏览器预览态（无 isTauri）下工作区选择返回 null、写命令结构化拒绝且零 IPC 调用", async () => {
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

    await expect(pickWorkspaceDirectory()).resolves.toBeNull();
    await expect(setSessionWorkspace({ sessionId: "s1", workspaceRoot: "/repo" })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(compactSession({ sessionId: "s1" })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    expect(spy).not.toHaveBeenCalled();
  });
});
