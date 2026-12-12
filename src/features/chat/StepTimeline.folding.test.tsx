import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import { StepTimeline } from "./timeline/StepTimeline";
import { ToolRow } from "./timeline/StepTimelineRows";

describe("StepTimeline 折叠策略、审批穿透锁定与终端自动展开", () => {
  it("T-036 多步流式转 completed：外层自动收折且未手动切换的单步收敛为折叠态，尊重用户手动切换，收尾步不重复渲染正文", async () => {
    const step0: TimelineStep = {
      id: "r1:step:0",
      stepIndex: 0,
      durationMs: 1200,
      usage: { inputTokens: 600, outputTokens: 240 },
      text: "先读取配置并排查。",
      toolCalls: [
        {
          toolUseId: "tu-read",
          toolName: "read",
          arguments: { path: "README.md" },
          output: { content: [{ type: "text", text: "1| ok" }], isError: false },
          durationMs: 8,
          status: "completed",
        },
      ],
      status: "completed",
    };
    const step1Live: TimelineStep = {
      id: "r1:step:1",
      stepIndex: 1,
      text: "最终回复结论",
      toolCalls: [],
      status: "running",
    };

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[step0, step1Live]} summary="正在生成" />,
    );

    // 流式期间默认过程叙事流：外层展开，中间正文、单条只读工具与最新正文均直观可见；不出现“第 K 步”步头。
    const outer = screen.getByRole("button", { name: /正在生成/ });
    expect(outer).toHaveAttribute("aria-expanded", "true");
    expect(screen.queryByRole("button", { name: /^第 1 步/ })).toBeNull();
    expect(screen.getByText("先读取配置并排查。")).toBeVisible();
    expect(screen.getByRole("button", { name: /^读取 README\.md/ })).toBeVisible();
    expect(screen.getByText("最终回复结论")).toBeVisible();

    // 正常完成且用户未手动切换：外层自动收折并切回按步回溯视图，点开外层后全部步骤默认展开且收尾正文不重复。
    const step1Done: TimelineStep = {
      ...step1Live,
      durationMs: 800,
      usage: { inputTokens: 100, outputTokens: 20 },
      model: "claude-sonnet-4-5",
      stopReason: { kind: "end_turn" },
      status: "completed",
    };
    rerender(
      <StepTimeline
        status="completed"
        closingStepId="r1:step:1"
        steps={[step0, step1Done]}
        summary="已完成 2 步"
      />,
    );
    const completedOuter = screen.getByRole("button", { name: "已完成 2 步 2.0s ↑700 ↓260" });
    expect(completedOuter).toHaveAttribute("aria-expanded", "false");
    // 收折态不渲染视图切换按钮。
    expect(screen.queryByRole("button", { name: /切换为/ })).toBeNull();

    await userEvent.setup({ delay: null }).click(completedOuter);
    expect(completedOuter).toHaveAttribute("aria-expanded", "true");
    const step1Header = screen.getByRole("button", { name: "第 1 步 1.2s ↑600 ↓240" });
    const step2Header = screen.getByRole("button", { name: "第 2 步 claude-sonnet-4-5 800ms ↑100 ↓20" });
    expect(step1Header).toHaveAttribute("aria-expanded", "true");
    expect(step2Header).toHaveAttribute("aria-expanded", "true");

    // 第 1 步中间正文与工具行直接可见；第 2 步命中 closingStepId 仅见模型响应行（不复读步头模型名），绝不重复渲染收尾正文。
    expect(screen.getByText("先读取配置并排查。")).toBeVisible();
    expect(screen.getByRole("button", { name: /^读取 README\.md/ })).toBeVisible();
    expect(screen.getByRole("button", { name: "模型响应" })).toBeVisible();
    expect(screen.queryByText("最终回复结论")).not.toBeInTheDocument();
  });

  it("T-036 流式期间用户手动切换总时间轴与单步后，run_finished(completed) 尊重用户选择不被抢夺", async () => {
    const liveSteps: TimelineStep[] = [
      { id: "m:step:0", stepIndex: 0, text: "步1", toolCalls: [], status: "completed" },
      { id: "m:step:1", stepIndex: 1, text: "步2", toolCalls: [], status: "running" },
    ];
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={liveSteps} summary="正在生成" />,
    );

    const outer = screen.getByRole("button", { name: /正在生成/ });
    // 先收起再重新展开外层（manualOpen=true），再切入按步视图手动展开第 1 步、手动收起第 2 步。
    await userEvent.setup({ delay: null }).click(outer);
    expect(outer).toHaveAttribute("aria-expanded", "false");
    await userEvent.setup({ delay: null }).click(outer);
    expect(outer).toHaveAttribute("aria-expanded", "true");
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "切换为按步查看" }));
    const step1Header = screen.getByRole("button", { name: "第 1 步" });
    expect(step1Header).toHaveAttribute("aria-expanded", "false");
    await userEvent.setup({ delay: null }).click(step1Header);
    expect(step1Header).toHaveAttribute("aria-expanded", "true");
    const step2Header = screen.getByRole("button", { name: "第 2 步" });
    await userEvent.setup({ delay: null }).click(step2Header);
    expect(step2Header).toHaveAttribute("aria-expanded", "false");

    const doneSteps: TimelineStep[] = [
      liveSteps[0] as TimelineStep,
      { ...(liveSteps[1] as TimelineStep), status: "completed" },
    ];
    rerender(<StepTimeline status="completed" steps={doneSteps} summary="已完成 2 步" />);
    // 外层保持用户手动展开态；第 1 步保持手动展开；第 2 步保持手动折叠。
    expect(screen.getByRole("button", { name: /已完成 2 步/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "false");
  });

  it("T-041 流式期间每步完成即收起：运行步展开、失败步保持展开，用户手动展开的已完成步不被收起", async () => {
    const step0Running: TimelineStep = {
      id: "c:step:0",
      stepIndex: 0,
      text: "第一步中间正文",
      toolCalls: [],
      status: "running",
    };
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[step0Running]} summary="正在生成" />,
    );
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("第一步中间正文")).toBeVisible();

    // 第 1 步完成、第 2 步开始：不等整轮结束，第 1 步即时收起，第 2 步展开。
    const step0Done: TimelineStep = { ...step0Running, durationMs: 900, status: "completed" };
    const step1Running: TimelineStep = {
      id: "c:step:1",
      stepIndex: 1,
      text: "第二步中间正文",
      toolCalls: [],
      status: "running",
    };
    rerender(
      <StepTimeline running status="streaming" steps={[step0Done, step1Running]} summary="正在生成" />,
    );
    const step1Header = screen.getByRole("button", { name: "第 1 步 900ms" });
    expect(step1Header).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByText("第一步中间正文").closest("[inert]")).not.toBeNull();
    expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "true");

    // 用户手动展开已完成的第 1 步后，后续步骤推进不再把它收起。
    await userEvent.setup({ delay: null }).click(step1Header);
    expect(step1Header).toHaveAttribute("aria-expanded", "true");

    // 第 2 步失败（流仍未收口）：失败步保持展开，暴露错误原因。
    const step1Failed: TimelineStep = {
      ...step1Running,
      durationMs: 400,
      error: "上游超时",
      status: "failed",
    };
    const step2Running: TimelineStep = {
      id: "c:step:2",
      stepIndex: 2,
      toolCalls: [],
      status: "running",
    };
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[step0Done, step1Failed, step2Running]}
        summary="正在生成"
      />,
    );
    expect(screen.getByRole("button", { name: "第 1 步 900ms" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 2 步 400ms" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("上游超时")).toBeVisible();
    expect(screen.getByRole("button", { name: "第 3 步" })).toHaveAttribute("aria-expanded", "true");
  });

  it("T-041 流中末步完成后暂不收起，以异常终态收口时保持展开不抖动", () => {
    const onlyStepDone: TimelineStep = {
      id: "l:step:0",
      stepIndex: 0,
      text: "末步正文",
      durationMs: 300,
      toolCalls: [],
      status: "completed",
    };
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[onlyStepDone]} summary="正在生成" />,
    );
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const header = screen.getByRole("button", { name: "第 1 步 300ms" });
    expect(header).toHaveAttribute("aria-expanded", "true");
    rerender(<StepTimeline status="max_steps_exceeded" steps={[onlyStepDone]} summary="已达步数上限 1 步" />);
    expect(screen.getByRole("button", { name: "第 1 步 300ms" })).toHaveAttribute("aria-expanded", "true");
  });

  it("T-036 审批卡穿透折叠并锁定点击：锁定期忽略外层与步头点击不篡改记忆态，裁决解除锁定后恢复原折叠态", async () => {
    const onResolve = vi.fn();
    const step0: TimelineStep = {
      id: "run-a:step:0",
      stepIndex: 0,
      toolCalls: [
        {
          toolUseId: "tu-approve",
          toolName: "exec",
          arguments: { command: "cargo test" },
          status: "running",
        },
      ],
      status: "running",
    };
    const pendingCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "run-a",
      stepIndex: 0,
      toolUseId: "tu-approve",
      toolName: "exec",
      arguments: { command: "cargo test" },
      reason: "需要确认终端命令",
      rememberOptions: [],
      status: "pending",
    };

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[step0]} summary="正在运行 cargo test" />,
    );
    // 切入按步视图并由用户手动收折第 1 步与外层时间轴。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "切换为按步查看" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "第 1 步" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /正在运行 cargo test/ }));
    expect(screen.getByRole("button", { name: /正在运行 cargo test/ })).toHaveAttribute("aria-expanded", "false");

    // 触发 pending 审批卡：外层与第 1 步强制穿透展开（无 inert），“拒绝”自动聚焦。
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[step0]}
        summary="正在运行 cargo test"
        approvalsByStepId={new Map([[step0.id, [pendingCard]]])}
        latestPendingApprovalKey="run-a:tu-approve"
        onResolveApproval={onResolve}
      />,
    );
    const outerLocked = screen.getByRole("button", { name: /正在运行 cargo test/ });
    const stepLocked = screen.getByRole("button", { name: "第 1 步" });
    expect(outerLocked).toHaveAttribute("aria-expanded", "true");
    expect(outerLocked).toHaveAttribute("aria-disabled", "true");
    expect(stepLocked).toHaveAttribute("aria-expanded", "true");
    expect(stepLocked).toHaveAttribute("aria-disabled", "true");
    expect(stepLocked.querySelector(".animate-breathe")).toBeNull();
    const denyBtn = screen.getByRole("button", { name: "拒绝" });
    expect(denyBtn).toBeVisible();
    expect(denyBtn).toHaveFocus();

    // 锁定期点击外层与步头折叠按钮：一律忽略，不关闭也不篡改先前的 manualOpen=false 记忆。
    await userEvent.setup({ delay: null }).click(outerLocked);
    await userEvent.setup({ delay: null }).click(stepLocked);
    expect(outerLocked).toHaveAttribute("aria-expanded", "true");
    expect(stepLocked).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "拒绝" })).toBeVisible();

    // 进入 submitting 状态等待 resolve_approval：外层与所属步保持穿透锁定、按钮置灰且点击折叠仍被忽略。
    const submittingCard: ApprovalCardItem = {
      ...pendingCard,
      status: "submitting",
      submittedDecision: { kind: "approve_once" },
    };
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[step0]}
        summary="正在运行 cargo test"
        approvalsByStepId={new Map([[step0.id, [submittingCard]]])}
        latestPendingApprovalKey={null}
        onResolveApproval={onResolve}
      />,
    );
    expect(screen.getByRole("button", { name: /正在运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "仅本次允许" })).toBeDisabled();
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /正在运行 cargo test/ }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "第 1 步" }));
    expect(screen.getByRole("button", { name: /正在运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");

    // 审批裁决完成解除锁定：恢复先前手动收折状态（未被 pending/submitting 锁定期点击翻转）。
    const resolvedCard: ApprovalCardItem = { ...pendingCard, status: "approved", submittedDecision: { kind: "approve_once" } };
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[step0]}
        summary="正在运行 cargo test"
        approvalsByStepId={new Map([[step0.id, [resolvedCard]]])}
        latestPendingApprovalKey={null}
        onResolveApproval={onResolve}
      />,
    );
    const unlockedOuter = screen.getByRole("button", { name: /正在运行 cargo test/ });
    expect(unlockedOuter).toHaveAttribute("aria-expanded", "false");
    expect(unlockedOuter).not.toHaveAttribute("aria-disabled");
    await userEvent.setup({ delay: null }).click(unlockedOuter);
    const unlockedStep = screen.getByRole("button", { name: "第 1 步" });
    expect(unlockedStep).toHaveAttribute("aria-expanded", "false");
    expect(unlockedStep).not.toHaveAttribute("aria-disabled");
  });

  it("T-036 步骤尚无匹配工具行时，审批卡通过步末 [data-step-approvals] 穿透渲染并严守高风险与聚焦规则", () => {
    const stepNoTools: TimelineStep = {
      id: "run-tail:step:0",
      stepIndex: 0,
      thinkingText: "准备读取工作区外文件",
      toolCalls: [],
      status: "running",
    };
    const highCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "run-tail",
      stepIndex: 0,
      toolUseId: "tu-unstarted",
      toolName: "read",
      arguments: { path: "/etc/shadow" },
      reason: "路径超出工作区",
      rememberOptions: [],
      status: "pending",
    };

    render(
      <StepTimeline
        status="completed"
        steps={[stepNoTools]}
        summary="已完成 1 步"
        approvalsByStepId={new Map([[stepNoTools.id, [highCard]]])}
        latestPendingApprovalKey="run-tail:tu-unstarted"
      />,
    );

    expect(screen.getByRole("button", { name: /已完成 1 步/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");
    const trailingBox = document.querySelector("[data-step-approvals]") as HTMLElement;
    expect(trailingBox).not.toBeNull();
    expect(trailingBox.querySelector('[data-approval-card="tu-unstarted"]')).not.toBeNull();
    expect(within(trailingBox).queryByRole("button", { name: "本会话始终允许" })).toBeNull();
    expect(within(trailingBox).getByRole("button", { name: "拒绝" })).toHaveFocus();
  });

  it("T-036 多步流式收口至异常终态（cancelled/max_steps_exceeded/failed）：正常前置步收敛，含异常工具步与末步保持展开", () => {
    const steps: TimelineStep[] = [
      {
        id: "r-abn:step:0",
        stepIndex: 0,
        toolCalls: [{ toolUseId: "t0", toolName: "read", arguments: { path: "a.rs" }, status: "completed" }],
        status: "completed",
      },
      {
        id: "r-abn:step:1",
        stepIndex: 1,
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
        id: "r-abn:step:2",
        stepIndex: 2,
        text: "达到步数上限前的最后一步",
        toolCalls: [{ toolUseId: "t2", toolName: "find", arguments: { path: "." }, status: "completed" }],
        status: "completed",
      },
    ];

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={steps} summary="正在生成" />,
    );
    // 流中切入按步视图：已有后继的已完成步即时收起（T-041），末步留到收口处理。
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByRole("button", { name: "第 3 步" })).toHaveAttribute("aria-expanded", "true");

    // T-052：收口至任何异常终态均进入终态按步回溯视图，外层与全部步骤默认展开。
    for (const outcome of ["max_steps_exceeded", "cancelled", "failed"] as const) {
      rerender(<StepTimeline status={outcome} steps={steps} summary="异常终态 3 步" />);
      expect(screen.getByRole("button", { name: /异常终态 3 步/ })).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByRole("button", { name: "第 3 步" })).toHaveAttribute("aria-expanded", "true");
    }
  });

  it("外层先折叠时挂载的运行中 exec 在展开外层后自动展开一次，手动收起后不抢夺且结束后保持当前态", async () => {
    const initialStep: TimelineStep = {
      id: "r-delayed:step:0",
      stepIndex: 0,
      toolCalls: [],
      status: "running",
    };
    const withRunningTerminal: TimelineStep = {
      id: "r-delayed:step:0",
      stepIndex: 0,
      toolCalls: [
        {
          toolUseId: "tu-delayed",
          toolName: "exec",
          arguments: { command: "cargo test" },
          status: "running",
          liveOutput: { text: "running...\n", truncated: false },
        },
      ],
      status: "running",
    };

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[initialStep]} summary="正在生成" />,
    );
    // 切入按步视图验证外层先收折再展开后终端自动展开一次且结束后保持原组件展开态。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "切换为按步查看" }));

    // 用户在终端开始前先收起外层时间轴。
    const outer = screen.getByRole("button", { name: /正在生成/ });
    await userEvent.setup({ delay: null }).click(outer);
    expect(outer).toHaveAttribute("aria-expanded", "false");

    // 外层收起状态下 exec 挂载，此时 stepVisible=false，不应提前自动展开。
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[withRunningTerminal]}
        summary="正在运行 cargo test"
      />,
    );
    const execRowHidden = screen.getByRole("button", { name: /^运行 cargo test/, hidden: true });
    expect(execRowHidden).toHaveAttribute("aria-expanded", "false");

    // 用户重新展开外层时间轴：stepVisible 首次转真，终端行自动展开一次。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /正在运行 cargo test/ }));
    const execRow = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(execRow).toHaveAttribute("aria-expanded", "true");

    // 终端结束（autoExpand 退回 false）：自动展开态保持不收起。
    const finishedStep: TimelineStep = {
      ...withRunningTerminal,
      status: "completed",
      toolCalls: [
        {
          toolUseId: "tu-delayed",
          toolName: "exec",
          arguments: { command: "cargo test" },
          output: { content: [{ type: "text", text: "exit 0\nok\n" }], isError: false },
          durationMs: 120,
          status: "completed",
        },
      ],
    };
    rerender(<StepTimeline status="completed" steps={[finishedStep]} summary="已完成 1 步" />);
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute(
      "aria-expanded",
      "true",
    );

    // 手动收起后保持收起。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /^运行 cargo test/ }));
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
  });

  it("ExpandableRow 在 autoExpand 激活前被用户手动展开再收起，后续 autoExpand 变真时不覆盖用户选择", async () => {
    const runningCall: TimelineStep["toolCalls"][number] = {
      toolUseId: "tu-pre-manual",
      toolName: "exec",
      arguments: { command: "bun test" },
      status: "running",
      liveOutput: { text: "starting...\n", truncated: false },
    };
    const step: TimelineStep = {
      id: "r-pre-manual:step:0",
      stepIndex: 0,
      toolCalls: [runningCall],
      status: "running",
    };
    const onResolve = vi.fn();

    const { rerender } = render(
      <ul>
        <ToolRow
          step={step}
          call={runningCall}
          nowMs={1000}
          stepVisible={false}
          approvals={[]}
          latestPendingApprovalKey={null}
          onResolveApproval={onResolve}
        />
      </ul>,
    );

    // 初始 stepVisible=false（autoExpand=false）：行默认折叠。
    const rowButton = screen.getByRole("button", { name: /^运行 bun test/ });
    expect(rowButton).toHaveAttribute("aria-expanded", "false");

    // 用户在 autoExpand 激活前手动展开再手动收起，状态机脱离 "idle" 进入 "closed"。
    await userEvent.setup({ delay: null }).click(rowButton);
    expect(rowButton).toHaveAttribute("aria-expanded", "true");
    await userEvent.setup({ delay: null }).click(rowButton);
    expect(rowButton).toHaveAttribute("aria-expanded", "false");

    // 后续 stepVisible 切换为 true（autoExpand 从 false 变为 true）：不得覆盖用户已显式收起的选择。
    rerender(
      <ul>
        <ToolRow
          step={step}
          call={runningCall}
          nowMs={1200}
          stepVisible
          approvals={[]}
          latestPendingApprovalKey={null}
          onResolveApproval={onResolve}
        />
      </ul>,
    );
    expect(screen.getByRole("button", { name: /^运行 bun test/ })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
  });
});
