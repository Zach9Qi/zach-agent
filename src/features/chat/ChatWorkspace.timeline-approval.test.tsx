import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem, ChatMessage, TimelineToolCall } from "@/types/ui-chat";

import { ChatWorkspace } from "./ChatWorkspace";
import { EMPTY_COMPOSER_DRAFT } from "./composer/slash-commands";
import { readyStatus, renderWorkspace } from "./tests/chat-workspace-fixtures.test.helper";

const approval = (overrides: Partial<ApprovalCardItem> = {}): ApprovalCardItem => ({
  sessionId: "sess-1",
  runId: "run-1",
  stepIndex: 0,
  toolUseId: "tu-1",
  toolName: "exec",
  arguments: { command: "cargo test" },
  reason: "需确认",
  rememberOptions: [],
  status: "pending",
  ...overrides,
});

describe("ChatWorkspace 步骤时间轴、审批卡归属路由与错误收口", () => {
  it("T-036 审批卡按 (runId, stepIndex) 精确归步嵌入，同轮无匹配步兜底、跨轮走 orphan，仅最新 pending 获焦", async () => {
    renderWorkspace({
      isStreaming: true,
      messages: [
        { id: "u-app", role: "user", content: "执行多步检查" },
        {
          id: "a-app",
          role: "assistant",
          content: "",
          status: "streaming",
          runId: "run-2",
          steps: [
            { id: "run-1:step:0", stepIndex: 0, toolCalls: [], status: "failed", error: "首次失败" },
            {
              id: "run-2:step:1",
              stepIndex: 1,
              toolCalls: [{ toolUseId: "tu-in-step", toolName: "exec", arguments: { command: "cargo test" }, status: "running" }],
              status: "running",
            },
          ],
        },
      ],
      approvals: [
        approval({ runId: "run-2", stepIndex: 1, toolUseId: "tu-in-step", reason: "步骤内审批" }),
        approval({ runId: "run-2", stepIndex: 0, toolUseId: "tu-turn-fallback", toolName: "read", arguments: { path: "/etc/hosts" }, reason: "同轮尚未建步兜底" }),
        approval({ runId: "run-orphan", stepIndex: 0, toolUseId: "tu-orphan", toolName: "write", arguments: { path: "/tmp/a.txt" }, reason: "跨轮孤立审批" }),
      ],
    });

    const article = screen.getByRole("article");
    const stepList = within(article).queryByRole("list", { name: "执行步骤" });
    const turnFallbackCard = within(article).getByRole("group", { name: "请求读取文件" });
    expect(within(turnFallbackCard).queryByRole("button", { name: /^本会话允许/ })).toBeNull();
    expect(stepList).toBeNull();

    const orphanCard = screen.getByRole("group", { name: "请求写入文件" });
    expect(orphanCard.closest("article")).toBeNull();
    expect(within(orphanCard).getByRole("button", { name: "拒绝" })).toHaveFocus();
    expect(within(within(article).getByRole("group", { name: "请求执行终端命令" })).getByRole("button", { name: "拒绝" })).not.toHaveFocus();

    // 切入按步视图验证：第 2 步 (run-2:step:1) 吸附 tu-in-step，第 1 步 (run-1:step:0) 不错绑 run-2 的卡。
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }), { delay: null });
    const stepOld = screen.getByRole("button", { name: /^第 1 步/ }).closest("li") as HTMLElement;
    const stepNew = screen.getByRole("button", { name: /^第 2 步/ }).closest("li") as HTMLElement;
    expect(within(stepNew).getByRole("group", { name: "请求执行终端命令" })).toBeInTheDocument();
    expect(within(stepOld).queryByRole("group", { name: "请求读取文件" })).toBeNull();
  });

  it("T-051 透传 workspaceRoot 还原 find 路径，审批通过后退场并恢复输入舱默认占位", () => {
    const stepMsg: ChatMessage = {
      id: "a-ws",
      role: "assistant",
      content: "",
      status: "streaming",
      runId: "run-ws",
      steps: [{ id: "run-ws:step:0", stepIndex: 0, toolCalls: [{ toolUseId: "tu-list", toolName: "find", arguments: { path: "." }, status: "running" }], status: "running" }],
    };
    const pendingCard = approval({ runId: "run-ws", toolUseId: "tu-list", toolName: "find", arguments: { path: "." }, reason: "" });

    const { rerender } = renderWorkspace({
      isStreaming: true,
      workspaceRoot: "C:\\work\\zach-agent",
      messages: [{ id: "u-ws", role: "user", content: "看看根目录" }, stepMsg],
      approvals: [pendingCard],
    });
    const card = screen.getByRole("group", { name: "请求查找工作区文件" });
    expect(card.querySelector("pre")).toHaveTextContent("C:\\work\\zach-agent");
    expect(screen.getByLabelText("输入消息")).toHaveAttribute("aria-placeholder", "请先处理上方审批请求");

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{ messages: [{ id: "u-ws", role: "user", content: "看看根目录" }, stepMsg], draft: EMPTY_COMPOSER_DRAFT, isStreaming: true, error: null, onDraftChange: vi.fn(), onSend: vi.fn(), onStop: vi.fn() }}
        workspace={{ root: "C:\\work\\zach-agent" }}
        approvals={{ items: [{ ...pendingCard, status: "approved", submittedDecision: { kind: "approve_once" } }] }}
      />,
    );
    expect(screen.getByLabelText("输入消息")).toHaveAttribute("aria-placeholder", "输入消息…");
    expect(screen.queryByRole("group")).toBeNull();
  });

  it("兜底与孤立审批卡退场规则：approved 不留占位，空会话孤立 approved 维持空态，孤立 denied 收敛为状态行", () => {
    const base = approval({ runId: "run-fb", toolUseId: "tu-fb-approved", toolName: "find", arguments: { path: "." }, reason: "", status: "approved", submittedDecision: { kind: "approve_once" } });
    const emptySteps: ChatMessage = { id: "a-e", role: "assistant", content: "", status: "streaming", runId: "run-fb", steps: [] };
    const { rerender } = renderWorkspace({
      isStreaming: true,
      workspaceRoot: "C:\\work\\zach-agent",
      messages: [{ id: "u-fb", role: "user", content: "检查环境" }, emptySteps],
      approvals: [base],
    });
    expect(screen.queryByRole("group")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("等待模型响应");

    const baseProps = (approvals: ApprovalCardItem[], scroll?: { showToBottom: boolean }) => ({
      isDesktop: true,
      onOpenSettings: vi.fn(),
      runtime: { status: readyStatus, loading: false, error: null },
      conversation: { messages: [], draft: EMPTY_COMPOSER_DRAFT, isStreaming: false, error: null, onDraftChange: vi.fn(), onSend: vi.fn(), onStop: vi.fn() },
      workspace: { root: "C:\\work\\zach-agent" },
      approvals: { items: approvals },
      ...(scroll ? { scroll } : {}),
    });

    rerender(<ChatWorkspace {...baseProps([{ ...base, runId: "run-orphan" }], { showToBottom: true })} />);
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    expect(screen.queryByRole("group")).toBeNull();
    expect(screen.queryByRole("button", { name: "回到底部" })).toBeNull();

    rerender(<ChatWorkspace {...baseProps([{ ...base, runId: "run-orphan", toolUseId: "tu-orphan-denied", status: "denied", resolvedReason: "用户拒绝" }])} />);
    const orphanDenied = screen.getByRole("status");
    expect(within(orphanDenied).queryAllByRole("button")).toHaveLength(0);
    expect(orphanDenied).toHaveTextContent("已拒绝：用户拒绝");

    // 全部步骤已 completed 但消息终态为 max_steps_exceeded 时，外层时间轴仍必须保持展开（约束 status 透传）。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u-max", role: "user", content: "多步上限" },
            { id: "a-max", role: "assistant", content: "未完成收尾", status: "max_steps_exceeded", runId: "run-max", steps: [{ id: "run-max:step:0", stepIndex: 0, text: "步1", toolCalls: [], status: "completed" }] },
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
    expect(screen.getByRole("button", { name: /^已达步数上限 1 步/ })).toHaveAttribute("aria-expanded", "true");
  });

  it("含报错工具的失败步：同文多行错误单处展示；exec 退出码与拒绝审批不吞掉输入舱步级错误横幅", () => {
    const multiLine = "第一行错误原因\n第二行完整细节";
    const { rerender } = renderWorkspace({
      messages: [
        { id: "u-err-1", role: "user", content: "写文件" },
        {
          id: "a-err-1",
          role: "assistant",
          content: "",
          status: "failed",
          runId: "run-err-1",
          steps: [{
            id: "run-err-1:step:0",
            stepIndex: 0,
            status: "failed",
            error: multiLine,
            toolCalls: [{ toolUseId: "tu-m", toolName: "write", arguments: { path: "out.txt" }, status: "error", output: { content: [{ type: "text", text: multiLine }], isError: true } }],
          }],
        },
      ],
      chatError: { code: "PROVIDER_ERROR", message: multiLine, retryable: false },
    });
    expect(screen.getByRole("alert")).toHaveTextContent("第一行错误原因");
    expect(screen.getByRole("alert")).toHaveTextContent("第二行完整细节");
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(screen.queryByText(/模型服务请求失败/)).toBeNull();

    const makeFailWorkspace = (tool: TimelineToolCall, approvals: ApprovalCardItem[] = []) => (
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u-err", role: "user", content: "运行" },
            { id: "a-err", role: "assistant", content: "", status: "failed", runId: "run-err", steps: [{ id: "run-err:step:0", stepIndex: 0, status: "failed", error: "上游返回 503", toolCalls: [tool] }] },
          ],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        approvals={{ items: approvals }}
      />
    );

    rerender(makeFailWorkspace({ toolUseId: "tu-t", toolName: "exec", arguments: { command: "curl api" }, status: "error", output: { content: [{ type: "text", text: "exit 1\n上游返回 503" }], isError: true } }));
    expect(within(screen.getByRole("button", { name: /^运行 curl api/ })).getByText("退出码 1")).toBeVisible();
    expect(screen.getByRole("alert")).toHaveTextContent("模型服务请求失败（可重试）：上游返回 503");

    rerender(
      makeFailWorkspace(
        { toolUseId: "tu-d", toolName: "write", arguments: { path: "a.txt" }, status: "error" },
        [approval({ runId: "run-err", toolUseId: "tu-d", toolName: "write", arguments: { path: "a.txt" }, status: "denied", resolvedReason: "用户拒绝" })],
      ),
    );
    expect(screen.getByText("已拒绝：用户拒绝")).toBeVisible();
    expect(screen.getByRole("alert")).toHaveTextContent("模型服务请求失败（可重试）：上游返回 503");
  });

  it("多待审卡动态追加、裁决与流式刷新期间：始终仅最新 pending 获焦，回落准确且不抢夺手动焦点", async () => {
    const user = userEvent.setup({ delay: null });
    const card1 = approval({ runId: "run-mf", toolUseId: "tu-f1", arguments: { command: "git status" }, reason: "命令需确认" });
    const card2 = approval({ runId: "run-mf", toolUseId: "tu-f2", toolName: "write", arguments: { path: "notes.txt", content: "hello" }, reason: "写入需确认" });

    const buildWorkspace = (approvals: readonly ApprovalCardItem[], text = "") => (
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "u-mf", role: "user", content: "两步操作" },
            {
              id: "a-mf",
              role: "assistant",
              content: text,
              status: "streaming",
              runId: "run-mf",
              steps: [{
                id: "run-mf:step:0",
                stepIndex: 0,
                text,
                toolCalls: [
                  { toolUseId: "tu-f1", toolName: "exec", arguments: { command: "git status" }, status: "running" },
                  { toolUseId: "tu-f2", toolName: "write", arguments: { path: "notes.txt", content: "hello" }, status: "running" },
                ],
                status: "running",
              }],
            },
          ],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        approvals={{ items: approvals, onResolve: vi.fn() }}
      />
    );

    const { rerender } = renderWorkspace({
      isStreaming: true,
      messages: buildWorkspace([card1]).props.conversation.messages,
      approvals: [card1],
      onResolveApproval: vi.fn(),
    });
    const card1El = () => screen.getByRole("group", { name: "请求执行终端命令" });
    expect(within(card1El()).getByRole("button", { name: "拒绝" })).toHaveFocus();

    rerender(buildWorkspace([card1, card2]));
    const card2El = screen.getByRole("group", { name: "请求写入文件" });
    expect(within(card1El()).getByRole("button", { name: "拒绝" })).not.toHaveFocus();
    expect(within(card2El).getByRole("button", { name: "拒绝" })).toHaveFocus();

    const composer = screen.getByLabelText("输入消息");
    await user.click(composer);
    rerender(buildWorkspace([card1, card2], "流式状态补充"));
    expect(composer).toHaveFocus();

    rerender(buildWorkspace([card1, { ...card2, status: "submitting" }], "流式状态补充"));
    expect(within(card1El()).getByRole("button", { name: "拒绝" })).toHaveFocus();

    rerender(buildWorkspace([card1], "流式状态补充"));
    expect(screen.queryByRole("group", { name: "请求写入文件" })).toBeNull();
    expect(within(card1El()).getByRole("button", { name: "拒绝" })).toHaveFocus();
  });
});
