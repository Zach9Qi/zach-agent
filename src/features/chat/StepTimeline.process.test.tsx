import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import { StepTimeline } from "./timeline/StepTimeline";

const step = (
  stepIndex: number,
  extra: Partial<TimelineStep> = {},
): TimelineStep => ({
  id: `p:step:${stepIndex}`,
  stepIndex,
  toolCalls: [],
  status: "completed",
  ...extra,
});

const approval = (overrides: Partial<ApprovalCardItem> = {}): ApprovalCardItem => ({
  sessionId: "s1",
  runId: "p-run",
  stepIndex: 0,
  toolUseId: "tu-app",
  toolName: "exec",
  arguments: { command: "cargo test" },
  reason: "需确认",
  rememberOptions: [],
  status: "denied",
  ...overrides,
});

describe("StepTimeline 双模式展示、过程叙事流与审批卡归属收敛", () => {
  it("过程叙事流：实时思考先展开、正文到达后收为单行；跨步探索簇离场自动收折；编辑保留增删统计", async () => {
    const s0Live = step(0, {
      startedAtMs: 1000,
      thinkingStartedAtMs: 1000,
      thinkingText: "先检查目录结构\n再定位折叠函数",
      status: "running",
    });
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[s0Live]} summary="正在思考" />,
    );

    const thinkingBtn = screen.getByRole("button", { name: /^思考/ });
    expect(thinkingBtn).toHaveAttribute("aria-expanded", "true");
    const thinkingRegion = screen.getByRole("region", { name: "思考过程详情" });
    expect(thinkingRegion).toHaveTextContent("再定位折叠函数");

    const stepsMidRun: TimelineStep[] = [
      step(0, {
        thinkingText: "先检查目录结构\n再定位折叠函数",
        thinkingDurationMs: 1400,
        text: "我先核对时间轴与步骤组件。",
        toolCalls: [
          { toolUseId: "tu-list", toolName: "find", arguments: { path: "." }, output: { content: [{ type: "text", text: "src/" }], isError: false }, durationMs: 10, status: "completed" },
          { toolUseId: "tu-r1", toolName: "read", arguments: { path: "src/features/chat/StepTimeline.tsx" }, output: { content: [{ type: "text", text: "1| ok" }], isError: false }, durationMs: 15, status: "completed" },
        ],
      }),
      step(1, {
        thinkingText: "再看 StepGroup 的自动展开逻辑",
        thinkingDurationMs: 600,
        toolCalls: [
          { toolUseId: "tu-r2", toolName: "read", arguments: { path: "src/features/chat/StepGroup.tsx" }, output: { content: [{ type: "text", text: "1| ok" }], isError: false }, durationMs: 20, status: "completed" },
        ],
      }),
      step(2, {
        text: "定位完成，更新步骤默认展开规则。",
        status: "running",
        toolCalls: [
          {
            toolUseId: "tu-edit",
            toolName: "edit",
            arguments: { path: "src/features/chat/StepGroup.tsx", edits: [{ old: "a\nb", new: "c" }] },
            output: { content: [{ type: "text", text: "已替换 1 处" }], isError: false },
            durationMs: 8,
            status: "completed",
          },
        ],
      }),
    ];
    rerender(<StepTimeline running status="streaming" steps={stepsMidRun} summary="正在生成" />);

    const settledThinking = screen.getByRole("button", { name: /^已思考 先检查目录结构/ });
    expect(settledThinking).toHaveAttribute("aria-expanded", "false");
    expect(settledThinking).toHaveTextContent("1.4s");
    expect(screen.getByText("我先核对时间轴与步骤组件。")).toBeVisible();
    expect(screen.getByText("定位完成，更新步骤默认展开规则。")).toBeVisible();

    const clusterBtn = screen.getByRole("button", { name: /^已查阅 2 个文件、1 个目录/ });
    expect(clusterBtn).toHaveAttribute("aria-expanded", "false");
    expect(clusterBtn).toHaveTextContent("45ms");
    await userEvent.click(clusterBtn, { delay: null });
    const detailList = screen.getByRole("list", { name: "查阅明细" });
    expect(within(detailList).getByRole("button", { name: /^已思考 再看 StepGroup/ })).toBeVisible();
    expect(within(detailList).getByRole("button", { name: /^读取 src\/features\/chat\/StepGroup\.tsx/ })).toBeVisible();

    const editBtn = screen.getByRole("button", { name: /^编辑 src\/features\/chat\/StepGroup\.tsx/ });
    expect(editBtn).toHaveTextContent("+1");
    expect(editBtn).toHaveTextContent("-2");
  });

  it("过程叙事流：exec 运行中展开、成功离场自动收起、失败保持展开并尊重手动切换；>=10 块折叠更早过程", async () => {
    const user = userEvent.setup({ delay: null });
    const runningTerm = step(0, {
      status: "running",
      toolCalls: [{ toolUseId: "tu-ok-term", toolName: "exec", arguments: { command: "bun run lint" }, liveOutput: { text: "checking...\n", truncated: false }, status: "running" }],
    });
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[runningTerm]} summary="正在运行 bun run lint" />,
    );
    expect(screen.getByRole("button", { name: /^运行 bun run lint/ })).toHaveAttribute("aria-expanded", "true");

    const nextSteps = [
      step(0, {
        toolCalls: [{ toolUseId: "tu-ok-term", toolName: "exec", arguments: { command: "bun run lint" }, output: { content: [{ type: "text", text: "exit 0\nok\n" }], isError: false }, durationMs: 320, status: "completed" }],
      }),
      step(1, {
        toolCalls: [{ toolUseId: "tu-fail-term", toolName: "exec", arguments: { command: "bun run test" }, output: { content: [{ type: "text", text: "exit 1\nfailed\n" }], isError: true }, durationMs: 680, status: "error" }],
      }),
      step(2, { text: "正在修复失败的测试。", status: "running" }),
    ];
    rerender(<StepTimeline running status="streaming" steps={nextSteps} summary="正在生成" />);
    expect(screen.getByRole("button", { name: /^运行 bun run lint/ })).toHaveAttribute("aria-expanded", "false");
    const failBtn = screen.getByRole("button", { name: /^运行 bun run test/ });
    expect(failBtn).toHaveAttribute("aria-expanded", "true");
    await user.click(failBtn);
    rerender(<StepTimeline running status="streaming" steps={[...nextSteps]} summary="正在生成" />);
    expect(failBtn).toHaveAttribute("aria-expanded", "false");

    const longSteps = Array.from({ length: 11 }, (_, idx) =>
      step(idx, { text: `阶段说明 ${idx + 1}`, status: idx === 10 ? "running" : "completed" }),
    );
    rerender(<StepTimeline running status="streaming" steps={longSteps} summary="正在生成" />);
    const olderBtn = screen.getByRole("button", { name: /^更早过程/ });
    expect(olderBtn).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByText("阶段说明 1").closest("[inert]")).not.toBeNull();
    await user.click(olderBtn);
    expect(screen.getByText("阶段说明 1")).toBeVisible();

    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[...longSteps.map((s) => ({ ...s, status: "completed" as const })), step(11, { text: "阶段说明 12", status: "running" })]}
        summary="正在生成"
      />,
    );
    expect(screen.getByRole("button", { name: /^更早过程/ })).toHaveAttribute("aria-expanded", "true");
  });

  it("视图切换按生命周期隔离：完成自动落回按步视图，终态展开后可切过程视图且不重复收尾正文；收折外层隐藏切换", async () => {
    const user = userEvent.setup({ delay: null });
    const s0 = step(0, {
      model: "claude-sonnet-4-5",
      durationMs: 400,
      text: "中间检查结论",
      toolCalls: [{ toolUseId: "tu-r", toolName: "read", arguments: { path: "README.md" }, durationMs: 10, status: "completed" }],
    });
    const s1 = step(1, { model: "claude-sonnet-4-5", durationMs: 300, text: "最终答案正文", status: "running" });

    const { rerender } = render(<StepTimeline running status="streaming" steps={[s0, s1]} summary="正在生成" />);
    expect(screen.queryByRole("button", { name: /^第 1 步/ })).toBeNull();
    await user.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(screen.getByRole("button", { name: /^第 1 步/ })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "切换为过程视图" }));

    // 收折外层时隐藏视图切换按钮（另起独立渲染验证，避免保留 manualOpen=true）。
    const liveToggleCase = render(<StepTimeline running status="streaming" steps={[s0, s1]} summary="运行中" />);
    const liveOuter = within(liveToggleCase.container).getByRole("button", { name: /运行中/ });
    await user.click(liveOuter);
    expect(within(liveToggleCase.container).queryByRole("button", { name: /切换为/ })).toBeNull();
    liveToggleCase.unmount();

    const s1Done = { ...s1, status: "completed" as const };
    rerender(<StepTimeline status="completed" closingStepId={s1Done.id} steps={[s0, s1Done]} summary="已完成 2 步" />);
    expect(screen.queryByRole("button", { name: /切换为/ })).toBeNull();
    await user.click(screen.getByRole("button", { name: /^已完成 2 步/ }));
    expect(screen.getByRole("button", { name: /^第 1 步/ })).toHaveAttribute("aria-expanded", "true");

    await user.click(screen.getByRole("button", { name: "切换为过程视图" }));
    expect(screen.queryByRole("button", { name: /^第 1 步/ })).toBeNull();
    expect(screen.getByText("中间检查结论")).toBeVisible();
    expect(screen.queryByText("最终答案正文")).not.toBeInTheDocument();

    rerender(<StepTimeline status="completed" closingStepId={s1Done.id} steps={[s1Done]} summary="已完成 1 步" />);
    expect(screen.getByRole("button", { name: /模型响应 claude-sonnet-4-5/ })).toBeVisible();
  });

  it("过程流思考行手动收起不被追加增量重置，纯加密思考默认折叠，被审批拒绝的 exec 不自动弹开", async () => {
    const user = userEvent.setup({ delay: null });
    const thinkStep = step(0, { thinkingText: "第一行思考\n第二行思考", status: "running" });
    const redactedStep = step(1, { hasRedactedThinking: true, status: "running" });
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[thinkStep, redactedStep]} summary="正在思考" />,
    );
    const plainBtn = screen.getByRole("button", { name: /^思考$/ });
    expect(plainBtn).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: /^思考 内容已加密/ })).toHaveAttribute("aria-expanded", "false");

    await user.click(plainBtn);
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[{ ...thinkStep, thinkingText: "第一行思考\n第二行思考\n第三行思考" }, redactedStep]}
        summary="正在思考"
      />,
    );
    expect(screen.getByRole("button", { name: /^思考 第一行思考/ })).toHaveAttribute("aria-expanded", "false");

    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[{ ...thinkStep, text: "正文开始", thinkingDurationMs: 500 }]}
        summary="正在生成"
      />,
    );
    await user.click(screen.getByRole("button", { name: /^已思考 第一行思考/ }));
    expect(screen.getByRole("region", { name: "思考过程详情" })).toHaveTextContent("第二行思考");

    const deniedStep = step(0, {
      status: "running",
      toolCalls: [{ toolUseId: "tu-dn", toolName: "exec", arguments: { command: "rm -rf /tmp/demo" }, output: { content: [{ type: "text", text: "用户拒绝了本次工具调用" }], isError: true }, status: "error" }],
    });
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[deniedStep]}
        summary="正在生成"
        approvalsByStepId={new Map([[deniedStep.id, [approval({ toolUseId: "tu-dn" })]]])}
      />,
    );
    expect(screen.getByRole("button", { name: /^运行 rm -rf \/tmp\/demo/ })).toHaveAttribute("aria-expanded", "false");
  });

  it("T-053 已归属工具行的已决审批卡退场由工具行承接，无工具行仅兜底非批准状态；竞态 pausedAtMs 行同样收敛", async () => {
    const s0 = step(0, {
      toolCalls: [
        { toolUseId: "tu-ok", toolName: "find", arguments: { path: "." }, durationMs: 20, status: "completed" },
        { toolUseId: "tu-denied-no-out", toolName: "exec", arguments: { command: "rm -rf /tmp/x" }, status: "error" },
        { toolUseId: "tu-aborted", toolName: "write", arguments: { path: "notes.md" }, status: "cancelled" },
      ],
    });
    const approvedCard = approval({ toolUseId: "tu-ok", toolName: "find", arguments: { path: "." }, status: "approved", submittedDecision: { kind: "approve_once" } });
    const deniedCard = approval({ toolUseId: "tu-denied-no-out", resolvedReason: "用户拒绝了本次工具调用" });
    const abortedCard = approval({ toolUseId: "tu-aborted", toolName: "write", arguments: { path: "notes.md" }, status: "aborted" });
    const approvedTrailing = approval({ toolUseId: "tu-trailing-approved", toolName: "read", arguments: { path: "README.md" }, status: "approved", submittedDecision: { kind: "approve_once" } });

    const { rerender } = render(
      <StepTimeline
        running={false}
        status="completed"
        steps={[s0]}
        summary="已完成 1 步"
        approvalsByStepId={new Map([[s0.id, [approvedCard, deniedCard, abortedCard, approvedTrailing]]])}
      />,
    );
    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }), { delay: null });
    expect(screen.queryByRole("group")).toBeNull();
    expect(screen.queryByRole("status")).toBeNull();

    const denyRow = screen.getByRole("button", { name: /^运行 rm -rf/ }).closest("li") as HTMLElement;
    expect(within(denyRow).getByText("已拒绝：用户拒绝了本次工具调用")).toBeVisible();
    const abortRow = screen.getByRole("button", { name: /^写入 notes\.md/ }).closest("li") as HTMLElement;
    expect(abortRow.querySelector(":scope > p")).toHaveTextContent("已中止");
    expect(within(abortRow).queryByRole("alert")).toBeNull();

    const deniedTrailing = approval({ toolUseId: "tu-trailing-denied", resolvedReason: "用户拒绝了本次工具调用" });
    rerender(
      <StepTimeline
        running={false}
        status="completed"
        steps={[s0]}
        summary="已完成 1 步"
        approvalsByStepId={new Map([[s0.id, [approvedCard, deniedTrailing]]])}
      />,
    );
    const compactCard = screen.getByRole("status");
    expect(within(compactCard).queryByRole("button")).toBeNull();
    expect(compactCard).toHaveTextContent("已拒绝：用户拒绝了本次工具调用");

    // 竞态下 running（含 pausedAtMs）工具挂接 aborted 或无 resolvedReason 的 denied 审批卡
    const raceStep = step(1, {
      status: "running",
      toolCalls: [
        { toolUseId: "tu-race-abort", toolName: "exec", arguments: { command: "cargo test" }, startedAtMs: 1000, pausedAtMs: 1500, status: "running" },
        { toolUseId: "tu-race-deny", toolName: "write", arguments: { path: "draft.md" }, startedAtMs: 1000, pausedAtMs: 1600, status: "running" },
      ],
    });
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[raceStep]}
        summary="正在生成"
        approvalsByStepId={
          new Map([[
            raceStep.id,
            [
              approval({ toolUseId: "tu-race-abort", status: "aborted" }),
              approval({ toolUseId: "tu-race-deny", toolName: "write", arguments: { path: "draft.md" }, status: "denied" }),
            ],
          ]])
        }
      />,
    );
    expect(screen.queryByRole("group")).toBeNull();
    const raceAbortBtn = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(within(raceAbortBtn).getByText("已中止")).toBeVisible();
    expect(raceAbortBtn).toHaveAttribute("aria-expanded", "false");
    const raceDenyRow = screen.getByRole("button", { name: /^写入 draft\.md/ }).closest("li") as HTMLElement;
    expect(raceDenyRow).toHaveTextContent("已拒绝");
  });
});
