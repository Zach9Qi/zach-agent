import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

// eslint-disable-next-line boundaries/dependencies -- 单测复用共享服务商预设夹具与 Tauri 模拟内核
import PROVIDER_PRESETS from "@/test/fixtures/provider-presets.json";
// eslint-disable-next-line boundaries/dependencies -- 单测复用共享 Tauri 模拟内核验证真实 IPC 通道
import { createTauriMockCore, type TauriMockCore, type TauriMockCoreConfig } from "@/test/tauri-mock-core";
import type { ChatMessageDto, SessionSummaryDto } from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";
import type { ProviderPresetDto } from "@/types/ipc-provider";
import type { SettingsTabId } from "@/types/ui-navigation";

import { ChatWorkspace } from "./ChatWorkspace";
import { useChatDomain } from "./state/use-chat-domain";
import { readyStatus, renderWorkspace } from "./tests/chat-workspace-fixtures.test.helper";

type MockWindow = Omit<Window, "__TAURI_EVENT_PLUGIN_INTERNALS__"> & {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: ReturnType<TauriMockCore["createInternals"]>;
  __TAURI_EVENT_PLUGIN_INTERNALS__?: ReturnType<TauriMockCore["createEventPluginInternals"]>;
};

let cleanupWindow: (() => void) | null = null;

function installManualMock(overrides: Partial<TauriMockCoreConfig> = {}): TauriMockCore {
  const core = createTauriMockCore({
    providerPresets: PROVIDER_PRESETS as ProviderPresetDto[],
    apiKeyConfigured: true,
    streamMode: "manual",
    unknownCommandBehavior: "reject",
    onDeliverPacket: (deliver) => {
      act(() => deliver());
    },
    ...overrides,
  });
  const win = window as MockWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = core.createInternals();
  win.__TAURI_EVENT_PLUGIN_INTERNALS__ = core.createEventPluginInternals();
  cleanupWindow = () => {
    delete win.isTauri;
    delete win.__TAURI_INTERNALS__;
    delete win.__TAURI_EVENT_PLUGIN_INTERNALS__;
  };
  return core;
}

afterEach(() => {
  cleanupWindow?.();
  cleanupWindow = null;
});

function LiveChatHarness({
  activeModel = "claude-sonnet-4-5",
  onOpenSettings = vi.fn(),
  onExposeResume,
}: {
  activeModel?: string;
  onOpenSettings?: (tab?: SettingsTabId) => void;
  onExposeResume?: (fn: () => void) => void;
}) {
  const domain = useChatDomain({
    isDesktop: true,
    view: "chat",
    activeModel,
    defaultApprovalMode: "auto_edit",
    onRunStarted: vi.fn(),
    onWorkspaceTrustGranted: vi.fn(),
  });
  onExposeResume?.(() => domain.viewModel.conversation.onResumeSession?.());
  return (
    <ChatWorkspace
      sessionKey={domain.viewModel.sessionKey}
      isDesktop
      runtime={{ status: { ...readyStatus, activeModel }, loading: false, error: null }}
      conversation={domain.viewModel.conversation}
      workspace={domain.viewModel.workspace}
      approvalMode={domain.viewModel.approvalMode}
      preset={domain.viewModel.preset}
      approvals={domain.viewModel.approvals}
      rewind={domain.viewModel.rewind}
      compaction={domain.viewModel.compaction}
      scroll={domain.viewModel.scroll}
      onOpenSettings={onOpenSettings}
    />
  );
}

function makeSession(id: string, title = "测试会话"): SessionSummaryDto {
  return { id, title, model: "claude-sonnet-4-5", approvalMode: "auto_edit", createdAtMs: 1_700_000_000_000, updatedAtMs: 1_700_000_000_100, isActive: false };
}

function emitCompletedResume(core: TauriMockCore, sessionId: string, runId: string, delta: string) {
  core.emit(runId, { sessionId, runId, seq: 1, type: "run_started" });
  core.emit(runId, { sessionId, runId, seq: 2, type: "step_started", stepIndex: 1, model: "claude-opus-4-1" });
  core.emit(runId, { sessionId, runId, seq: 3, type: "text_delta", stepIndex: 1, blockIndex: 0, delta });
  core.emit(runId, { sessionId, runId, seq: 4, type: "step_finished", stepIndex: 1, durationMs: 90, usage: { inputTokens: 12, outputTokens: 6 } });
  core.emit(runId, { sessionId, runId, seq: 5, type: "run_finished", outcome: "completed", usage: { inputTokens: 12, outputTokens: 6 }, finishedAtMs: 1_700_000_001_000 });
}

describe("T-168 重试等待态、断流清残字、四类续跑与鉴权/计费分流", () => {
  it("step_retry_scheduled(resetDraft=true) 清空正文与思考残字，立即重试调 skip_retry_wait，停止调 cancel_run", async () => {
    const core = installManualMock();
    const user = userEvent.setup({ delay: null });
    render(<LiveChatHarness />);

    await waitFor(() => expect(core.calls).toContain("list_sessions"));
    const input = screen.getByLabelText("输入消息");
    await user.type(input, "测试断流重试{Enter}");

    await waitFor(() => expect(core.channels.has("run-1")).toBe(true));
    const runId = "run-1";
    const sessionId = "sess-1";

    core.emit(runId, { sessionId, runId, seq: 1, type: "run_started" });
    core.emit(runId, {
      sessionId,
      runId,
      seq: 2,
      type: "user_message_committed",
      messageId: "u-1",
      turnSeq: 0,
      createdAtMs: 1_700_000_000_200,
    });
    core.emit(runId, { sessionId, runId, seq: 3, type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" });
    core.emit(runId, { sessionId, runId, seq: 4, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "旧思考残字" });
    core.emit(runId, { sessionId, runId, seq: 5, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "旧正文残字" });

    expect(screen.getByText("旧正文残字")).toBeInTheDocument();

    core.emit(runId, {
      sessionId,
      runId,
      seq: 6,
      type: "step_attempt_failed",
      stepIndex: 0,
      attemptIndex: 0,
      model: "claude-sonnet-4-5",
      recovery: "transient_transport",
      errorCode: "stream_idle_timeout",
      errorMessage: "流式连接超时断开",
      hadPartialOutput: true,
      durationMs: 320,
      firstTokenMs: 80,
    });
    core.emit(runId, {
      sessionId,
      runId,
      seq: 7,
      type: "step_retry_scheduled",
      stepIndex: 0,
      attemptIndex: 1,
      maxAttempts: 5,
      delayMs: 2_000,
      reason: "上游连接中断，准备重连",
      recovery: "transient_transport",
      resetDraft: true,
    });

    // resetDraft=true 立即清空未定稿正文与思考残字
    expect(screen.queryByText("旧正文残字")).toBeNull();
    expect(screen.queryByText("旧思考残字")).toBeNull();
    expect(screen.getByText(/第 2\/5 次尝试/)).toBeInTheDocument();
    expect(screen.getByText("上游连接中断，准备重连")).toBeInTheDocument();

    // 点击「立即重试」调用 skip_retry_wait
    await user.click(screen.getByRole("button", { name: "立即重试" }));
    await waitFor(() => expect(core.calls).toContain("skip_retry_wait"));
    const skipCall = core.detailedCalls.find((c) => c.cmd === "skip_retry_wait");
    expect(skipCall?.args).toEqual({ input: { sessionId, runId } });

    // step_retry_resolved 清除等待态，新尝试干净输出不夹带旧残字
    core.emit(runId, {
      sessionId,
      runId,
      seq: 8,
      type: "step_retry_resolved",
      stepIndex: 0,
      attemptIndex: 1,
      resolution: "skipped_wait",
    });
    expect(screen.queryByRole("button", { name: "立即重试" })).toBeNull();
    core.emit(runId, { sessionId, runId, seq: 9, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "新尝试干净回复" });
    expect(screen.getByText("新尝试干净回复")).toBeInTheDocument();
    expect(screen.queryByText(/旧正文残字/)).toBeNull();

    // 再次进入等待态并点击等待条内「停止」应调用 cancel_run
    core.emit(runId, {
      sessionId,
      runId,
      seq: 10,
      type: "step_retry_scheduled",
      stepIndex: 0,
      attemptIndex: 2,
      maxAttempts: 5,
      delayMs: 4_000,
      reason: "服务限流",
      recovery: "rate_limited_or_overloaded",
      resetDraft: false,
    });
    expect(screen.getByText("服务限流")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "停止" }));
    await waitFor(() => expect(core.calls).toContain("cancel_run"));
    const cancelCall = core.detailedCalls.find((c) => c.cmd === "cancel_run");
    expect(cancelCall?.args).toEqual({ input: { sessionId, runId } });
  });

  it("瞬态/限流运行失败后展示可切换模型提示，切模型点击「重试 / 继续」调 resume_session 且不追加用户消息", async () => {
    const core = installManualMock();
    const user = userEvent.setup({ delay: null });
    const { rerender } = render(<LiveChatHarness activeModel="claude-sonnet-4-5" />);

    await waitFor(() => expect(core.calls).toContain("list_sessions"));
    await user.type(screen.getByLabelText("输入消息"), "分析日志{Enter}");
    await waitFor(() => expect(core.channels.has("run-1")).toBe(true));

    core.emit("run-1", { sessionId: "sess-1", runId: "run-1", seq: 1, type: "run_started" });
    core.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 2,
      type: "user_message_committed",
      messageId: "u-1",
      turnSeq: 0,
      createdAtMs: 1_700_000_000_200,
    });
    core.emit("run-1", { sessionId: "sess-1", runId: "run-1", seq: 3, type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" });
    core.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 4,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 8, outputTokens: 0 },
      finishedAtMs: 1_700_000_000_500,
      error: {
        code: "PROVIDER_ERROR",
        message: "429 Too Many Requests",
        retryable: true,
        category: "rate_limited",
      },
    });

    const resumeBtn = await screen.findByRole("button", { name: "重试 / 继续" });
    expect(screen.getByText(/可切换模型后继续/)).toBeInTheDocument();

    // 切换模型后点击「重试 / 继续」接力续跑（运行中续跑条立即退场防重入）
    rerender(<LiveChatHarness activeModel="claude-opus-4-1" />);
    await user.click(resumeBtn);
    await waitFor(() => expect(core.channels.has("run-2")).toBe(true));
    expect(core.calls.filter((c) => c === "resume_session")).toHaveLength(1);
    expect(screen.queryByRole("button", { name: "重试 / 继续" })).toBeNull();
    expect(screen.getAllByText("分析日志")).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: "复制消息" })).toHaveLength(1);

    emitCompletedResume(core, "sess-1", "run-2", "切模型接力成功");

    await waitFor(() => expect(screen.getByText("切模型接力成功")).toBeInTheDocument());
    expect(screen.getAllByRole("button", { name: "复制消息" })).toHaveLength(1);
    expect(screen.queryByRole("button", { name: "重试 / 继续" })).toBeNull();
  });

  it.each([
    {
      name: "非鉴权/计费失败",
      messages: [
        { id: "u-1", role: "user", content: "请继续分析", createdAtMs: 1 },
        { id: "a-1", role: "assistant", content: "", createdAtMs: 2, status: "failed" as const },
      ] satisfies ChatMessageDto[],
    },
    {
      name: "用户取消",
      messages: [
        { id: "u-1", role: "user", content: "帮我重构", createdAtMs: 1 },
        { id: "a-1", role: "assistant", content: "半截内容", createdAtMs: 2, status: "cancelled" as const },
      ] satisfies ChatMessageDto[],
    },
    {
      name: "步数上限 max_steps_exceeded",
      messages: [
        { id: "u-1", role: "user", content: "跑完所有测试", createdAtMs: 1 },
        { id: "a-1", role: "assistant", content: "已完成部分步骤", createdAtMs: 2, status: "max_steps_exceeded" as const },
      ] satisfies ChatMessageDto[],
    },
    {
      name: "进程重启未竟（仅有用户消息，无助手消息）",
      messages: [
        { id: "u-1", role: "user", content: "崩溃前的提问", createdAtMs: 1 },
      ] satisfies ChatMessageDto[],
    },
  ])("四类可续跑状态（$name）：点击「重试 / 继续」调 resume_session 且不追加重复用户消息", async ({ messages }) => {
    const core = installManualMock({
      initialSessions: [makeSession("sess-r")],
      initialMessages: { "sess-r": messages },
    });
    const user = userEvent.setup({ delay: null });
    render(<LiveChatHarness activeModel="claude-opus-4-1" />);

    const firstPrompt = messages[0]?.content ?? "";
    await waitFor(() => expect(screen.getByText(firstPrompt)).toBeInTheDocument());
    const resumeBtn = await screen.findByRole("button", { name: "重试 / 继续" });

    await user.click(resumeBtn);
    await waitFor(() => expect(core.channels.has("run-1")).toBe(true));
    expect(core.calls.filter((c) => c === "resume_session")).toHaveLength(1);

    const resumeCall = core.detailedCalls.find((c) => c.cmd === "resume_session");
    expect(resumeCall?.args).toMatchObject({ input: { sessionId: "sess-r" } });
    // 不得追加重复用户气泡
    expect(screen.getAllByRole("button", { name: "复制消息" })).toHaveLength(1);

    // 续跑正常完成，resumable 归零，不再展示「重试 / 继续」
    emitCompletedResume(core, "sess-r", "run-1", "接力完成");

    await waitFor(() => expect(screen.getByText("接力完成")).toBeInTheDocument());
    expect(screen.getAllByRole("button", { name: "复制消息" })).toHaveLength(1);
    expect(screen.queryByRole("button", { name: "重试 / 继续" })).toBeNull();
  });

  it("auth / billing 与缺失凭据错误仅呈现「前往设置」，瞬态限流错误展示「重试 / 继续」并真实触发续跑回调", async () => {
    const user = userEvent.setup({ delay: null });
    for (const error of [
      { code: "PROVIDER_ERROR", message: "Invalid API key", retryable: false, category: "auth" } satisfies IpcError,
      { code: "PROVIDER_ERROR", message: "insufficient_quota", retryable: false, category: "billing" } satisfies IpcError,
      { code: "MISSING_API_KEY", message: "缺少 API Key", retryable: false } satisfies IpcError,
      { code: "CREDENTIAL_ERROR", message: "钥匙串不可读", retryable: false } satisfies IpcError,
    ]) {
      const onOpenSettings = vi.fn();
      const onResumeSession = vi.fn();
      const { unmount } = renderWorkspace({
        sessionId: "sess-err",
        resumable: true,
        chatError: error,
        onOpenSettings,
        onResumeSession,
        messages: [
          { id: "u-1", role: "user", content: "你好" },
          {
            id: "a-1",
            role: "assistant",
            content: "",
            status: "failed",
            error,
            steps: [{ id: "run-1:step:0", stepIndex: 0, status: "failed", error: error.message, toolCalls: [] }],
          },
        ],
      });
      expect(screen.queryByRole("button", { name: "重试 / 继续" })).toBeNull();
      await user.click(screen.getByRole("button", { name: "前往设置" }));
      expect(onOpenSettings).toHaveBeenCalledWith("providers");
      expect(onResumeSession).not.toHaveBeenCalled();
      unmount();
    }

    const onResume = vi.fn();
    renderWorkspace({
      sessionId: "sess-rl",
      resumable: true,
      onResumeSession: onResume,
      chatError: { code: "PROVIDER_ERROR", message: "Rate limit exceeded", retryable: true, category: "rate_limited" },
      messages: [
        { id: "u-1", role: "user", content: "继续" },
        { id: "a-1", role: "assistant", content: "", status: "failed" },
      ],
    });
    expect(screen.getByRole("alert")).toHaveTextContent(/可切换模型后继续/);
    await user.click(screen.getByRole("button", { name: "重试 / 继续" }));
    expect(onResume).toHaveBeenCalledOnce();
  });

  it("权威 resumable=false（含 CONFLICT 刷新后）隐藏「重试 / 继续」且阻断 resume_session 调用", async () => {
    const user = userEvent.setup({ delay: null });
    let triggerResume: (() => void) | undefined;
    const core = installManualMock({
      initialSessions: [makeSession("sess-nr")],
      initialMessages: {
        "sess-nr": [
          { id: "u-1", role: "user", content: "不可续跑历史", createdAtMs: 1 },
          { id: "a-1", role: "assistant", content: "已落盘助手消息", createdAtMs: 2, status: "cancelled" },
        ],
      },
      hooks: {
        interceptGetSessionDetail: (_sid, snapshot) => Promise.resolve({ ...snapshot, resumable: false }),
      },
    });
    const { unmount } = render(<LiveChatHarness onExposeResume={(fn) => { triggerResume = fn; }} />);
    await waitFor(() => expect(screen.getByText("已落盘助手消息")).toBeInTheDocument());
    expect(screen.queryByRole("button", { name: "重试 / 继续" })).toBeNull();
    act(() => { triggerResume?.(); });
    expect(core.calls.filter((c) => c === "resume_session")).toHaveLength(0);
    unmount();

    // resume_session 报 CONFLICT 且刷新 detail.resumable=false 后，续跑条立即退场不再循环触发
    let allowDetailResumable = true;
    const conflictCore = installManualMock({
      initialSessions: [makeSession("sess-cf")],
      initialMessages: {
        "sess-cf": [
          { id: "u-1", role: "user", content: "并发冲突会话", createdAtMs: 1 },
          { id: "a-1", role: "assistant", content: "", createdAtMs: 2, status: "failed" },
        ],
      },
      hooks: {
        beforeInvoke: (cmd) => {
          if (cmd !== "resume_session") return undefined;
          allowDetailResumable = false;
          return Promise.reject({ code: "CONFLICT", message: "当前不满足检查点续跑条件", retryable: false });
        },
        interceptGetSessionDetail: (_sid, snapshot) => Promise.resolve({ ...snapshot, resumable: allowDetailResumable }),
      },
    });
    let triggerConflictResume: (() => void) | undefined;
    render(<LiveChatHarness onExposeResume={(fn) => { triggerConflictResume = fn; }} />);
    const resumeBtn = await screen.findByRole("button", { name: "重试 / 继续" });
    await user.click(resumeBtn);
    await waitFor(() => expect(screen.queryByRole("button", { name: "重试 / 继续" })).toBeNull());
    expect(screen.getByRole("alert")).toHaveTextContent("当前不满足检查点续跑条件");
    act(() => { triggerConflictResume?.(); });
    expect(conflictCore.calls.filter((c) => c === "resume_session")).toHaveLength(1);
  });
});
