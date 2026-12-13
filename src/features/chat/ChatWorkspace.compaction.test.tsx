import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ContextStatusDto, SessionCompactionDto } from "@/types/ipc-chat";

import { ChatWorkspace } from "./ChatWorkspace";
import { EMPTY_COMPOSER_DRAFT } from "./composer/slash-commands";
import { readyStatus } from "./tests/chat-workspace-fixtures.test.helper";

afterEach(cleanup);

function makeStatus(override?: Partial<ContextStatusDto>): ContextStatusDto {
  return {
    usedTokens: 64_000,
    breakdown: {
      systemTokens: 4_000,
      toolsTokens: 10_000,
      summaryTokens: 0,
      conversationTokens: 30_000,
      toolIoTokens: 20_000,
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
    ...override,
  };
}

function makeCompaction(override?: Partial<SessionCompactionDto>): SessionCompactionDto {
  return {
    id: "cmp-1",
    sessionId: "sess-1",
    anchorTurnSeq: 1,
    sourceMaxSeq: 2,
    firstKeptSeq: 3,
    summaryText: "### 当前目标\n保持单向依赖并完成压缩 UI。",
    triggerKind: "manual",
    model: "claude-sonnet-4-5",
    tokensBefore: 48_200,
    tokensAfter: 11_400,
    readFiles: ["docs/architecture/adr/0025-context-management-and-compaction.md"],
    modifiedFiles: ["src/features/chat/ChatWorkspace.tsx"],
    focusPrompt: "保留 IPC 契约细节",
    createdAtMs: 1_700_000_002_000,
    ...override,
  };
}

describe("ChatWorkspace 上下文占用只读 Popover、压缩分界线与压缩运行态", () => {
  it("已知窗口准确态展示精确总量、单段窗口条与非零六模块估算分布（0 值隐藏，无来源徽章与弹窗压缩按钮）", async () => {
    const user = userEvent.setup({ delay: null });

    render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u1", role: "user", content: "检查代码", createdAtMs: 1_700_000_000_000 },
            {
              id: "a1",
              role: "assistant",
              content: "已完成检查",
              createdAtMs: 1_700_000_001_000,
              status: "completed",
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
          contextStatus: makeStatus({ appliedMicroPrune: true }),
        }}
      />,
    );

    const trigger = screen.getByRole("button", { name: /上下文\s*64%/ });
    expect(trigger).toHaveAttribute("title", "上下文占用 64,000 / 100,000 tokens");
    await user.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "上下文占用" });
    expect(within(dialog).getByText("64,000 / 100,000")).toBeInTheDocument();
    expect(within(dialog).getByText("64%")).toBeInTheDocument();
    expect(within(dialog).queryByText(/64\.0k/)).toBeNull();
    expect(within(dialog).getByText("自动压缩阈值")).toBeInTheDocument();
    expect(within(dialog).getByText("76,500")).toBeInTheDocument();
    expect(within(dialog).getByText("已对超长工具输出启用头尾软保护")).toBeInTheDocument();
    expect(within(dialog).getByText(/\/compact/)).toBeInTheDocument();

    // 展示非零六模块估算分布并隐藏 0 值模块（summaryTokens / mediaTokens 为 0）
    const breakdownSection = dialog.querySelector("[data-context-breakdown]") as HTMLElement;
    expect(breakdownSection).not.toBeNull();
    expect(within(breakdownSection).getByText("模块构成")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("估算占比")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("系统指令")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("4,000")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("6%")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("工具定义")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("10,000")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("16%")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("对话文本")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("30,000")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("47%")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("工具调用与输出")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("20,000")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("31%")).toBeInTheDocument();
    expect(within(breakdownSection).queryByText("压缩摘要")).toBeNull();
    expect(within(breakdownSection).queryByText("图片附件")).toBeNull();

    // 不显示来源标签与弹窗手动压缩表单
    expect(within(dialog).queryByText("精确")).toBeNull();
    expect(within(dialog).queryByText("估算")).toBeNull();
    expect(within(dialog).queryByText("对话历史")).toBeNull();
    expect(within(dialog).queryByLabelText("压缩保留重点")).toBeNull();
    expect(within(dialog).queryByRole("button", { name: "立即压缩上下文" })).toBeNull();

    // 按 Escape 关闭浮层后焦点归还触发按钮
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "上下文占用" })).toBeNull();
    expect(trigger).toHaveFocus();

    // 重新打开后点击关闭按钮同样收起并归还焦点
    await user.click(trigger);
    const reopened = screen.getByRole("dialog", { name: "上下文占用" });
    await user.click(within(reopened).getByRole("button", { name: "关闭上下文面板" }));
    expect(screen.queryByRole("dialog", { name: "上下文占用" })).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it("非精确态上下文状态（estimated / exact_plus_delta / usedTokens=0）彻底隐藏指标带上下文微项", () => {
    const cases: Array<ContextStatusDto | null> = [
      null,
      makeStatus({ usageSource: "estimated" }),
      makeStatus({ usageSource: "exact_plus_delta" }),
      makeStatus({ usageSource: "exact", usedTokens: 0 }),
    ];

    for (const status of cases) {
      render(
        <ChatWorkspace
          isDesktop
          onOpenSettings={vi.fn()}
          runtime={{ status: readyStatus, loading: false, error: null }}
          conversation={{
            messages: [
              { id: "u1", role: "user", content: "检查代码", createdAtMs: 1_700_000_000_000 },
              {
                id: "a1",
                role: "assistant",
                content: "已完成检查",
                createdAtMs: 1_700_000_001_000,
                status: "completed",
              },
            ],
            draft: EMPTY_COMPOSER_DRAFT,
            isStreaming: false,
            error: null,
            onDraftChange: vi.fn(),
            onSend: vi.fn(),
            onStop: vi.fn(),
          }}
          compaction={{ contextStatus: status }}
        />,
      );

      expect(screen.queryByRole("button", { name: /^上下文\s/ })).toBeNull();
      expect(screen.queryByRole("region", { name: "会话统计" })).toBeNull();
      cleanup();
    }
  });

  it("未知模型窗口（windowTokensKnown=false）不显示 /200k、窗口占比或阈值，但仍展示非零六模块估算构成", async () => {
    const user = userEvent.setup({ delay: null });

    render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u1", role: "user", content: "分析日志", createdAtMs: 1_700_000_000_000 },
            {
              id: "a1",
              role: "assistant",
              content: "分析完毕",
              createdAtMs: 1_700_000_001_000,
              status: "completed",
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
          contextStatus: makeStatus({
            usedTokens: 42_500,
            breakdown: {
              systemTokens: 2_500,
              toolsTokens: 8_000,
              summaryTokens: 5_000,
              conversationTokens: 17_000,
              toolIoTokens: 8_000,
              mediaTokens: 2_000,
            },
            windowTokens: 200_000,
            windowTokensKnown: false,
            autoCompactThresholdTokens: 153_000,
          }),
        }}
      />,
    );

    const trigger = screen.getByRole("button", { name: /上下文\s*42,500/ });
    expect(trigger).not.toHaveTextContent("%");
    expect(trigger.getAttribute("title")).toContain("42,500");
    expect(trigger.getAttribute("title")).not.toContain("200,000");

    await user.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "上下文占用" });
    expect(within(dialog).getByText("42,500 tokens")).toBeInTheDocument();
    expect(within(dialog).queryByText(/200,000/)).toBeNull();
    expect(within(dialog).queryByText("自动压缩阈值")).toBeNull();
    expect(within(dialog).getByText(/未对齐上下文窗口上限/)).toBeInTheDocument();

    const breakdownSection = dialog.querySelector("[data-context-breakdown]") as HTMLElement;
    expect(breakdownSection).not.toBeNull();
    expect(within(breakdownSection).getByText("系统指令")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("工具定义")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("压缩摘要")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("对话文本")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("工具调用与输出")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("图片附件")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("17,000")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("40%")).toBeInTheDocument();

    expect(within(dialog).getByText(/\/compact/)).toBeInTheDocument();
    expect(within(dialog).queryByRole("button", { name: "立即压缩上下文" })).toBeNull();
  });

  it("breakdown 六项全为 0 时省略模块构成区而保留顶部精确总量", async () => {
    const user = userEvent.setup({ delay: null });

    render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u1", role: "user", content: "测试", createdAtMs: 1_700_000_000_000 },
            {
              id: "a1",
              role: "assistant",
              content: "完成",
              createdAtMs: 1_700_000_001_000,
              status: "completed",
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
          contextStatus: makeStatus({
            usedTokens: 12_000,
            breakdown: {
              systemTokens: 0,
              toolsTokens: 0,
              summaryTokens: 0,
              conversationTokens: 0,
              toolIoTokens: 0,
              mediaTokens: 0,
            },
          }),
        }}
      />,
    );

    await user.click(screen.getByRole("button", { name: /上下文\s*12%/ }));
    const dialog = screen.getByRole("dialog", { name: "上下文占用" });
    expect(within(dialog).getByText("12,000 / 100,000")).toBeInTheDocument();
    expect(dialog.querySelector("[data-context-breakdown]")).toBeNull();
  });

  it("非破坏性压缩分界线默认收折，点击原位展开显示摘要正文、保留重点与涉及文件", async () => {
    const user = userEvent.setup({ delay: null });

    render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u1", role: "user", content: "第一轮提问", createdAtMs: 1_700_000_000_000 },
            {
              id: "a1",
              role: "assistant",
              content: "第一轮回答",
              createdAtMs: 1_700_000_001_000,
              status: "completed",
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
          items: [makeCompaction()],
        }}
      />,
    );

    const toggle = screen.getByRole("button", { name: /已压缩上下文.*48\.2k.*11\.4k.*手动/ });
    expect(toggle).toHaveAttribute("aria-expanded", "false");

    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.queryByText(/触发方式：/)).toBeNull();
    expect(screen.getByText("保持单向依赖并完成压缩 UI。")).toBeInTheDocument();
    expect(screen.getByText("保留 IPC 契约细节")).toBeInTheDocument();
    expect(screen.getByText("src/features/chat/ChatWorkspace.tsx")).toBeInTheDocument();
    expect(
      screen.getByText("docs/architecture/adr/0025-context-management-and-compaction.md"),
    ).toBeInTheDocument();
    expect(screen.queryByText(/费用：/)).toBeNull();
  });

  it("CompactionDivider 在存在 costMicroUsd 时展示摘要费用并同步计入 SessionMetricsBar", async () => {
    const user = userEvent.setup({ delay: null });

    render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u1", role: "user", content: "第一轮提问", createdAtMs: 1_700_000_000_000 },
            {
              id: "a1",
              role: "assistant",
              content: "第一轮回答",
              createdAtMs: 1_700_000_001_000,
              status: "completed",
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
          items: [makeCompaction({ id: "cmp-billed", costMicroUsd: 12_000 })],
        }}
      />,
    );

    const sessionBar = screen.getByRole("region", { name: "会话统计" });
    expect(sessionBar.querySelector("[data-session-cost]")).toHaveTextContent("费用 $0.012");

    const toggle = screen.getByRole("button", { name: /已压缩上下文.*48\.2k.*11\.4k.*手动/ });
    await user.click(toggle);
    const dividerCost = document.querySelector("[data-compaction-cost]") as HTMLElement;
    expect(dividerCost).toHaveTextContent("费用：$0.012");
    expect(dividerCost).toHaveAttribute("title", "摘要请求费用 $0.012");
  });

  it("手动压缩态切换停止按钮并支持 Escape 取消；流内超窗压缩显示应急阶段文案", async () => {
    const user = userEvent.setup({ delay: null });
    const onCancel = vi.fn();

    const { rerender } = render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u1", role: "user", content: "长对话", createdAtMs: 1_700_000_000_000 },
          ],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        compaction={{
          isManualCompacting: true,
          onCancel,
        }}
      />,
    );

    expect(screen.getByRole("status")).toHaveTextContent("正在压缩上下文…");
    const stopBtn = screen.getByRole("button", { name: "停止压缩" });
    await user.click(stopBtn);
    expect(onCancel).toHaveBeenCalledTimes(1);

    const textarea = screen.getByLabelText("输入消息");
    await user.click(textarea);
    await user.keyboard("{Escape}");
    expect(onCancel).toHaveBeenCalledTimes(2);

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u1", role: "user", content: "触发超窗", createdAtMs: 1_700_000_000_000 },
            { id: "a1", role: "assistant", content: "", status: "streaming" },
          ],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        compaction={{
          streamCompactingTrigger: "overflow_recovery",
        }}
      />,
    );

    expect(screen.getByRole("status")).toHaveTextContent("上下文超窗，正在应急压缩…");
  });

  it("ContextStatusPopover 切离对话页（active=false）自动关闭，返回（active=true）不自动弹开", async () => {
    const user = userEvent.setup({ delay: null });
    const baseProps = {
      isDesktop: true,
      onOpenSettings: vi.fn(),
      runtime: { status: readyStatus, loading: false, error: null },
      conversation: {
        messages: [
          { id: "u1", role: "user" as const, content: "检查代码", createdAtMs: 1_700_000_000_000 },
          {
            id: "a1",
            role: "assistant" as const,
            content: "已完成检查",
            createdAtMs: 1_700_000_001_000,
            status: "completed" as const,
          },
        ],
        draft: EMPTY_COMPOSER_DRAFT,
        isStreaming: false,
        error: null,
        onDraftChange: vi.fn(),
        onSend: vi.fn(),
        onStop: vi.fn(),
      },
      compaction: {
        contextStatus: makeStatus(),
      },
    };

    const { rerender } = render(<ChatWorkspace {...baseProps} active />);

    const trigger = screen.getByRole("button", { name: /上下文\s*64%/ });
    await user.click(trigger);
    expect(screen.getByRole("dialog", { name: "上下文占用" })).toBeVisible();

    // 切离对话页（例如进入设置页）：浮层立即关闭且 aria-expanded 归位。
    rerender(<ChatWorkspace {...baseProps} active={false} />);
    expect(screen.queryByRole("dialog", { name: "上下文占用" })).toBeNull();
    expect(screen.getByRole("button", { name: /上下文\s*64%/ })).toHaveAttribute(
      "aria-expanded",
      "false",
    );

    // 返回对话页：浮层保持关闭不自动弹开，手动再次点击可正常打开。
    rerender(<ChatWorkspace {...baseProps} active />);
    expect(screen.queryByRole("dialog", { name: "上下文占用" })).toBeNull();
    await user.click(screen.getByRole("button", { name: /上下文\s*64%/ }));
    expect(screen.getByRole("dialog", { name: "上下文占用" })).toBeVisible();
  });
});
