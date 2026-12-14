import { afterEach, describe, expect, it, vi } from "vitest";

import type { ChatStreamEnvelope, StartRunAck } from "@/types/ipc-chat";

import {
  attachmentUrl,
  compactSession,
  copyImage,
  pickWorkspaceDirectory,
  saveImage,
  sendMessage,
  setSessionWorkspace,
  watchImageDrops,
} from "./chat";

interface ChannelMessagePacket {
  index: number;
  message?: unknown;
  end?: true;
}

type TauriTestWindow = Omit<Window, "__TAURI_EVENT_PLUGIN_INTERNALS__"> & {
  isTauri?: boolean;
  __TAURI_EVENT_PLUGIN_INTERNALS__?: {
    unregisterListener: (event: string, eventId: number) => void;
  };
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    transformCallback: (cb?: (payload: ChannelMessagePacket) => void) => number;
    unregisterCallback: (id: number) => void;
    convertFileSrc?: (filePath: string, protocol?: string) => string;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
};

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
  delete win.__TAURI_EVENT_PLUGIN_INTERNALS__;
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
    await expect(
      copyImage({ source: { kind: "blob_ref", sha256: "a".repeat(64) } }),
    ).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(
      saveImage({ source: { kind: "blob_ref", sha256: "a".repeat(64) }, suggestedName: "x.png" }),
    ).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    expect(spy).not.toHaveBeenCalled();
  });

  it("watchImageDrops 通过原生 drag 事件与 read_image_files 转发拖放、处理 IPC 错误并在 abort 时反注册", async () => {
    const callbacks = new Map<number, (payload: unknown) => void>();
    const listeners = new Map<string, Map<number, number>>();
    const unregistered: Array<[string, number]> = [];
    let nextCbId = 1;
    let nextEvId = 1;

    const invoke = vi.fn(async (cmd: string, args: Record<string, unknown> = {}) => {
      if (cmd === "plugin:event|listen") {
        const ev = String(args.event);
        const evId = nextEvId++;
        let bucket = listeners.get(ev);
        if (!bucket) {
          bucket = new Map();
          listeners.set(ev, bucket);
        }
        bucket.set(evId, Number(args.handler));
        return evId;
      }
      if (cmd === "plugin:event|unlisten") {
        listeners.get(String(args.event))?.delete(Number(args.eventId));
        return undefined;
      }
      if (cmd === "read_image_files") {
        const paths = (args.input as { paths: string[] }).paths;
        if (paths[0] === "C:\\bad.png") throw { code: "INVALID_INPUT", message: "路径非法", retryable: false };
        return {
          files: [{ sha256: "a".repeat(64), mediaType: "image/png", width: 10, height: 10, byteSize: 42 }],
          rejectedCount: 0,
        };
      }
      return undefined;
    });

    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      transformCallback(cb) {
        const id = nextCbId++;
        if (cb) callbacks.set(id, cb as (payload: unknown) => void);
        return id;
      },
      unregisterCallback(id) { callbacks.delete(id); },
      metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    };
    win.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener(ev, evId) {
        unregistered.push([ev, evId]);
        listeners.get(ev)?.delete(evId);
      },
    };

    const emitDrag = (ev: string, payload: unknown) => {
      for (const [evId, cbId] of listeners.get(ev) ?? []) {
        callbacks.get(cbId)?.({ event: ev, id: evId, payload });
      }
    };

    const events: unknown[] = [];
    const controller = new AbortController();
    await watchImageDrops({ signal: controller.signal, onEvent: (ev) => events.push(ev) });
    emitDrag("tauri://drag-enter", { paths: ["C:\\ok.png"], position: { x: 0, y: 0 } });
    emitDrag("tauri://drag-over", { position: { x: 5, y: 5 } });
    emitDrag("tauri://drag-drop", { paths: [], position: { x: 0, y: 0 } });
    emitDrag("tauri://drag-drop", { paths: ["C:\\ok.png"], position: { x: 0, y: 0 } });
    await vi.waitFor(() => expect(events).toHaveLength(3));
    emitDrag("tauri://drag-drop", { paths: ["C:\\bad.png"], position: { x: 0, y: 0 } });
    await vi.waitFor(() => expect(events).toHaveLength(4));
    emitDrag("tauri://drag-leave", undefined);
    expect(events[0]).toEqual({ kind: "enter" });
    expect(events[1]).toEqual({ kind: "drop", files: [], rejectedCount: 0 });
    expect(events[2]).toMatchObject({ kind: "drop", rejectedCount: 0, files: [{ mediaType: "image/png", width: 10, height: 10 }] });
    expect(events[3]).toEqual({ kind: "drop", files: [], rejectedCount: 1, errors: ["路径非法"] });
    expect(events[4]).toEqual({ kind: "leave" });

    controller.abort();
    await vi.waitFor(() => expect(unregistered).toHaveLength(4));
    expect([...listeners.values()].every((m) => m.size === 0)).toBe(true);
  });

  it("watchImageDrops 在 await 注册期间被 abort 会在完成后立即反注册防泄漏", async () => {
    const gate: { release?: () => void } = {};
    const listeners = new Map<string, number>();
    const unregistered: string[] = [];
    let nextEvId = 1;

    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke: vi.fn((cmd: string, args: Record<string, unknown> = {}) => {
        if (cmd === "plugin:event|listen") {
          const ev = String(args.event);
          const evId = nextEvId++;
          listeners.set(ev, evId);
          if (ev === "tauri://drag-leave") {
            return new Promise<number>((resolve) => {
              gate.release = () => resolve(evId);
            });
          }
          return Promise.resolve(evId);
        }
        if (cmd === "plugin:event|unlisten") {
          listeners.delete(String(args.event));
        }
        return Promise.resolve(undefined);
      }),
      transformCallback: () => 1,
      unregisterCallback: () => undefined,
      metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    };
    win.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener(ev) { unregistered.push(ev); },
    };

    const controller = new AbortController();
    const pending = watchImageDrops({ signal: controller.signal, onEvent: vi.fn() });
    await vi.waitFor(() => expect(gate.release).toBeTypeOf("function"));
    controller.abort();
    gate.release?.();
    await pending;
    expect(unregistered).toHaveLength(4);
    expect(listeners.size).toBe(0);
  });

  it("attachmentUrl 校验桌面桥接、64 位小写十六进制哈希与光栅白名单并传无前导斜杠文件名", () => {
    const validSha = "a".repeat(64);
    expect(attachmentUrl(validSha, "image/png")).toBeNull();

    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke: vi.fn(),
      transformCallback: () => 1,
      unregisterCallback: () => undefined,
      metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    };
    expect(attachmentUrl(validSha, "image/png")).toBeNull();

    const convertSpy = vi.fn((filePath: string, protocol?: string) => `${protocol}://localhost/${filePath}`);
    win.__TAURI_INTERNALS__.convertFileSrc = convertSpy;

    expect(attachmentUrl(validSha, "image/png")).toBe(`attachment://localhost/${validSha}.png`);
    expect(convertSpy).toHaveBeenLastCalledWith(`${validSha}.png`, "attachment");
    expect(attachmentUrl(validSha, "IMAGE/JPEG")).toBe(`attachment://localhost/${validSha}.jpg`);
    expect(attachmentUrl(validSha, "image/webp")).toBe(`attachment://localhost/${validSha}.webp`);
    expect(attachmentUrl(validSha, "image/gif")).toBe(`attachment://localhost/${validSha}.gif`);

    expect(attachmentUrl("A".repeat(64), "image/png")).toBeNull();
    expect(attachmentUrl("abc", "image/png")).toBeNull();
    expect(attachmentUrl(`${validSha.slice(0, 63)}g`, "image/png")).toBeNull();
    expect(attachmentUrl(validSha, "image/svg+xml")).toBeNull();
    expect(attachmentUrl(validSha, "application/octet-stream")).toBeNull();
  });

  it("copyImage 与 saveImage 在桌面态转发 IPC 入参并规范化宿主机错误", async () => {
    const invoke = vi.fn(async (cmd: string, args: Record<string, unknown> = {}) => {
      if (cmd === "copy_image") {
        const input = args.input as { source: { kind: string; sha256?: string } };
        if (input.source.sha256 === "bad") {
          throw { code: "INVALID_INPUT", message: "图片附件引用无效", retryable: false };
        }
        return undefined;
      }
      if (cmd === "save_image") {
        const input = args.input as { suggestedName?: string | null };
        return { saved: input.suggestedName !== "cancel" };
      }
      return undefined;
    });

    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      transformCallback: () => 1,
      unregisterCallback: () => undefined,
      metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    };

    const sha = "b".repeat(64);
    await expect(copyImage({ source: { kind: "blob_ref", sha256: sha } })).resolves.toBeUndefined();
    expect(invoke).toHaveBeenNthCalledWith(
      1,
      "copy_image",
      { input: { source: { kind: "blob_ref", sha256: sha } } },
      undefined,
    );

    const inlineInput = {
      source: { kind: "inline" as const, mediaType: "image/png", base64Data: "AAAA" },
      suggestedName: "clip.png",
    };
    await expect(saveImage(inlineInput)).resolves.toEqual({ saved: true });
    expect(invoke).toHaveBeenNthCalledWith(2, "save_image", { input: inlineInput }, undefined);

    await expect(
      saveImage({ source: { kind: "blob_ref", sha256: sha }, suggestedName: "cancel" }),
    ).resolves.toEqual({ saved: false });

    await expect(
      copyImage({ source: { kind: "blob_ref", sha256: "bad" } }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT", message: "图片附件引用无效" });
  });
});
