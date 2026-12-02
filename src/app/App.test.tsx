import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { THEME_STORAGE_KEY } from "@/lib/theme";
import type {
  CancelRunInput,
  ChatStreamEnvelope,
  Platform,
  RuntimeStatusDto,
  SaveConnectionConfigInput,
  SendMessageInput,
  StartRunAck,
} from "@/types/chat";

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

interface DesktopTestHarness {
  invoke: ReturnType<typeof vi.fn<InvokeFn>>;
  channels: Map<string, string>;
  emit: (runId: string, envelope: ChatStreamEnvelope) => void;
  setStatus: (status: RuntimeStatusDto) => void;
  sendInputs: SendMessageInput[];
  cancelInputs: CancelRunInput[];
  saveInputs: SaveConnectionConfigInput[];
  failNextSend?: { code: string; message: string; retryable: boolean } | undefined;
  failNextSave?: { code: string; message: string; retryable: boolean } | undefined;
  deferNextSend?: boolean | undefined;
  resolveDeferredSend?: (() => void) | undefined;
}

function setupDesktopMock(options?: { platform?: Platform; apiKeyConfigured?: boolean }): DesktopTestHarness {
  let status: RuntimeStatusDto = {
    platform: options?.platform ?? "windows",
    provider: "anthropic",
    model: "claude-sonnet-4-5",
    baseUrl: "https://api.anthropic.com",
    authMode: "api_key",
    apiKeyConfigured: options?.apiKeyConfigured ?? true,
  };

  const callbacks = new Map<number, (packet: ChannelPacket) => void>();
  const nextIndices = new Map<number, number>();
  const channels = new Map<string, string>();
  const sendInputs: SendMessageInput[] = [];
  const cancelInputs: CancelRunInput[] = [];
  const saveInputs: SaveConnectionConfigInput[] = [];
  let nextCbId = 1;
  let runSeq = 0;

  const harness: DesktopTestHarness = {
    invoke: vi.fn<InvokeFn>(),
    channels,
    sendInputs,
    cancelInputs,
    saveInputs,
    setStatus(next) {
      status = next;
    },
    emit(runId, envelope) {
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
        return Promise.resolve(status);
      case "save_connection_config": {
        const input = args.input as SaveConnectionConfigInput;
        saveInputs.push(input);
        if (harness.failNextSave) {
          const err = harness.failNextSave;
          harness.failNextSave = undefined;
          return Promise.reject(err);
        }
        status = {
          ...status,
          model: input.model,
          baseUrl: input.baseUrl,
          authMode: input.authMode,
          apiKeyConfigured: input.clearApiKey
            ? false
            : input.apiKey
              ? true
              : status.apiKeyConfigured,
        };
        return Promise.resolve(status);
      }
      case "send_message": {
        const input = args.input as SendMessageInput;
        sendInputs.push(input);
        if (harness.failNextSend) {
          const err = harness.failNextSend;
          harness.failNextSend = undefined;
          return Promise.reject(err);
        }
        if (!status.apiKeyConfigured) {
          return Promise.reject({
            code: "MISSING_API_KEY",
            message: "系统钥匙串中未配置 Anthropic API Key",
            retryable: false,
          });
        }
        const runId = `run-${++runSeq}`;
        const sessionId = input.sessionId ?? "sess-1";
        const ch = args.onEvent as { toJSON: () => string };
        channels.set(runId, ch.toJSON());
        const ack: StartRunAck = { sessionId, runId };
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
    expect(screen.getByRole("status")).toHaveTextContent("未检测到桌面端 Tauri 运行时");
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();
    expect(document.querySelector("[data-design-specimen]")).toBeNull();
  });

  it("底部禁用占位入口不可点击且不切换视图", async () => {
    render(<App />);

    for (const label of ["知识库", "插件", "用量与审计"]) {
      const btn = screen.getByRole("button", { name: new RegExp(label) });
      expect(btn).toBeDisabled();
      await userEvent.click(btn);
    }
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

describe("App 桌面工作台：跨平台窗口、设置、流式对话与状态保留", () => {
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

  it("设置页支持主题切换、钥匙串配置、报错保留状态且 localStorage 零密钥", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: false });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "尚未配置 API 密钥" });
    expect(screen.getByRole("button", { name: "最小化" })).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "前往设置" }));
    expect(await screen.findByRole("heading", { level: 1, name: "设置" })).toBeInTheDocument();
    expect(await screen.findByText("agent-core 0.1.0")).toBeInTheDocument();

    await userEvent.selectOptions(screen.getByRole("combobox", { name: "主题外观" }), "dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");

    const keyInput = screen.getByLabelText("API 密钥") as HTMLInputElement;
    await userEvent.type(keyInput, "sk-ant-super-secret-value");
    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));

    await waitFor(() => {
      expect(screen.getByText("已存入系统钥匙串")).toBeInTheDocument();
    });
    expect(keyInput.value).toBe("");
    // 断言 localStorage 绝不存放任何密钥。
    for (let i = 0; i < window.localStorage.length; i += 1) {
      const k = window.localStorage.key(i) ?? "";
      const v = window.localStorage.getItem(k) ?? "";
      expect(k).toBe(THEME_STORAGE_KEY);
      expect(v).not.toContain("sk-ant");
    }

    // 非法 URL 报错时内联展示错误且不丢失既有钥匙串状态。
    harness.failNextSave = {
      code: "INVALID_INPUT",
      message: "baseUrl 仅允许 http:// 或 https:// 协议",
      retryable: false,
    };
    const urlInput = screen.getByLabelText("Base URL");
    await userEvent.clear(urlInput);
    await userEvent.type(urlInput, "file:///etc/passwd");
    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("baseUrl 仅允许 http:// 或 https:// 协议");
    expect(screen.getByText("已存入系统钥匙串")).toBeInTheDocument();
  });

  it("流式多轮对话、切设置返回保留转录、停止取消与新建会话隔离旧 runId", async () => {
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

    // 切到设置视图期间流继续抵达，返回后完整保留对话与流式结果。
    await userEvent.click(screen.getByRole("button", { name: "设置" }));
    expect(await screen.findByRole("heading", { level: 1, name: "设置" })).toBeInTheDocument();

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

    // 助手回复零气泡、零边框。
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

    // 第 3 轮流式进行中点击“新建会话”：先 cancelRun，再清空并彻底屏蔽旧 runId 延迟增量。
    await userEvent.type(screen.getByLabelText("输入消息"), "第三轮流式{enter}");
    await waitFor(() => {
      expect(harness.sendInputs[2]).toEqual({ sessionId: "sess-1", content: "第三轮流式" });
    });
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));

    expect(harness.cancelInputs).toHaveLength(2);
    expect(harness.cancelInputs[1]).toEqual({ sessionId: "sess-1", runId: "run-3" });
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();

    harness.emit("run-3", {
      sessionId: "sess-1",
      runId: "run-3",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "迟到的旧流内容",
    });
    expect(screen.queryByText("迟到的旧流内容")).not.toBeInTheDocument();
  });

  it("MISSING_API_KEY、RUN_ALREADY_ACTIVE 与 PROVIDER_ERROR 均在触发区附近内联展示 role=alert", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: false });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "尚未配置 API 密钥" });
    await userEvent.type(screen.getByLabelText("输入消息"), "测试报错{enter}");

    const missingAlert = await screen.findByRole("alert");
    expect(missingAlert).toHaveTextContent("尚未配置 API 密钥");
    expect(missingAlert).toHaveClass("bg-danger-soft", "text-danger", "text-ui", "rounded-sm");

    harness.setStatus({
      platform: "windows",
      provider: "anthropic",
      model: "claude-sonnet-4-5",
      baseUrl: "https://api.anthropic.com",
      authMode: "api_key",
      apiKeyConfigured: true,
    });
    harness.failNextSend = {
      code: "RUN_ALREADY_ACTIVE",
      message: "该会话已有正在运行的任务",
      retryable: false,
    };
    await userEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("当前会话仍在生成中");

    // 流内 PROVIDER_ERROR。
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

  it("send_message 未决期间点击新建会话会在 ack 到达后取消后端孤儿运行", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    harness.deferNextSend = true;

    await userEvent.type(screen.getByLabelText("输入消息"), "未决新建会话测试{enter}");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(1);
    });

    // invoke 尚未返回 ack 时点击“新建会话”，此时不发无 runId 的取消。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    expect(harness.cancelInputs).toHaveLength(0);

    // 后端最终返回 ack 后，前端立即按精确 runId 取消孤儿运行且不污染新会话界面。
    act(() => {
      harness.resolveDeferredSend?.();
    });
    await waitFor(() => {
      expect(harness.cancelInputs).toEqual([{ sessionId: "sess-1", runId: "run-1" }]);
    });
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    expect(screen.queryByLabelText("对话记录")).not.toBeInTheDocument();
    expect(screen.queryByText("未决新建会话测试")).not.toBeInTheDocument();
  });

  it("多轮对话续轮 send_message 未决期间按 Escape/停止，待 ack 返回后按真实 runId 取消，并支持 thinking_delta 与 max_steps_exceeded", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 第 1 轮覆盖 thinking_delta -> text_delta -> max_steps_exceeded。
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

    // 第 2 轮（activeSessionId 已为 sess-1，但 activeRunId 为 null）挂起 invoke 期间按 Escape。
    harness.deferNextSend = true;
    await userEvent.type(screen.getByLabelText("输入消息"), "第二轮未决停止{enter}");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(2);
    });

    await userEvent.keyboard("{Escape}");
    // 尚未拿到 runId 时不得抢先发送 { runId: null }。
    expect(harness.cancelInputs).toHaveLength(0);

    // ack 返回后立即携带真实 runId 取消。
    act(() => {
      harness.resolveDeferredSend?.();
    });
    await waitFor(() => {
      expect(harness.cancelInputs).toEqual([{ sessionId: "sess-1", runId: "run-2" }]);
    });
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
