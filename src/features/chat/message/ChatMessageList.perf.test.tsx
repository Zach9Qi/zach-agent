import { render } from "@testing-library/react";
import type * as ReactMarkdownModule from "react-markdown";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { SessionCompactionDto } from "@/types/ipc-chat";
import type { ApprovalCardItem, ChatMessage, TimelineStep } from "@/types/ui-chat";

import type * as CompactionHelpersModule from "../compaction/compaction-helpers";
import type * as MarkdownContentModule from "../MarkdownContent";
import type * as StepGroupModule from "../timeline/StepGroup";
import type * as StepTimelineModule from "../timeline/StepTimeline";
import type * as UserMessageFooterModule from "./UserMessageFooter";

const renderCounts = {
  userFooterById: new Map<string, number>(),
  markdownByContent: new Map<string, number>(),
  markdownEngineByContent: new Map<string, number>(),
  timelineByFirstStepId: new Map<string, number>(),
  stepGroupById: new Map<string, number>(),
  compactionFormatCalls: 0,
};

function bump(map: Map<string, number>, key: string) {
  map.set(key, (map.get(key) ?? 0) + 1);
}

vi.mock("react-markdown", async (importOriginal) => {
  const actual = await importOriginal<typeof ReactMarkdownModule>();
  const ActualMarkdown = actual.default;
  return {
    ...actual,
    default(props: Parameters<typeof ActualMarkdown>[0]) {
      bump(renderCounts.markdownEngineByContent, String(props.children ?? ""));
      return <ActualMarkdown {...props} />;
    },
  };
});

vi.mock("./UserMessageFooter", async (importOriginal) => {
  const actual = await importOriginal<typeof UserMessageFooterModule>();
  return {
    ...actual,
    UserMessageFooter(props: UserMessageFooterModule.UserMessageFooterProps) {
      bump(renderCounts.userFooterById, props.message.id);
      return <actual.UserMessageFooter {...props} />;
    },
  };
});

vi.mock("../MarkdownContent", async (importOriginal) => {
  const actual = await importOriginal<typeof MarkdownContentModule>();
  const ActualMarkdownContent = actual.MarkdownContent;
  return {
    ...actual,
    MarkdownContent(props: MarkdownContentModule.MarkdownContentProps) {
      bump(renderCounts.markdownByContent, props.content);
      return <ActualMarkdownContent {...props} />;
    },
    __actualMarkdownContent: ActualMarkdownContent,
  };
});

vi.mock("../timeline/StepGroup", async (importOriginal) => {
  const actual = await importOriginal<typeof StepGroupModule>();
  const ActualStepGroup = actual.StepGroup;
  return {
    ...actual,
    StepGroup(props: StepGroupModule.StepGroupProps) {
      bump(renderCounts.stepGroupById, props.step.id);
      return <ActualStepGroup {...props} />;
    },
  };
});

vi.mock("../timeline/StepTimeline", async (importOriginal) => {
  const actual = await importOriginal<typeof StepTimelineModule>();
  const ActualStepTimeline = actual.StepTimeline;
  return {
    ...actual,
    StepTimeline(props: StepTimelineModule.StepTimelineProps) {
      const key = props.steps[0]?.id ?? "empty";
      bump(renderCounts.timelineByFirstStepId, key);
      return <ActualStepTimeline {...props} />;
    },
    __actualStepTimeline: ActualStepTimeline,
  };
});

vi.mock("../compaction/compaction-helpers", async (importOriginal) => {
  const actual = await importOriginal<typeof CompactionHelpersModule>();
  return {
    ...actual,
    formatCompactionTriggerLabel(kind: Parameters<typeof actual.formatCompactionTriggerLabel>[0]) {
      renderCounts.compactionFormatCalls += 1;
      return actual.formatCompactionTriggerLabel(kind);
    },
  };
});

import { ChatWorkspace } from "../ChatWorkspace";
import { EMPTY_COMPOSER_DRAFT, plainDraft } from "../composer/slash-commands";
import * as MarkdownModule from "../MarkdownContent";
import { readyStatus } from "../tests/chat-workspace-fixtures.test.helper";
import * as TimelineModule from "../timeline/StepTimeline";
import { ChatMessageList, type ChatMessageListProps } from "./ChatMessageList";

const ActualMarkdownContent = (
  MarkdownModule as typeof MarkdownModule & {
    __actualMarkdownContent: typeof MarkdownContentModule.MarkdownContent;
  }
).__actualMarkdownContent;

const ActualStepTimeline = (
  TimelineModule as typeof TimelineModule & {
    __actualStepTimeline: typeof StepTimelineModule.StepTimeline;
  }
).__actualStepTimeline;

beforeEach(() => {
  renderCounts.userFooterById.clear();
  renderCounts.markdownByContent.clear();
  renderCounts.markdownEngineByContent.clear();
  renderCounts.timelineByFirstStepId.clear();
  renderCounts.stepGroupById.clear();
  renderCounts.compactionFormatCalls = 0;
});

function buildBaseHistory(): {
  user1: ChatMessage;
  assistant1: ChatMessage;
  user2: ChatMessage;
  compaction1: SessionCompactionDto;
} {
  const user1: ChatMessage = {
    id: "u-history-1",
    role: "user",
    content: "请先分析仓库结构",
    createdAtMs: 1_733_100_000_000,
  };
  const assistant1: ChatMessage = {
    id: "a-history-1",
    role: "assistant",
    content: "历史回复正文",
    createdAtMs: 1_733_100_005_000,
    status: "completed",
    runId: "run-history-1",
    steps: [
      {
        id: "run-history-1:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        durationMs: 620,
        text: "历史回复正文",
        toolCalls: [],
        status: "completed",
      },
    ],
  };
  const user2: ChatMessage = {
    id: "u-current-2",
    role: "user",
    content: "继续优化前端流式渲染",
    createdAtMs: 1_733_100_020_000,
  };
  const compaction1: SessionCompactionDto = {
    id: "cmp-history-1",
    sessionId: "sess-1",
    anchorTurnSeq: 1,
    sourceMaxSeq: 2,
    firstKeptSeq: 3,
    summaryText: "压缩摘要",
    triggerKind: "manual",
    tokensBefore: 20_000,
    tokensAfter: 5_000,
    readFiles: [],
    modifiedFiles: [],
    createdAtMs: 1_733_100_010_000,
  };
  return { user1, assistant1, user2, compaction1 };
}

function makeStreamingAssistant(deltaText: string): ChatMessage {
  return {
    id: "a-stream-2",
    role: "assistant",
    content: deltaText,
    status: "streaming",
    runId: "run-stream-2",
    steps: [
      {
        id: "run-stream-2:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        text: deltaText,
        toolCalls: [],
        status: "running",
      },
    ],
  };
}

describe("ChatMessageList 流式渲染隔离与 memo 回归", () => {
  it("向末尾流式消息连续追加 chunk 及活跃轮审批变更时，前置已完成历史消息、Markdown、时间轴与压缩分界线零重渲染", () => {
    const { user1, assistant1, user2, compaction1 } = buildBaseHistory();
    const onResolveApproval = vi.fn();
    const onRequestRewind = vi.fn();
    const compactionSlice = {
      items: [compaction1],
      isManualCompacting: false,
      streamCompactingTrigger: null,
    };

    const baseProps: Omit<ChatMessageListProps, "messages" | "approvals" | "latestPendingKey"> = {
      isDesktop: true,
      isStreaming: true,
      sessionLoading: false,
      workspaceRoot: "C:\\work\\zach-agent",
      platform: "windows",
      chatError: null,
      timelineCarriesChatError: false,
      rewind: { busy: false, onRequest: onRequestRewind },
      compaction: compactionSlice,
      onResolveApproval,
    };

    const { rerender } = render(
      <ChatMessageList
        {...baseProps}
        messages={[user1, assistant1, user2, makeStreamingAssistant("第 1 段")]}
        approvals={[]}
        latestPendingKey={null}
      />,
    );

    expect(renderCounts.userFooterById.get("u-history-1")).toBe(1);
    expect(renderCounts.userFooterById.get("u-current-2")).toBe(1);
    expect(renderCounts.markdownByContent.get("历史回复正文")).toBe(1);
    expect(renderCounts.timelineByFirstStepId.get("run-history-1:step:0")).toBe(1);
    expect(renderCounts.compactionFormatCalls).toBe(1);
    expect(renderCounts.timelineByFirstStepId.get("run-stream-2:step:0")).toBe(1);

    // 连续追加 3 次流式 chunk，前置历史消息对象引用不变。
    for (const chunk of [
      "第 1 段，第 2 段",
      "第 1 段，第 2 段，第 3 段",
      "第 1 段，第 2 段，第 3 段，第 4 段",
    ]) {
      rerender(
        <ChatMessageList
          {...baseProps}
          messages={[user1, assistant1, user2, makeStreamingAssistant(chunk)]}
          approvals={[]}
          latestPendingKey={null}
        />,
      );
    }

    // 再为当前活跃流式轮追加一张审批卡（改变 approvals 与 latestPendingKey）。
    const activeApproval: ApprovalCardItem = {
      sessionId: "sess-1",
      runId: "run-stream-2",
      stepIndex: 0,
      toolUseId: "tu-stream-1",
      toolName: "exec",
      arguments: { command: "bun test" },
      reason: "需要人工确认",
      rememberOptions: [],
      status: "pending",
    };
    rerender(
      <ChatMessageList
        {...baseProps}
        messages={[user1, assistant1, user2, makeStreamingAssistant("等待审批中")]}
        approvals={[activeApproval]}
        latestPendingKey="run-stream-2:tu-stream-1"
      />,
    );

    // 前置历史消息（用户消息、助手消息的 MarkdownContent 与 StepTimeline）与压缩分界线渲染次数严格保持 1。
    expect(renderCounts.userFooterById.get("u-history-1")).toBe(1);
    expect(renderCounts.userFooterById.get("u-current-2")).toBe(1);
    expect(renderCounts.markdownByContent.get("历史回复正文")).toBe(1);
    expect(renderCounts.markdownEngineByContent.get("历史回复正文")).toBe(1);
    expect(renderCounts.timelineByFirstStepId.get("run-history-1:step:0")).toBe(1);
    expect(renderCounts.compactionFormatCalls).toBe(1);
    // 末尾活跃流式消息随每次 chunk 正常重渲染（初始 1 + 3 次 chunk + 1 次审批更新 = 5）。
    expect(renderCounts.timelineByFirstStepId.get("run-stream-2:step:0")).toBe(5);
  });

  it("MarkdownContent 与 StepTimeline 自身具备 React.memo，相同 props 下父级重渲染不触发内部重复解析", () => {
    const stableSteps: TimelineStep[] = [
      {
        id: "r-memo:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        durationMs: 300,
        text: "步骤说明",
        toolCalls: [],
        status: "completed",
      },
    ];
    const stableApprovals = new Map<string, readonly ApprovalCardItem[]>();
    const onResolve = vi.fn();

    function Parent({ tick }: { tick: number }) {
      return (
        <div data-tick={tick}>
          <ActualMarkdownContent content="稳定历史 Markdown 正文" />
          <ActualStepTimeline
            steps={stableSteps}
            summary="已完成 1 步"
            status="completed"
            approvalsByStepId={stableApprovals}
            onResolveApproval={onResolve}
          />
        </div>
      );
    }

    const { rerender } = render(<Parent tick={0} />);
    expect(renderCounts.markdownEngineByContent.get("稳定历史 Markdown 正文")).toBe(1);
    expect(renderCounts.stepGroupById.get("r-memo:step:0")).toBe(1);

    rerender(<Parent tick={1} />);
    rerender(<Parent tick={2} />);
    expect(renderCounts.markdownEngineByContent.get("稳定历史 Markdown 正文")).toBe(1);
    expect(renderCounts.stepGroupById.get("r-memo:step:0")).toBe(1);
  });

  it("ChatWorkspace 输入框草稿变化时，历史消息列表整体受 memo 保护零无谓重渲染", () => {
    const { user1, assistant1 } = buildBaseHistory();
    const messages: ChatMessage[] = [user1, assistant1];
    const onOpenSettings = vi.fn();
    const onDraftChange = vi.fn();
    const onSend = vi.fn();
    const onStop = vi.fn();

    const { rerender } = render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={onOpenSettings}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages,
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange,
          onSend,
          onStop,
        }}
      />,
    );

    expect(renderCounts.userFooterById.get("u-history-1")).toBe(1);
    expect(renderCounts.markdownByContent.get("历史回复正文")).toBe(1);
    expect(renderCounts.timelineByFirstStepId.get("run-history-1:step:0")).toBe(1);

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={onOpenSettings}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages,
          draft: plainDraft("正在输入下一条提问…"),
          isStreaming: false,
          error: null,
          onDraftChange,
          onSend,
          onStop,
        }}
      />,
    );

    expect(renderCounts.userFooterById.get("u-history-1")).toBe(1);
    expect(renderCounts.markdownByContent.get("历史回复正文")).toBe(1);
    expect(renderCounts.timelineByFirstStepId.get("run-history-1:step:0")).toBe(1);
  });
});
