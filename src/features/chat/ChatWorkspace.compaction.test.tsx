import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ComponentProps } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ContextStatusDto, SessionCompactionDto } from "@/types/ipc-chat";

import { ChatWorkspace } from "./ChatWorkspace";
import { EMPTY_COMPOSER_DRAFT } from "./composer/slash-commands";
import { readyStatus } from "./tests/chat-workspace-fixtures.test.helper";

afterEach(cleanup);

function makeStatus(override?: Partial<ContextStatusDto>): ContextStatusDto {
  return {
    usedTokens: 64_000,
    breakdown: { systemTokens: 4_000, toolsTokens: 10_000, summaryTokens: 0, conversationTokens: 30_000, toolIoTokens: 20_000, mediaTokens: 0 },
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

const DEFAULT_MESSAGES = [
  { id: "u1", role: "user" as const, content: "检查代码", createdAtMs: 1_700_000_000_000 },
  { id: "a1", role: "assistant" as const, content: "已完成检查", createdAtMs: 1_700_000_001_000, status: "completed" as const },
];

function makeProps(opts?: {
  active?: boolean;
  isStreaming?: boolean;
  messages?: ComponentProps<typeof ChatWorkspace>["conversation"]["messages"];
  compaction?: ComponentProps<typeof ChatWorkspace>["compaction"];
}): ComponentProps<typeof ChatWorkspace> {
  return {
    isDesktop: true,
    onOpenSettings: vi.fn(),
    runtime: { status: readyStatus, loading: false, error: null },
    conversation: {
      messages: opts?.messages ?? DEFAULT_MESSAGES,
      draft: EMPTY_COMPOSER_DRAFT,
      isStreaming: opts?.isStreaming ?? false,
      error: null,
      onDraftChange: vi.fn(),
      onSend: vi.fn(),
      onStop: vi.fn(),
    },
    ...(opts?.active !== undefined ? { active: opts.active } : {}),
    ...(opts?.compaction !== undefined ? { compaction: opts.compaction } : {}),
  };
}

describe("ChatWorkspace 上下文占用只读 Popover、压缩分界线与压缩运行态", () => {
  it("已知窗口准确态展示精确总量与非零模块估算分布，关闭浮层后焦点归还触发按钮", async () => {
    const user = userEvent.setup({ delay: null });
    render(<ChatWorkspace {...makeProps({ compaction: { contextStatus: makeStatus({ appliedMicroPrune: true }) } })} />);

    const trigger = screen.getByRole("button", { name: /上下文\s*64%/ });
    expect(trigger).toHaveAttribute("title", "上下文占用 64,000 / 100,000 tokens");
    await user.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "上下文占用" });
    expect(within(dialog).getByText("64,000 / 100,000")).toBeInTheDocument();
    expect(within(dialog).getByText("自动压缩阈值")).toBeInTheDocument();
    expect(within(dialog).getByText("76,500")).toBeInTheDocument();
    expect(within(dialog).getByText("已对超长工具输出启用头尾软保护")).toBeInTheDocument();

    const breakdownSection = within(dialog).getByText("模块构成").parentElement?.parentElement as HTMLElement;
    expect(within(breakdownSection).getByText("系统指令")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("4,000")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("对话文本")).toBeInTheDocument();
    expect(within(breakdownSection).getByText("30,000")).toBeInTheDocument();
    expect(within(breakdownSection).queryByText("压缩摘要")).toBeNull();
    expect(within(breakdownSection).queryByText("图片附件")).toBeNull();

    expect(within(dialog).queryByLabelText("压缩保留重点")).toBeNull();
    expect(within(dialog).queryByRole("button", { name: "立即压缩上下文" })).toBeNull();

    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "上下文占用" })).toBeNull();
    expect(trigger).toHaveFocus();

    await user.click(trigger);
    await user.click(within(screen.getByRole("dialog", { name: "上下文占用" })).getByRole("button", { name: "关闭上下文面板" }));
    expect(trigger).toHaveFocus();
  });

  it("非精确态上下文状态彻底隐藏微项；未知模型窗口省略 /200k 仍展示六模块估算；全 0 时省略构成区", async () => {
    const user = userEvent.setup({ delay: null });
    for (const status of [null, makeStatus({ usageSource: "estimated" }), makeStatus({ usageSource: "exact_plus_delta" }), makeStatus({ usageSource: "exact", usedTokens: 0 })]) {
      render(<ChatWorkspace {...makeProps({ compaction: { contextStatus: status } })} />);
      expect(screen.queryByRole("button", { name: /^上下文\s/ })).toBeNull();
      expect(screen.queryByRole("region", { name: "会话统计" })).toBeNull();
      cleanup();
    }

    const { rerender } = render(
      <ChatWorkspace
        {...makeProps({
          compaction: {
            contextStatus: makeStatus({
              usedTokens: 42_500,
              breakdown: { systemTokens: 2_500, toolsTokens: 8_000, summaryTokens: 5_000, conversationTokens: 17_000, toolIoTokens: 8_000, mediaTokens: 2_000 },
              windowTokens: 200_000,
              windowTokensKnown: false,
            }),
          },
        })}
      />,
    );
    const trigger = screen.getByRole("button", { name: /上下文\s*42,500/ });
    expect(trigger).not.toHaveTextContent("%");
    expect(trigger.getAttribute("title")).not.toContain("200,000");

    await user.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "上下文占用" });
    expect(within(dialog).getByText("42,500 tokens")).toBeInTheDocument();
    expect(within(dialog).queryByText("自动压缩阈值")).toBeNull();
    expect(within(dialog).getByText("压缩摘要")).toBeInTheDocument();
    expect(within(dialog).getByText("图片附件")).toBeInTheDocument();

    rerender(
      <ChatWorkspace
        {...makeProps({
          compaction: {
            contextStatus: makeStatus({
              usedTokens: 12_000,
              breakdown: { systemTokens: 0, toolsTokens: 0, summaryTokens: 0, conversationTokens: 0, toolIoTokens: 0, mediaTokens: 0 },
            }),
          },
        })}
      />,
    );
    expect(within(screen.getByRole("dialog", { name: "上下文占用" })).queryByText("模块构成")).toBeNull();
  });

  it("非破坏性压缩分界线展开详情，并同步展示摘要费用至 SessionMetricsBar", async () => {
    const user = userEvent.setup({ delay: null });
    const { rerender } = render(<ChatWorkspace {...makeProps({ compaction: { items: [makeCompaction()] } })} />);

    const toggle = screen.getByRole("button", { name: /已压缩上下文.*48\.2k.*11\.4k.*手动/ });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText(/费用：/)).toBeNull();

    await user.click(toggle);
    expect(screen.getByText(/保持单向依赖并完成压缩 UI/)).toBeInTheDocument();
    expect(screen.getByText("docs/architecture/adr/0025-context-management-and-compaction.md")).toBeInTheDocument();

    rerender(<ChatWorkspace {...makeProps({ compaction: { items: [makeCompaction({ id: "cmp-billed", costMicroUsd: 12_000 })] } })} />);
    expect(
      within(screen.getByRole("region", { name: "会话统计" })).getByTitle("本会话累计费用 $0.012（统计 1 次压缩）"),
    ).toHaveTextContent("费用 $0.012");
    const dividerCost = screen.getByTitle("摘要请求费用 $0.012");
    expect(dividerCost).toHaveTextContent("费用：$0.012");
  });

  it("手动压缩支持停止按钮与 Escape 取消，流内超窗展示应急文案；切离对话页自动关闭浮层", async () => {
    const user = userEvent.setup({ delay: null });
    const onCancel = vi.fn();
    const { rerender } = render(
      <ChatWorkspace {...makeProps({ messages: [{ id: "u1", role: "user", content: "长对话" }], compaction: { isManualCompacting: true, onCancel } })} />,
    );
    expect(screen.getByRole("status")).toHaveTextContent("正在压缩上下文…");
    await user.click(screen.getByRole("button", { name: "停止压缩" }));
    await user.click(screen.getByLabelText("输入消息"));
    await user.keyboard("{Escape}");
    expect(onCancel).toHaveBeenCalledTimes(2);

    rerender(
      <ChatWorkspace
        {...makeProps({
          isStreaming: true,
          messages: [{ id: "u1", role: "user", content: "超窗" }, { id: "a1", role: "assistant", content: "", status: "streaming" }],
          compaction: { streamCompactingTrigger: "overflow_recovery" },
        })}
      />,
    );
    expect(screen.getByRole("status")).toHaveTextContent("上下文超窗，正在应急压缩…");

    const baseProps = makeProps({ compaction: { contextStatus: makeStatus() } });
    rerender(<ChatWorkspace {...baseProps} active />);
    await user.click(screen.getByRole("button", { name: /上下文\s*64%/ }));
    expect(screen.getByRole("dialog", { name: "上下文占用" })).toBeVisible();
    rerender(<ChatWorkspace {...baseProps} active={false} />);
    expect(screen.queryByRole("dialog", { name: "上下文占用" })).toBeNull();
    rerender(<ChatWorkspace {...baseProps} active />);
    expect(screen.queryByRole("dialog", { name: "上下文占用" })).toBeNull();
  });
});
