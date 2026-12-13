import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import type { ContextStatusDto, SessionCompactionDto, SessionSummaryDto } from "@/types/ipc-chat";

import { App } from "./App";
import {
  pasteInto,
  resetDesktopTestEnv,
  setupDesktopMock,
  submitText,
} from "./tests/desktop-harness.test.helper";

afterEach(() => {
  cleanup();
  resetDesktopTestEnv();
});

const BASE_SESSION: SessionSummaryDto = {
  id: "sess-1",
  title: "长会话",
  model: "claude-sonnet-4-5",
  approvalMode: "auto_edit",
  createdAtMs: 1_700_000_000_000,
  updatedAtMs: 1_700_000_005_000,
  isActive: false,
};

const BASE_CONTEXT: ContextStatusDto = {
  usedTokens: 52_000,
  breakdown: {
    systemTokens: 2_000,
    toolsTokens: 10_000,
    summaryTokens: 0,
    conversationTokens: 25_000,
    toolIoTokens: 15_000,
    mediaTokens: 0,
  },
  windowTokens: 100_000,
  windowTokensKnown: true,
  inputBudgetTokens: 90_000,
  autoCompactThresholdTokens: 76_500,
  usageSource: "exact",
  compactionRecommended: false,
  appliedMicroPrune: false,
  appliedHardTruncate: false,
};

function makeCompaction(override?: Partial<SessionCompactionDto>): SessionCompactionDto {
  return {
    id: "cmp-new",
    sessionId: "sess-1",
    anchorTurnSeq: 1,
    sourceMaxSeq: 2,
    firstKeptSeq: 3,
    summaryText: "已整理关键实现决定。",
    triggerKind: "manual",
    tokensBefore: 52_000,
    tokensAfter: 12_000,
    readFiles: [],
    modifiedFiles: [],
    focusPrompt: "保留契约变更",
    createdAtMs: 1_700_000_006_000,
    ...override,
  };
}

describe("App 上下文压缩端到端接线（/compact、取消、流事件）", () => {
  it("输入 /compact [focus] 拦截为手动压缩，成功后落盘分界线并清空输入框；skipped 提示并清空，报错保留草稿", async () => {
    const harness = setupDesktopMock({
      initialSessions: [BASE_SESSION],
      initialMessages: {
        "sess-1": [
          { id: "u1", role: "user", content: "第一轮", createdAtMs: 1_700_000_001_000 },
          { id: "a1", role: "assistant", content: "第一答", createdAtMs: 1_700_000_002_000 },
        ],
      },
      initialContextStatus: { "sess-1": BASE_CONTEXT },
    });

    const created = makeCompaction();
    // 刚完成压缩后尚未重新送模，后端遥测退化为 estimated，指标带上下文微项应立即隐藏。
    const afterStatus: ContextStatusDto = {
      ...BASE_CONTEXT,
      usedTokens: 12_000,
      breakdown: {
        ...BASE_CONTEXT.breakdown,
        toolsTokens: 2_000,
        summaryTokens: 4_000,
        conversationTokens: 4_000,
        toolIoTokens: 0,
      },
      usageSource: "estimated",
    };
    harness.nextCompactResult = {
      status: "compacted",
      compaction: created,
      detail: {
        session: { ...BASE_SESSION, updatedAtMs: created.createdAtMs },
        messages: harness.messagesBySession.get("sess-1") ?? [],
        isActive: false,
        compactions: [created],
        contextStatus: afterStatus,
      },
    };

    render(<App />);
    await screen.findByText("第一答");
    expect(screen.getByRole("button", { name: /上下文\s*52%/ })).toBeInTheDocument();

    const composer = screen.getByLabelText("输入消息");
    await submitText(composer, "/compact 保留契约变更");

    await waitFor(() => {
      expect(harness.compactSessionInputs).toEqual([
        { sessionId: "sess-1", focus: "保留契约变更" },
      ]);
    });
    expect(harness.sendInputs).toHaveLength(0);
    expect(composer).toHaveValue("");
    expect(
      await screen.findByRole("button", { name: /已压缩上下文.*52\.0k.*12\.0k.*手动/ }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^上下文\s/ })).toBeNull();
    expect(document.querySelector("[data-session-context]")).toBeNull();

    // skipped：清空输入并展示中性提示
    await submitText(composer, "/compact");
    await waitFor(() => {
      expect(screen.getByText("当前对话历史较短，暂无需压缩")).toBeInTheDocument();
    });
    expect(composer).toHaveValue("");

    // 报错：保留命令态胶囊与参数草稿并展示红条
    harness.failNextCompactSession = {
      code: "PROVIDER_ERROR",
      message: "上游模型暂时不可用",
      retryable: true,
    };
    await submitText(composer, "/compact 保留重点");
    await waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("上游模型暂时不可用");
    });
    expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();
    expect(composer).toHaveValue("保留重点");
  });

  it("空会话输入 /compact 给出中性提示而不发起 IPC；压缩进行中支持点击停止取消", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({
      initialSessions: [],
    });

    render(<App />);
    const composer = screen.getByLabelText("输入消息");
    await submitText(composer, "/compact");

    expect(await screen.findByText("当前对话暂无可压缩的历史消息")).toBeInTheDocument();
    expect(harness.sendInputs).toHaveLength(0);
    expect(harness.compactSessionInputs).toHaveLength(0);

    // 重新挂载已有会话并挂起手动压缩，验证取消与回落提示
    cleanup();
    resetDesktopTestEnv();

    const busyHarness = setupDesktopMock({
      initialSessions: [BASE_SESSION],
      initialMessages: {
        "sess-1": [
          { id: "u1", role: "user", content: "提问", createdAtMs: 1_700_000_001_000 },
          { id: "a1", role: "assistant", content: "回答", createdAtMs: 1_700_000_002_000 },
        ],
      },
      initialContextStatus: { "sess-1": BASE_CONTEXT },
    });
    busyHarness.deferNextCompact = true;

    render(<App />);
    await screen.findByText("回答");
    await submitText(screen.getByLabelText("输入消息"), "/compact");

    const stopBtn = await screen.findByRole("button", { name: "停止压缩" });
    expect(screen.getByText("正在压缩上下文…")).toBeInTheDocument();

    await user.click(stopBtn);
    await waitFor(() => {
      expect(busyHarness.cancelInputs).toEqual([{ sessionId: "sess-1" }]);
    });

    act(() => {
      busyHarness.resolveDeferredCompact?.({
        status: "cancelled",
        detail: {
          session: BASE_SESSION,
          messages: busyHarness.messagesBySession.get("sess-1") ?? [],
          isActive: false,
          compactions: [],
          contextStatus: BASE_CONTEXT,
        },
      });
    });

    expect(await screen.findByText("已取消上下文压缩")).toBeInTheDocument();
  });

  it("流中消费 context_status_updated / context_compaction_started / context_compacted / context_compaction_failed", async () => {
    const harness = setupDesktopMock({
      initialSessions: [BASE_SESSION],
      initialMessages: {
        "sess-1": [
          { id: "u1", role: "user", content: "旧消息", createdAtMs: 1_700_000_001_000 },
          { id: "a1", role: "assistant", content: "旧回复", createdAtMs: 1_700_000_002_000 },
        ],
      },
      initialContextStatus: { "sess-1": BASE_CONTEXT },
    });

    render(<App />);
    await screen.findByText("旧回复");

    await submitText(screen.getByLabelText("输入消息"), "继续分析");
    await waitFor(() => {
      expect(harness.channels.size).toBe(1);
    });
    const runId = [...harness.channels.keys()][0];
    if (!runId) throw new Error("未创建流式 runId");

    harness.emit(runId, {
      sessionId: "sess-1",
      runId,
      seq: 0,
      type: "user_message_committed",
      messageId: "u2",
      turnSeq: 2,
      createdAtMs: 1_700_000_008_000,
    });
    // 含估算增量的中间态 context_status_updated 不展示 78% 伪准确值，同时保留已有的 52% 精确快照不闪烁隐藏
    harness.emit(runId, {
      sessionId: "sess-1",
      runId,
      seq: 1,
      type: "context_status_updated",
      stepIndex: 0,
      status: {
        ...BASE_CONTEXT,
        usedTokens: 78_000,
        usageSource: "exact_plus_delta",
        compactionRecommended: true,
      },
    });
    await waitFor(() => {
      expect(screen.getByRole("button", { name: /上下文\s*52%/ })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: /上下文\s*78%/ })).toBeNull();
    });

    harness.emit(runId, {
      sessionId: "sess-1",
      runId,
      seq: 2,
      type: "context_status_updated",
      stepIndex: 0,
      status: {
        ...BASE_CONTEXT,
        usedTokens: 82_000,
        usageSource: "exact",
        compactionRecommended: true,
      },
    });

    expect(await screen.findByRole("button", { name: /上下文\s*82%/ })).toBeInTheDocument();

    harness.emit(runId, {
      sessionId: "sess-1",
      runId,
      seq: 3,
      type: "context_compaction_started",
      triggerKind: "auto",
    });
    expect(await screen.findByText("正在压缩上下文…")).toBeInTheDocument();

    const autoCmp = makeCompaction({
      id: "cmp-auto",
      triggerKind: "auto",
      tokensBefore: 82_000,
      tokensAfter: 18_000,
      createdAtMs: 1_700_000_008_500,
    });
    harness.emit(runId, {
      sessionId: "sess-1",
      runId,
      seq: 4,
      type: "context_compacted",
      compaction: autoCmp,
    });
    expect(
      await screen.findByRole("button", { name: /已压缩上下文.*82\.0k.*18\.0k.*自动/ }),
    ).toBeInTheDocument();
    // 流中压缩提交后立即清空压缩前 82% 的过期精确快照
    expect(screen.queryByRole("button", { name: /^上下文\s/ })).toBeNull();
    expect(document.querySelector("[data-session-context]")).toBeNull();

    harness.emit(runId, {
      sessionId: "sess-1",
      runId,
      seq: 5,
      type: "context_compaction_failed",
      triggerKind: "overflow_recovery",
      error: "摘要请求超时",
    });
    expect(await screen.findByText(/超窗应急压缩失败：摘要请求超时/)).toBeInTheDocument();

    harness.emit(runId, {
      sessionId: "sess-1",
      runId,
      seq: 6,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 18_000, outputTokens: 200 },
      finishedAtMs: 1_700_000_009_000,
    });

    await waitFor(() => {
      expect(screen.queryByRole("button", { name: "停止生成" })).toBeNull();
    });
    // run_finished 后静默拉取 get_session_detail 刷新上下文水位至落盘基线（52%）
    expect(await screen.findByRole("button", { name: /上下文\s*52%/ })).toBeInTheDocument();
  });

  it("末轮失败且手动压缩遇到相同错误文案时仍展示上方红条；等待压缩期间改写的草稿不被误清空", async () => {
    const harness = setupDesktopMock({
      initialSessions: [BASE_SESSION],
      initialMessages: {
        "sess-1": [
          { id: "u1", role: "user", content: "重试请求", createdAtMs: 1_700_000_001_000 },
          {
            id: "a1",
            role: "assistant",
            content: "",
            createdAtMs: 1_700_000_002_000,
            status: "failed",
            steps: [
              {
                id: "step-0",
                stepIndex: 0,
                toolCalls: [],
                error: "上游模型请求超时",
                status: "failed",
              },
            ],
          },
        ],
      },
      initialContextStatus: { "sess-1": BASE_CONTEXT },
    });

    harness.failNextCompactSession = {
      code: "PROVIDER_ERROR",
      message: "上游模型请求超时",
      retryable: true,
    };

    render(<App />);
    await screen.findByText("重试请求");
    const composer = screen.getByLabelText("输入消息");
    await submitText(composer, "/compact");

    await waitFor(() => {
      const notice = document.querySelector("[data-compaction-notice]");
      expect(notice).not.toBeNull();
      expect(notice).toHaveTextContent("上游模型请求超时");
    });

    // 挂起压缩并在等待期间改写为新草稿，压缩返回后不得覆盖新草稿
    harness.deferNextCompact = true;
    await submitText(composer, "");
    await userEvent.setup({ delay: null }).clear(composer);
    await submitText(composer, "/compact 保留旧重点");
    await screen.findByRole("button", { name: "停止压缩" });
    await userEvent.setup({ delay: null }).clear(composer);
    await pasteInto(composer, "下一条待发送的新消息");

    const created = makeCompaction();
    act(() => {
      harness.resolveDeferredCompact?.({
        status: "compacted",
        compaction: created,
        detail: {
          session: BASE_SESSION,
          messages: harness.messagesBySession.get("sess-1") ?? [],
          isActive: false,
          compactions: [created],
          contextStatus: BASE_CONTEXT,
        },
      });
    });

    await waitFor(() => {
      expect(screen.queryByRole("button", { name: "停止压缩" })).toBeNull();
    });
    expect(composer).toHaveValue("下一条待发送的新消息");
  });

  it("通过 / 菜单选中 /compact 进入胶囊态后带参执行压缩，未知 /compcat 阻断发送，多段路径 /usr/local/bin 正常发送", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({
      initialSessions: [BASE_SESSION],
      initialMessages: {
        "sess-1": [
          { id: "u1", role: "user", content: "第一轮", createdAtMs: 1_700_000_001_000 },
          { id: "a1", role: "assistant", content: "第一答", createdAtMs: 1_700_000_002_000 },
        ],
      },
      initialContextStatus: { "sess-1": BASE_CONTEXT },
    });

    const created = makeCompaction({ focusPrompt: "保留协议细节" });
    harness.nextCompactResult = {
      status: "compacted",
      compaction: created,
      detail: {
        session: { ...BASE_SESSION, updatedAtMs: created.createdAtMs },
        messages: harness.messagesBySession.get("sess-1") ?? [],
        isActive: false,
        compactions: [created],
        contextStatus: {
          ...BASE_CONTEXT,
          usedTokens: 12_000,
          breakdown: {
            ...BASE_CONTEXT.breakdown,
            toolsTokens: 2_000,
            summaryTokens: 4_000,
            conversationTokens: 4_000,
            toolIoTokens: 0,
          },
        },
      },
    };

    render(<App />);
    await screen.findByText("第一答");

    const composer = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(composer);
    await user.type(composer, "/");
    await user.click(screen.getByRole("option", { name: /\/compact/ }));

    expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();
    expect(harness.compactSessionInputs).toHaveLength(0);

    await user.paste("保留协议细节");
    await user.keyboard("{Enter}");
    await waitFor(() => {
      expect(harness.compactSessionInputs).toEqual([
        { sessionId: "sess-1", focus: "保留协议细节" },
      ]);
    });
    expect(screen.queryByRole("button", { name: "退出命令" })).toBeNull();
    expect(composer).toHaveValue("");

    // 单段未知命令阻断提交，既不压缩也不发送消息。
    await user.paste("/compcat");
    await user.keyboard("{Enter}");
    expect(harness.compactSessionInputs).toHaveLength(1);
    expect(harness.sendInputs).toHaveLength(0);

    // 多段路径退出命令菜单并按普通消息正常发送。
    await user.clear(composer);
    await submitText(composer, "/usr/local/bin");
    await waitFor(() => {
      expect(harness.sendInputs).toEqual([{ sessionId: "sess-1", content: "/usr/local/bin" }]);
    });
  });
});
