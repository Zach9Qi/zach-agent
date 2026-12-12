import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem, ChatMessage } from "@/types/ui-chat";

import { ChatWorkspace } from "./ChatWorkspace";
import { readyStatus, renderWorkspace } from "./tests/chat-workspace-fixtures.test.helper";

describe("ChatWorkspace 步骤时间轴联动、审批卡归步与错误收口", () => {
  it("流内审批卡渲染在对应助手轮次内，且仅最新待审卡拿默认焦点", () => {
    renderWorkspace({
      isStreaming: true,
      messages: [
        { id: "u1", role: "user", content: "运行命令" },
        { id: "a1", role: "assistant", content: "", status: "streaming", runId: "run-1" },
      ],
      approvals: [
        {
          sessionId: "sess-1",
          runId: "run-1",
          stepIndex: 0,
          toolUseId: "tu-1",
          toolName: "exec",
          arguments: { command: "git status" },
          reason: "需确认",
          rememberOptions: [],
          status: "pending",
        },
        {
          sessionId: "sess-1",
          runId: "run-1",
          stepIndex: 0,
          toolUseId: "tu-2",
          toolName: "read",
          arguments: { path: "/etc/hosts" },
          reason: "越界读取",
          rememberOptions: [],
          status: "pending",
        },
      ],
    });

    const article = screen.getByLabelText("对话记录").querySelector("article");
    expect(article).not.toBeNull();
    const denyButtons = within(article as HTMLElement).getAllByRole("button", { name: "拒绝" });
    expect(denyButtons).toHaveLength(2);
    expect(denyButtons[0]).not.toHaveFocus();
    expect(denyButtons[1]).toHaveFocus();
  });


  it("T-036 单步简单纯文本问答保留顶部单行指标条与底部干净正文，点开仅见模型/Token 详情不重复正文", async () => {
    renderWorkspace({
      messages: [
        { id: "u-simple", role: "user", content: "你好" },
        {
          id: "a-simple",
          role: "assistant",
          content: "你好，有什么可以帮你的？",
          status: "completed",
          usage: { inputTokens: 80, outputTokens: 40 },
          steps: [
            {
              id: "r-simple:step:0",
              stepIndex: 0,
              model: "claude-sonnet-4-5",
              durationMs: 800,
              stopReason: { kind: "end_turn" },
              usage: { inputTokens: 80, outputTokens: 40 },
              text: "你好，有什么可以帮你的？",
              toolCalls: [],
              status: "completed",
            },
          ],
        },
      ],
    });

    const summary = screen.getByRole("button", { name: "已完成 1 步 800ms ↑80 ↓40" });
    expect(summary).toHaveAttribute("aria-expanded", "false");
    expect(screen.getAllByText("你好，有什么可以帮你的？")).toHaveLength(1);

    await userEvent.click(summary);
    // 单步完成态点开外层即展开该步，仅见模型响应行（不重复步头已展示的模型名），绝不重复渲染正文。
    expect(screen.getByRole("button", { name: "第 1 步 claude-sonnet-4-5 800ms ↑80 ↓40" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(screen.getByRole("button", { name: "模型响应" })).toBeVisible();
    expect(screen.getAllByText("你好，有什么可以帮你的？")).toHaveLength(1);
  });

  it("T-038 流式审批挂起期间切至按步视图可查看 model_finished 刷新的上游模型、TTFT、tok/s 与 ↑/↓ Token", async () => {
    renderWorkspace({
      isStreaming: true,
      messages: [
        { id: "u-live", role: "user", content: "运行测试" },
        {
          id: "a-live",
          role: "assistant",
          content: "",
          status: "streaming",
          runId: "run-live-metrics",
          steps: [
            {
              id: "run-live-metrics:step:0",
              stepIndex: 0,
              model: "claude-sonnet-4-5-20250929",
              firstTokenMs: 320,
              modelDurationMs: 1320,
              usage: { inputTokens: 1500, outputTokens: 80 },
              stopReason: { kind: "tool_use" },
              toolCalls: [
                {
                  toolUseId: "tu-approval",
                  toolName: "exec",
                  arguments: { command: "cargo test" },
                  status: "running",
                },
              ],
              status: "running",
            },
          ],
        },
      ],
      approvals: [
        {
          sessionId: "sess-1",
          runId: "run-live-metrics",
          stepIndex: 0,
          toolUseId: "tu-approval",
          toolName: "exec",
          arguments: { command: "cargo test" },
          reason: "执行测试命令需确认",
          rememberOptions: [],
          status: "pending",
        },
      ],
    });

    expect(screen.getByRole("status")).toHaveTextContent("等待审批");
    // 运行中默认过程叙事流：审批卡直接可见且聚焦“拒绝”，输入舱切为审批等待态。
    expect(screen.getByRole("button", { name: "拒绝" })).toHaveFocus();
    expect(screen.getByLabelText("输入消息")).toHaveAttribute("placeholder", "请先处理上方审批请求");
    expect(screen.getByRole("button", { name: "停止生成" })).toBeEnabled();

    // 审批挂起期间允许通过顶部轻量切换按钮切入按步视图核查模型与指标，且切换后审批卡仍锁定展开并聚焦“拒绝”。
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const stepButton = screen.getByRole("button", {
      name: "第 1 步 claude-sonnet-4-5-20250929 首字 320ms 80.0 tok/s ↑1.5k ↓80",
    });
    expect(stepButton).toBeVisible();
    expect(stepButton).toHaveAttribute("aria-disabled", "true");
    expect(stepButton.querySelector(".animate-breathe")).toBeNull();
    expect(screen.getByRole("button", { name: "拒绝" })).toHaveFocus();
  });

  it("T-040 流式无步骤与首字前阶段显示“等待模型响应”，存在 Anthropic liveUsage 仅显示上行无 ↓0", () => {
    const { rerender } = renderWorkspace({
      isStreaming: true,
      messages: [
        { id: "u-wait", role: "user", content: "分析项目" },
        { id: "a-wait", role: "assistant", content: "", status: "streaming", isThinking: false },
      ],
    });
    expect(screen.getByRole("status")).toHaveTextContent("等待模型响应");

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-wait", role: "user", content: "分析项目" },
                    {
                      id: "a-wait",
                      role: "assistant",
                      content: "",
                      status: "streaming",
                      runId: "run-w",
                      steps: [
                        {
                          id: "run-w:step:0",
                          stepIndex: 0,
                          model: "claude-sonnet-4-5-20250929",
                          startedAtMs: Date.now(),
                          liveUsage: { inputTokens: 1500, cacheReadTokens: 1000 },
                          toolCalls: [],
                          status: "running",
                        },
                      ],
                    },
                  ],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    const status = screen.getByRole("status");
    expect(status).toHaveTextContent("等待模型响应");
    expect(status).toHaveTextContent("↑1.5k");
    expect(status.querySelector('[data-token-direction="output"]')).toBeNull();
  });

  it("T-036 审批卡按 (runId, stepIndex) 精确归步嵌入、绝不跨 runId 错绑，无匹配步走同轮兜底，跨轮走 orphanApprovals", async () => {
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
            // 同回合旧运行残留步骤 run-1:step:0，绝不得吸附 run-2 的 stepIndex=0 审批卡。
            { id: "run-1:step:0", stepIndex: 0, toolCalls: [], status: "failed", error: "首次失败" },
            {
              id: "run-2:step:1",
              stepIndex: 1,
              toolCalls: [
                {
                  toolUseId: "tu-in-step",
                  toolName: "exec",
                  arguments: { command: "cargo test" },
                  status: "running",
                },
              ],
              status: "running",
            },
          ],
        },
      ],
      approvals: [
        {
          sessionId: "sess-1",
          runId: "run-2",
          stepIndex: 1,
          toolUseId: "tu-in-step",
          toolName: "exec",
          arguments: { command: "cargo test" },
          reason: "步骤内审批",
          rememberOptions: [],
          status: "pending",
        },
        {
          sessionId: "sess-1",
          runId: "run-2",
          stepIndex: 0,
          toolUseId: "tu-turn-fallback",
          toolName: "read",
          arguments: { path: "/etc/hosts" },
          reason: "同轮尚未建步兜底",
          rememberOptions: [],
          status: "pending",
        },
        {
          sessionId: "sess-1",
          runId: "run-orphan",
          stepIndex: 0,
          toolUseId: "tu-orphan",
          toolName: "write",
          arguments: { path: "/tmp/a.txt" },
          reason: "跨轮孤立审批",
          rememberOptions: [],
          status: "pending",
        },
      ],
    });

    // 同轮无匹配步审批卡落在同 article 内、但在 StepTimeline 外；跨轮卡落在 article 外的 orphanApprovals。
    const article = document.querySelector('[data-message-role="assistant"]') as HTMLElement;
    const turnFallbackCard = article.querySelector('[data-approval-card="tu-turn-fallback"]') as HTMLElement;
    expect(turnFallbackCard).not.toBeNull();
    expect(turnFallbackCard.closest("[data-step-timeline]")).toBeNull();
    expect(within(turnFallbackCard).queryByRole("button", { name: /^本会话允许/ })).toBeNull();

    const orphanCard = document.querySelector('[data-approval-card="tu-orphan"]') as HTMLElement;
    expect(orphanCard).not.toBeNull();
    expect(orphanCard.closest('[data-message-role="assistant"]')).toBeNull();
    // 全局多卡并存时，仅最新一张 pending 卡（orphanCard）获得默认焦点“拒绝”。
    expect(within(orphanCard).getByRole("button", { name: "拒绝" })).toHaveFocus();
    // 默认过程叙事流中 tu-in-step 紧贴工具行在时间轴内渲染。
    expect(
      article.querySelector('[data-step-timeline] [data-approval-card="tu-in-step"]'),
    ).not.toBeNull();

    // 切入按步视图进一步验证精确归步：run-2:step:1 吸附 tu-in-step，run-1:step:0 绝不吸附 run-2 的 step 0 卡。
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const stepOld = document.querySelector('[data-timeline-step="run-1:step:0"]') as HTMLElement;
    const stepNew = document.querySelector('[data-timeline-step="run-2:step:1"]') as HTMLElement;
    expect(stepNew.querySelector('[data-approval-card="tu-in-step"]')).not.toBeNull();
    expect(stepOld.querySelector('[data-approval-card="tu-turn-fallback"]')).toBeNull();
    expect(within(stepNew).getByRole("button", { name: "拒绝" })).not.toHaveFocus();
  });

  it("T-036/T-052 历史 max_steps_exceeded（全部步骤均为 completed）透传 status 保持外层与全部步展开且不铺底", () => {
    renderWorkspace({
      messages: [
        { id: "u-max", role: "user", content: "循环排查" },
        {
          id: "a-max",
          role: "assistant",
          content: "步 1 文本\n\n步 2 文本\n\n步 3 末步文本",
          status: "max_steps_exceeded",
          steps: [
            {
              id: "r-max:step:0",
              stepIndex: 0,
              text: "步 1 文本",
              toolCalls: [{ toolUseId: "t0", toolName: "read", arguments: { path: "a.rs" }, status: "completed" }],
              status: "completed",
            },
            {
              id: "r-max:step:1",
              stepIndex: 1,
              text: "步 2 文本",
              toolCalls: [
                {
                  toolUseId: "t1",
                  toolName: "exec",
                  arguments: { command: "cargo test" },
                  output: { content: [{ type: "text", text: "exit 1" }], isError: true },
                  status: "error",
                },
              ],
              status: "completed",
            },
            {
              id: "r-max:step:2",
              stepIndex: 2,
              text: "步 3 末步文本",
              toolCalls: [],
              status: "completed",
            },
          ],
        },
      ],
    });

    // 若 ChatWorkspace 未透传 status={message.status}，StepTimeline 会误按全 completed 步骤收折。
    expect(screen.getByRole("button", { name: /^已达步数上限 3 步/ })).toHaveAttribute("aria-expanded", "true");
    // T-052：终态按步回溯视图展开外层时全部步骤默认展开。
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 3 步" })).toHaveAttribute("aria-expanded", "true");
    // 末步正文保留在时间轴第 3 步内，不得作为底部最终答复铺出。
    const step3Text = screen.getByText("步 3 末步文本");
    expect(step3Text.closest('[data-timeline-step="r-max:step:2"]')).not.toBeNull();
    expect(screen.getByText("已达到单轮最大步数上限")).toBeVisible();
  });


  it("T-051 透传 workspaceRoot 还原 find 目录路径，并在审批收敛后恢复输入舱默认占位符与实心停止按钮", () => {
    const step: ChatMessage = {
      id: "a-ws",
      role: "assistant",
      content: "",
      status: "streaming",
      runId: "run-ws",
      steps: [
        {
          id: "run-ws:step:0",
          stepIndex: 0,
          toolCalls: [
            {
              toolUseId: "tu-list",
              toolName: "find",
              arguments: { path: "." },
              status: "running",
            },
          ],
          status: "running",
        },
      ],
    };
    const pendingCard: ApprovalCardItem = {
      sessionId: "sess-1",
      runId: "run-ws",
      stepIndex: 0,
      toolUseId: "tu-list",
      toolName: "find",
      arguments: { path: "." },
      reason: "",
      rememberOptions: [],
      status: "pending",
    };

    const { rerender } = renderWorkspace({
      isStreaming: true,
      workspaceRoot: "C:\\work\\zach-agent",
      messages: [{ id: "u-ws", role: "user", content: "看看根目录" }, step],
      approvals: [pendingCard],
    });

    const card = screen.getByRole("group", { name: "请求查找工作区文件" });
    expect(card.querySelector("pre")).toHaveTextContent("C:\\work\\zach-agent");
    expect(card.querySelector("p")).toBeNull();
    expect(screen.getByLabelText("输入消息")).toHaveAttribute("placeholder", "请先处理上方审批请求");
    expect(screen.getByRole("button", { name: "停止生成" })).toBeEnabled();

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [{ id: "u-ws", role: "user", content: "看看根目录" }, step],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: "C:\\work\\zach-agent",
        }}
        approvals={{
          items: [{ ...pendingCard, status: "approved", submittedDecision: { kind: "approve_once" } }],
        }}
      />,
    );

    expect(screen.getByLabelText("输入消息")).toHaveAttribute("placeholder", "输入消息…");
    expect(screen.getByRole("button", { name: "停止生成" })).toBeEnabled();
    // 审批通过后卡片从工具行下方退场，不残留大框占位。
    expect(document.querySelector('[data-approval-card="tu-list"]')).toBeNull();
    expect(screen.queryByText("已允许本次")).toBeNull();

    // 无步骤时的同轮兜底卡获批退场后，流式阶段提示恢复展示且无空卡片残留。
    const streamingNoSteps: ChatMessage = {
      id: "a-empty-steps",
      role: "assistant",
      content: "",
      status: "streaming",
      runId: "run-fallback",
      steps: [],
    };
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [{ id: "u-fb", role: "user", content: "检查环境" }, streamingNoSteps],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: "C:\\work\\zach-agent",
        }}
        approvals={{
          items: [
                    {
                      ...pendingCard,
                      runId: "run-fallback",
                      toolUseId: "tu-fb-approved",
                      status: "approved",
                      submittedDecision: { kind: "approve_once" },
                    },
                  ],
        }}
      />,
    );
    expect(document.querySelector('[data-approval-card="tu-fb-approved"]')).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("等待模型响应");

    // 空消息会话仅含孤立 approved 卡时：不误判 hasConversation，维持“开始新对话”空态且不显示回到底部按钮。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: "C:\\work\\zach-agent",
        }}
        approvals={{
          items: [
                    {
                      ...pendingCard,
                      runId: "run-orphan",
                      toolUseId: "tu-orphan-approved",
                      status: "approved",
                      submittedDecision: { kind: "approve_once" },
                    },
                  ],
        }}
        scroll={{
          showToBottom: true,
        }}
      />,
    );
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    expect(document.querySelector("[data-approval-card]")).toBeNull();
    expect(screen.queryByRole("button", { name: "回到底部" })).toBeNull();

    // 空消息会话含孤立 denied 卡时：以单行轻量状态行呈现且不保留大卡片框。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: "C:\\work\\zach-agent",
        }}
        approvals={{
          items: [
                    {
                      ...pendingCard,
                      runId: "run-orphan",
                      toolUseId: "tu-orphan-denied",
                      status: "denied",
                      resolvedReason: "用户拒绝",
                    },
                  ],
        }}
      />,
    );
    const orphanDenied = document.querySelector('[data-approval-card="tu-orphan-denied"]') as HTMLElement;
    expect(orphanDenied).not.toBeNull();
    expect(orphanDenied).toHaveAttribute("role", "status");
    expect(orphanDenied).toHaveAttribute("data-approval-status", "denied");
    expect(within(orphanDenied).queryAllByRole("button")).toHaveLength(0);
    expect(orphanDenied).toHaveTextContent("已拒绝：用户拒绝");
  });

  it("含报错工具的失败步：多行工具同文错误完整不截断单处展示，exec 退出码与拒绝审批不吞掉步级错误", () => {
    const multiLineMessage = "第一行错误原因\n第二行完整细节";
    const { rerender } = renderWorkspace({
      messages: [
        { id: "u-err-1", role: "user", content: "写文件" },
        {
          id: "a-err-1",
          role: "assistant",
          content: "",
          status: "failed",
          runId: "run-err-1",
          steps: [
            {
              id: "run-err-1:step:0",
              stepIndex: 0,
              status: "failed",
              error: multiLineMessage,
              toolCalls: [
                {
                  toolUseId: "tu-multi-err",
                  toolName: "write",
                  arguments: { path: "out.txt" },
                  status: "error",
                  output: {
                    content: [{ type: "text", text: multiLineMessage }],
                    isError: true,
                  },
                },
              ],
            },
          ],
        },
      ],
      chatError: { code: "PROVIDER_ERROR", message: multiLineMessage, retryable: false },
    });

    // 多行失败原因在工具行完整呈现（含第 2 行，不被 firstLine 截断）且输入舱不重复弹红框。
    const singleAlert = screen.getByRole("alert");
    expect(singleAlert).toHaveTextContent("第一行错误原因");
    expect(singleAlert).toHaveTextContent("第二行完整细节");
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(screen.queryByText(/模型服务请求失败/)).toBeNull();

    // exec 规范出参仅渲染“退出码 1”时，输入舱保留单处步级错误横幅，绝不吞掉“上游返回 503”。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-err-2", role: "user", content: "跑命令" },
                    {
                      id: "a-err-2",
                      role: "assistant",
                      content: "",
                      status: "failed",
                      runId: "run-err-2",
                      steps: [
                        {
                          id: "run-err-2:step:0",
                          stepIndex: 0,
                          status: "failed",
                          error: "上游返回 503",
                          toolCalls: [
                            {
                              toolUseId: "tu-term-err",
                              toolName: "exec",
                              arguments: { command: "curl api" },
                              status: "error",
                              output: {
                                content: [{ type: "text", text: "exit 1\n上游返回 503" }],
                                isError: true,
                              },
                            },
                          ],
                        },
                      ],
                    },
                  ],
          draft: "",
          isStreaming: false,
          error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    expect(screen.getByText("退出码 1", { selector: "[data-tool-status]" })).toBeVisible();
    expect(screen.getAllByText("退出码 1")).toHaveLength(1);
    const termAlert = screen.getByRole("alert");
    expect(termAlert).toHaveTextContent("模型服务请求失败（可重试）：上游返回 503");

    // 无出参报错工具带 denied 审批卡时，工具行显示“已拒绝：用户拒绝”，输入舱保留单处“上游返回 503”。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-err-3", role: "user", content: "修改文件" },
                    {
                      id: "a-err-3",
                      role: "assistant",
                      content: "",
                      status: "failed",
                      runId: "run-err-3",
                      steps: [
                        {
                          id: "run-err-3:step:0",
                          stepIndex: 0,
                          status: "failed",
                          error: "上游返回 503",
                          toolCalls: [
                            {
                              toolUseId: "tu-denied-err",
                              toolName: "write",
                              arguments: { path: "a.txt" },
                              status: "error",
                            },
                          ],
                        },
                      ],
                    },
                  ],
          draft: "",
          isStreaming: false,
          error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        approvals={{
          items: [
                    {
                      sessionId: "sess-1",
                      runId: "run-err-3",
                      stepIndex: 0,
                      toolUseId: "tu-denied-err",
                      toolName: "write",
                      arguments: { path: "a.txt" },
                      reason: "写入工作区外",
                      rememberOptions: [],
                      status: "denied",
                      resolvedReason: "用户拒绝",
                    },
                  ],
        }}
      />,
    );
    expect(screen.getByText("已拒绝：用户拒绝")).toBeVisible();
    expect(screen.getByRole("alert")).toHaveTextContent("模型服务请求失败（可重试）：上游返回 503");
  });

  it("多张待审批卡动态追加、裁决/提交与流式刷新期间：始终仅最新 pending 卡拿焦点，回落准确且不抢夺用户手动焦点", async () => {
    const user = userEvent.setup();
    const card1: ApprovalCardItem = {
      sessionId: "sess-1",
      runId: "run-multi-focus",
      stepIndex: 0,
      toolUseId: "tu-focus-1",
      toolName: "exec",
      arguments: { command: "git status" },
      reason: "第一项命令需确认",
      rememberOptions: [],
      status: "pending",
    };
    const card2: ApprovalCardItem = {
      sessionId: "sess-1",
      runId: "run-multi-focus",
      stepIndex: 0,
      toolUseId: "tu-focus-2",
      toolName: "write",
      arguments: { path: "notes.txt", content: "hello" },
      reason: "第二项写入需确认",
      rememberOptions: [],
      status: "pending",
    };

    const makeMessages = (streamText: string): ChatMessage[] => [
      { id: "u-mf", role: "user", content: "连续执行两步操作" },
      {
        id: "a-mf",
        role: "assistant",
        content: streamText,
        status: "streaming",
        runId: "run-multi-focus",
        steps: [
          {
            id: "run-multi-focus:step:0",
            stepIndex: 0,
            text: streamText,
            toolCalls: [
              {
                toolUseId: "tu-focus-1",
                toolName: "exec",
                arguments: { command: "git status" },
                status: "running",
              },
              {
                toolUseId: "tu-focus-2",
                toolName: "write",
                arguments: { path: "notes.txt", content: "hello" },
                status: "running",
              },
            ],
            status: "running",
          },
        ],
      },
    ];

    const onOpenSettings = vi.fn();
    const onDraftChange = vi.fn();
    const onSend = vi.fn();
    const onStop = vi.fn();
    const onResolve = vi.fn();

    const buildWorkspace = (approvals: readonly ApprovalCardItem[], streamText = "") => (
      <ChatWorkspace
        isDesktop
        onOpenSettings={onOpenSettings}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: makeMessages(streamText),
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange,
          onSend,
          onStop,
        }}
        approvals={{ items: approvals, onResolve }}
      />
    );

    // 1. 仅存在 card1 时，card1 的“拒绝”获得默认焦点。
    const { rerender } = renderWorkspace({
      isStreaming: true,
      messages: makeMessages(""),
      approvals: [card1],
      onResolveApproval: onResolve,
    });
    const card1El = document.querySelector('[data-approval-card="tu-focus-1"]') as HTMLElement;
    expect(within(card1El).getByRole("button", { name: "拒绝" })).toHaveFocus();

    // 2. 动态追加第 2 张待审卡 card2：焦点迁移至 card2 的“拒绝”，card1 失焦。
    rerender(buildWorkspace([card1, card2]));
    const card2El = document.querySelector('[data-approval-card="tu-focus-2"]') as HTMLElement;
    expect(within(card1El).getByRole("button", { name: "拒绝" })).not.toHaveFocus();
    expect(within(card2El).getByRole("button", { name: "拒绝" })).toHaveFocus();

    // 3. 用户将焦点手动移入输入框后，流式文本增量重渲染不得抢回焦点。
    const composer = screen.getByLabelText("输入消息");
    await user.click(composer);
    expect(composer).toHaveFocus();
    rerender(buildWorkspace([card1, card2], "流式状态补充"));
    expect(composer).toHaveFocus();

    // 4. 最新卡 card2 转为 submitting 后，剩余最新 pending 卡变为 card1，焦点回落至 card1 的“拒绝”。
    rerender(buildWorkspace([card1, { ...card2, status: "submitting" }], "流式状态补充"));
    expect(within(card1El).getByRole("button", { name: "拒绝" })).toHaveFocus();

    // 5. card2 获批退场仅剩 card1 时，焦点稳留在 card1。
    rerender(buildWorkspace([card1], "流式状态补充"));
    expect(document.querySelector('[data-approval-card="tu-focus-2"]')).toBeNull();
    expect(within(card1El).getByRole("button", { name: "拒绝" })).toHaveFocus();
  });

});
