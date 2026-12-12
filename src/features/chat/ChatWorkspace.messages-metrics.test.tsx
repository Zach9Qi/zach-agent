import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ChatMessage } from "@/types/ui-chat";

import { ChatWorkspace } from "./ChatWorkspace";
import { EMPTY_COMPOSER_DRAFT } from "./composer/slash-commands";
import { readyStatus, renderWorkspace } from "./tests/chat-workspace-fixtures.test.helper";

describe("ChatWorkspace 消息时间戳、复制、回退与会话统计信息带", () => {
  it("展示用户发送时间与助手终态底部时间（流式态隐藏、多步 ReAct 仅底部一次）", () => {
    const userTs = new Date(2026, 11, 9, 9, 8, 7).getTime();
    const completedTs = new Date(2026, 11, 9, 9, 8, 25).getTime();
    const cancelledTs = new Date(2026, 11, 9, 9, 9, 10).getTime();
    const maxStepsTs = new Date(2026, 11, 9, 9, 10, 15).getTime();
    const failedTs = new Date(2026, 11, 9, 9, 11, 20).getTime();
    const streamingTs = new Date(2026, 11, 9, 9, 12, 30).getTime();

    const { container } = renderWorkspace({
      messages: [
        { id: "s1:msg:0", role: "user", content: "第一轮提问", createdAtMs: userTs },
        {
          id: "s1:msg:1",
          role: "assistant",
          content: "多步最终结论",
          createdAtMs: completedTs,
          status: "completed",
          steps: [
            {
              id: "r1:step:0",
              stepIndex: 0,
              status: "completed",
              text: "先读文件",
              toolCalls: [
                {
                  toolUseId: "tu-1",
                  toolName: "read",
                  arguments: { path: "README.md" },
                  status: "completed",
                },
              ],
            },
            {
              id: "r1:step:1",
              stepIndex: 1,
              status: "completed",
              text: "多步最终结论",
              toolCalls: [],
            },
          ],
        },
        {
          id: "s1:msg:2",
          role: "assistant",
          content: "中断前内容",
          createdAtMs: cancelledTs,
          status: "cancelled",
        },
        {
          id: "s1:msg:3",
          role: "assistant",
          content: "步数上限内容",
          createdAtMs: maxStepsTs,
          status: "max_steps_exceeded",
        },
        {
          id: "s1:msg:4",
          role: "assistant",
          content: "",
          createdAtMs: failedTs,
          status: "failed",
        },
        {
          id: "s1:msg:5",
          role: "assistant",
          content: "正在流式输出",
          createdAtMs: streamingTs,
          status: "streaming",
        },
        { id: "msg-99", role: "user", content: "尚未落盘消息" },
      ],
    });

    const userBlocks = container.querySelectorAll('[data-message-role="user"]');
    expect(within(userBlocks[0] as HTMLElement).getByText("2026-12-09 09:08:07")).toBeVisible();
    expect(userBlocks[1]?.querySelector("time")).toBeNull();

    const assistantBlocks = container.querySelectorAll('[data-message-role="assistant"]');
    // 多步 ReAct 仅在最底部渲染一次时间。
    expect(assistantBlocks[0]?.querySelectorAll("time")).toHaveLength(1);
    expect(within(assistantBlocks[0] as HTMLElement).getByText("2026-12-09 09:08:25")).toBeVisible();
    expect(within(assistantBlocks[1] as HTMLElement).getByText("2026-12-09 09:09:10")).toBeVisible();
    expect(within(assistantBlocks[2] as HTMLElement).getByText("2026-12-09 09:10:15")).toBeVisible();
    expect(within(assistantBlocks[3] as HTMLElement).getByText("2026-12-09 09:11:20")).toBeVisible();
    // streaming 状态不显示时间。
    expect(assistantBlocks[4]?.querySelector("time")).toBeNull();
    expect(screen.queryByText("2026-12-09 09:12:30")).toBeNull();
  });

  it("用户消息复制按钮复制原文并 1.5s 恢复，生成中可用且剪贴板拒绝时静默不打断", async () => {
    vi.useFakeTimers();
    try {
      const writeText = vi.fn().mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("denied"));
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: { writeText },
      });

      const rawContent = "保留 *原样* 符号\n第二行 `code`";
      renderWorkspace({
        isStreaming: true,
        messages: [
          {
            id: "s1:msg:0",
            role: "user",
            content: rawContent,
            createdAtMs: new Date(2026, 11, 9, 10, 0, 0).getTime(),
          },
        ],
      });

      const copyBtn = screen.getByRole("button", { name: "复制消息" });
      expect(copyBtn).toBeEnabled();

      await act(async () => {
        fireEvent.click(copyBtn);
        await Promise.resolve();
      });
      expect(writeText).toHaveBeenCalledWith(rawContent);
      expect(screen.getByRole("button", { name: "已复制消息" })).toBeInTheDocument();

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1500);
      });
      expect(screen.getByRole("button", { name: "复制消息" })).toBeInTheDocument();

      // 第二次剪贴板失败时静默保持未复制图标，不抛错。
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "复制消息" }));
        await Promise.resolve();
      });
      expect(writeText).toHaveBeenCalledTimes(2);
      expect(screen.queryByRole("button", { name: "已复制消息" })).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("用户消息回退按钮覆盖流式、非桌面、未落盘与繁忙禁用态，就绪态触发回退回调", async () => {
    const user = userEvent.setup({ delay: null });
    const onRequestRewind = vi.fn();
    const committedMsg: ChatMessage = {
      id: "s1:msg:0",
      role: "user",
      content: "已落盘提问",
      createdAtMs: new Date(2026, 11, 9, 10, 0, 0).getTime(),
    };
    const optimisticMsg: ChatMessage = {
      id: "msg-1",
      role: "user",
      content: "乐观临时消息",
    };

    const { rerender } = render(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [committedMsg, optimisticMsg],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        rewind={{
          onRequest: onRequestRewind,
        }}
      />,
    );

    const rewindButtons = screen.getAllByRole("button", { name: "回退到此消息" });
    const firstRewindBtn = rewindButtons[0];
    const secondRewindBtn = rewindButtons[1];
    expect(firstRewindBtn).toBeEnabled();
    expect(secondRewindBtn).toBeDisabled();
    if (!firstRewindBtn) throw new Error("未找到首条回退按钮");

    await user.click(firstRewindBtn);
    expect(onRequestRewind).toHaveBeenCalledWith(committedMsg);

    // 生成中禁用。
    rerender(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [committedMsg],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        rewind={{
          onRequest: onRequestRewind,
        }}
      />,
    );
    expect(screen.getByRole("button", { name: "回退到此消息" })).toBeDisabled();

    // 非桌面预览态禁用。
    rerender(
      <ChatWorkspace
        isDesktop={false}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [committedMsg],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        rewind={{
          onRequest: onRequestRewind,
        }}
      />,
    );
    expect(screen.getByRole("button", { name: "回退到此消息" })).toBeDisabled();

    // 回退准备中/繁忙态标记 aria-busy 并拦截重入点击（不置 DOM disabled 以避免弹窗前失焦）。
    onRequestRewind.mockClear();
    rerender(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [committedMsg],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        rewind={{
          busy: true,
          onRequest: onRequestRewind,
        }}
      />,
    );
    const busyRewindBtn = screen.getByRole("button", { name: "回退到此消息" });
    expect(busyRewindBtn).toHaveAttribute("aria-busy", "true");
    await user.click(busyRewindBtn);
    expect(onRequestRewind).not.toHaveBeenCalled();
  });

  it("T-073 输入舱下方按需渲染会话统计信息带（总耗时、速率、缓存命中），无步骤时整行隐藏", () => {
    const { rerender } = renderWorkspace({
      messages: [
        { id: "u-1", role: "user", content: "纯文本问答", createdAtMs: 1_700_000_000_000 },
        {
          id: "a-1",
          role: "assistant",
          content: "直接回答",
          createdAtMs: 1_700_000_001_000,
          status: "completed",
        },
      ],
    });
    expect(screen.queryByRole("region", { name: "会话统计" })).toBeNull();

    // 仅含耗时的步骤：只渲染耗时，不虚构速率与 0% 缓存命中。
    rerender(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-1", role: "user", content: "执行一次", createdAtMs: 1_700_000_000_000 },
                    {
                      id: "a-1",
                      role: "assistant",
                      content: "完成",
                      createdAtMs: 1_700_000_002_000,
                      status: "completed",
                      steps: [
                        {
                          id: "r1:step:0",
                          stepIndex: 0,
                          status: "completed",
                          durationMs: 18_400,
                          toolCalls: [],
                        },
                      ],
                    },
                  ],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    const partialBar = screen.getByRole("region", { name: "会话统计" });
    expect(partialBar).toHaveTextContent("耗时 18.4s");
    expect(partialBar).not.toHaveTextContent("tok/s");
    expect(partialBar).not.toHaveTextContent("缓存命中");

    // 完整上报耗时、速率与缓存读：三项同时渲染并附精确悬浮说明。
    rerender(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-1", role: "user", content: "多步分析", createdAtMs: 1_700_000_000_000 },
                    {
                      id: "a-1",
                      role: "assistant",
                      content: "分析完成",
                      createdAtMs: 1_700_000_084_000,
                      status: "completed",
                      steps: [
                        {
                          id: "r1:step:0",
                          stepIndex: 0,
                          status: "completed",
                          durationMs: 84_000,
                          firstTokenMs: 400,
                          modelDurationMs: 2_400,
                          usage: {
                            inputTokens: 1_000,
                            outputTokens: 125,
                            cacheReadTokens: 740,
                          },
                          toolCalls: [],
                        },
                      ],
                    },
                  ],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    const fullBar = screen.getByRole("region", { name: "会话统计" });
    expect(fullBar).toHaveTextContent("耗时 1m 24s");
    expect(fullBar).toHaveTextContent("62.5 tok/s");
    expect(fullBar).toHaveTextContent("缓存命中 74%");
    expect(fullBar.querySelector("[data-session-duration]")).toHaveAttribute(
      "title",
      "本会话累计执行耗时 1m 24s（统计 1 步）",
    );
    expect(fullBar.querySelector("[data-session-rate]")).toHaveAttribute(
      "title",
      "本会话平均速率 62.5 tok/s：下行 125 / 纯生成 2.0s（统计 1 步）",
    );
    expect(fullBar.querySelector("[data-session-cache]")).toHaveAttribute(
      "title",
      "本会话缓存命中 74%：缓存读 740 / 上行 1,000（统计 1 步）",
    );
    expect(fullBar.querySelector("[data-session-cost]")).toBeNull();
  });

  it("SessionMetricsBar 按需渲染会话费用：区分 $0 免费与未知省略，混合未定价 tooltip 标明统计范围", () => {
    const { rerender } = renderWorkspace({
      messages: [
        { id: "u1", role: "user", content: "免费模型" },
        {
          id: "a1",
          role: "assistant",
          content: "ok",
          status: "completed",
          steps: [
            {
              id: "s-free:0",
              stepIndex: 0,
              status: "completed",
              durationMs: 200,
              costMicroUsd: 0,
              stopReason: { kind: "end_turn" },
              toolCalls: [],
            },
          ],
        },
      ],
    });

    const freeBar = screen.getByRole("region", { name: "会话统计" });
    expect(freeBar.querySelector("[data-session-cost]")).toHaveTextContent("费用 $0");
    expect(freeBar.querySelector("[data-session-cost]")).toHaveAttribute(
      "title",
      "本会话累计费用 $0（统计 1 步）",
    );

    rerender(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u1", role: "user", content: "混合费用" },
            {
              id: "a1",
              role: "assistant",
              content: "done",
              status: "completed",
              steps: [
                {
                  id: "s-mix:0",
                  stepIndex: 0,
                  status: "completed",
                  durationMs: 300,
                  costMicroUsd: 700,
                  stopReason: { kind: "tool_use" },
                  usage: { inputTokens: 100, outputTokens: 20 },
                  toolCalls: [],
                },
                {
                  id: "s-mix:1",
                  stepIndex: 1,
                  status: "completed",
                  durationMs: 200,
                  stopReason: { kind: "end_turn" },
                  usage: { inputTokens: 50, outputTokens: 10 },
                  toolCalls: [],
                },
              ],
            },
          ],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        compaction={{
          items: [
            {
              id: "cmp-cost",
              sessionId: "sess-1",
              anchorTurnSeq: 0,
              sourceMaxSeq: 1,
              firstKeptSeq: 2,
              summaryText: "摘要",
              triggerKind: "manual",
              tokensBefore: 1000,
              tokensAfter: 200,
              costMicroUsd: 550,
              readFiles: [],
              modifiedFiles: [],
              createdAtMs: 1_700_000_002_000,
            },
          ],
        }}
      />,
    );

    const mixBar = screen.getByRole("region", { name: "会话统计" });
    const costNode = mixBar.querySelector("[data-session-cost]") as HTMLElement;
    expect(costNode).toHaveTextContent("费用 $0.001");
    expect(costNode).toHaveAttribute(
      "title",
      "本会话累计费用 $0.00125（仅统计已定价步骤：已统计 1 步 与 1 次压缩，另有 1 步未定价）",
    );
  });
});
