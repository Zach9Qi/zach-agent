import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import { StepTimeline } from "./timeline/StepTimeline";
import { ToolRow } from "./timeline/StepTimelineRows";

const step = (
  stepIndex: number,
  extra: Partial<TimelineStep> = {},
): TimelineStep => ({
  id: `s:step:${stepIndex}`,
  stepIndex,
  toolCalls: [],
  status: "completed",
  ...extra,
});

const readTool = (toolUseId: string, path: string, status: TimelineStep["toolCalls"][number]["status"] = "completed") => ({
  toolUseId,
  toolName: "read" as const,
  arguments: { path },
  ...(status === "completed"
    ? { output: { content: [{ type: "text" as const, text: "1| ok" }], isError: false }, durationMs: 8 }
    : {}),
  status,
});

const execTool = (
  toolUseId: string,
  status: "running" | "completed" | "error",
  command = "cargo test",
) => ({
  toolUseId,
  toolName: "exec" as const,
  arguments: { command },
  ...(status === "running"
    ? { liveOutput: { text: "running...\n", truncated: false } }
    : {
        output: { content: [{ type: "text" as const, text: status === "error" ? "exit 1" : "exit 0\nok\n" }], isError: status === "error" },
        durationMs: 120,
      }),
  status,
});

const approval = (overrides: Partial<ApprovalCardItem> = {}): ApprovalCardItem => ({
  sessionId: "s1",
  runId: "r-app",
  stepIndex: 0,
  toolUseId: "tu-approve",
  toolName: "exec",
  arguments: { command: "cargo test" },
  reason: "需要确认终端命令",
  rememberOptions: [],
  status: "pending",
  ...overrides,
});

describe("StepTimeline 折叠策略、审批穿透锁定与终端自动展开", () => {
  it("T-036 多步流式转 completed：外层自动收折，点开外层后全部步骤默认展开且收尾步不重复渲染正文", async () => {
    const s0 = step(0, {
      durationMs: 1200,
      usage: { inputTokens: 600, outputTokens: 240 },
      text: "先读取配置并排查。",
      toolCalls: [readTool("tu-read", "README.md")],
    });
    const s1Live = step(1, { text: "最终回复结论", status: "running" });

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[s0, s1Live]} summary="正在生成" />,
    );
    const outer = screen.getByRole("button", { name: /正在生成/ });
    expect(outer).toHaveAttribute("aria-expanded", "true");
    expect(screen.queryByRole("button", { name: /^第 1 步/ })).toBeNull();
    expect(screen.getByText("先读取配置并排查。")).toBeVisible();
    expect(screen.getByRole("button", { name: /^读取 README\.md/ })).toBeVisible();
    expect(screen.getByText("最终回复结论")).toBeVisible();

    const s1Done = {
      ...s1Live,
      durationMs: 800,
      usage: { inputTokens: 100, outputTokens: 20 },
      model: "claude-sonnet-4-5",
      stopReason: { kind: "end_turn" as const },
      status: "completed" as const,
    };
    rerender(<StepTimeline status="completed" closingStepId={s1Done.id} steps={[s0, s1Done]} summary="已完成 2 步" />);

    const completedOuter = screen.getByRole("button", { name: "已完成 2 步 2.0s ↑700 ↓260" });
    expect(completedOuter).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("button", { name: /切换为/ })).toBeNull();

    await userEvent.setup({ delay: null }).click(completedOuter);
    expect(completedOuter).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 1 步 1.2s ↑600 ↓240" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 2 步 claude-sonnet-4-5 800ms ↑100 ↓20" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("先读取配置并排查。")).toBeVisible();
    expect(screen.getByRole("button", { name: "模型响应" })).toBeVisible();
    expect(screen.queryByText("最终回复结论")).not.toBeInTheDocument();
  });

  it("T-036 流式期间用户手动切换外层与单步后，completed 尊重用户选择不被抢夺", async () => {
    const user = userEvent.setup({ delay: null });
    const liveSteps = [step(0, { text: "步1" }), step(1, { text: "步2", status: "running" })];
    const { rerender } = render(<StepTimeline running status="streaming" steps={liveSteps} summary="正在生成" />);

    const outer = screen.getByRole("button", { name: /正在生成/ });
    await user.click(outer);
    await user.click(outer);
    await user.click(screen.getByRole("button", { name: "切换为按步查看" }));
    await user.click(screen.getByRole("button", { name: "第 1 步" }));
    await user.click(screen.getByRole("button", { name: "第 2 步" }));

    rerender(
      <StepTimeline
        status="completed"
        steps={[liveSteps[0] as TimelineStep, { ...(liveSteps[1] as TimelineStep), status: "completed" }]}
        summary="已完成 2 步"
      />,
    );
    expect(screen.getByRole("button", { name: /已完成 2 步/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "false");
  });

  it("T-041 流式期间已完成前置步即时收起、失败步保持展开，手动展开步不被后续推进收起", async () => {
    const user = userEvent.setup({ delay: null });
    const s0Running = step(0, { text: "第一步中间正文", status: "running" });
    const { rerender } = render(<StepTimeline running status="streaming" steps={[s0Running]} summary="正在生成" />);
    await user.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");

    const s0Done = { ...s0Running, durationMs: 900, status: "completed" as const };
    const s1Running = step(1, { text: "第二步中间正文", status: "running" });
    rerender(<StepTimeline running status="streaming" steps={[s0Done, s1Running]} summary="正在生成" />);

    const step1Btn = screen.getByRole("button", { name: "第 1 步 900ms" });
    expect(step1Btn).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByText("第一步中间正文").closest("[inert]")).not.toBeNull();
    expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "true");

    await user.click(step1Btn);
    const s1Failed = { ...s1Running, durationMs: 400, error: "上游超时", status: "failed" as const };
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[s0Done, s1Failed, step(2, { status: "running" })]}
        summary="正在生成"
      />,
    );
    expect(screen.getByRole("button", { name: "第 1 步 900ms" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 2 步 400ms" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("上游超时")).toBeVisible();
    expect(screen.getByRole("button", { name: "第 3 步" })).toHaveAttribute("aria-expanded", "true");
  });

  it("T-041 流中末步暂不收起，以异常终态收口时保持展开", () => {
    const onlyDone = step(0, { text: "末步正文", durationMs: 300 });
    const { rerender } = render(<StepTimeline running status="streaming" steps={[onlyDone]} summary="正在生成" />);
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(screen.getByRole("button", { name: "第 1 步 300ms" })).toHaveAttribute("aria-expanded", "true");

    rerender(<StepTimeline status="max_steps_exceeded" steps={[onlyDone]} summary="已达步数上限 1 步" />);
    expect(screen.getByRole("button", { name: "第 1 步 300ms" })).toHaveAttribute("aria-expanded", "true");
  });

  it("T-036 审批卡穿透折叠并锁定点击：锁定期不篡改记忆态，裁决解除锁定后恢复原折叠态", async () => {
    const user = userEvent.setup({ delay: null });
    const onResolve = vi.fn();
    const s0 = step(0, { status: "running", toolCalls: [execTool("tu-approve", "running")] });
    const pendingCard = approval();

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[s0]} summary="正在运行 cargo test" />,
    );
    await user.click(screen.getByRole("button", { name: "切换为按步查看" }));
    await user.click(screen.getByRole("button", { name: "第 1 步" }));
    await user.click(screen.getByRole("button", { name: /正在运行 cargo test/ }));

    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[s0]}
        summary="正在运行 cargo test"
        approvalsByStepId={new Map([[s0.id, [pendingCard]]])}
        latestPendingApprovalKey="r-app:tu-approve"
        onResolveApproval={onResolve}
      />,
    );
    const outerLocked = screen.getByRole("button", { name: /正在运行 cargo test/ });
    const stepLocked = screen.getByRole("button", { name: "第 1 步" });
    expect(outerLocked).toHaveAttribute("aria-disabled", "true");
    expect(stepLocked).toHaveAttribute("aria-disabled", "true");
    expect(screen.getByRole("button", { name: "拒绝" })).toHaveFocus();

    await user.click(outerLocked);
    await user.click(stepLocked);
    expect(outerLocked).toHaveAttribute("aria-expanded", "true");

    const submittingCard = approval({ status: "submitting", submittedDecision: { kind: "approve_once" } });
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[s0]}
        summary="正在运行 cargo test"
        approvalsByStepId={new Map([[s0.id, [submittingCard]]])}
        latestPendingApprovalKey={null}
        onResolveApproval={onResolve}
      />,
    );
    expect(screen.getByRole("button", { name: "仅本次允许" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: /正在运行 cargo test/ }));
    expect(screen.getByRole("button", { name: /正在运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");

    const approvedCard = approval({ status: "approved", submittedDecision: { kind: "approve_once" } });
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[s0]}
        summary="正在运行 cargo test"
        approvalsByStepId={new Map([[s0.id, [approvedCard]]])}
        latestPendingApprovalKey={null}
        onResolveApproval={onResolve}
      />,
    );
    const unlockedOuter = screen.getByRole("button", { name: /正在运行 cargo test/ });
    expect(unlockedOuter).toHaveAttribute("aria-expanded", "false");
    expect(unlockedOuter).not.toHaveAttribute("aria-disabled");
    await user.click(unlockedOuter);
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "false");
  });

  it("T-036 步骤尚无匹配工具行时，步末兜底审批卡仍穿透渲染并聚焦“拒绝”", () => {
    const stepNoTools = step(0, { thinkingText: "准备读取工作区外文件", status: "running" });
    const highCard = approval({
      runId: "run-tail",
      toolUseId: "tu-unstarted",
      toolName: "read",
      arguments: { path: "/etc/shadow" },
      reason: "路径超出工作区",
    });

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
    const card = screen.getByRole("group", { name: "请求读取文件" });
    expect(within(card).queryByRole("button", { name: "本会话允许" })).toBeNull();
    expect(within(card).getByRole("button", { name: "拒绝" })).toHaveFocus();
  });

  it("T-036 多步流式收口至异常终态时，外层与全部步骤均默认展开", () => {
    const steps = [
      step(0, { toolCalls: [readTool("t0", "a.rs")] }),
      step(1, { toolCalls: [execTool("t1", "error")] }),
      step(2, { text: "达到步数上限前的最后一步", toolCalls: [readTool("t2", "b.rs")] }),
    ];
    const { rerender } = render(<StepTimeline running status="streaming" steps={steps} summary="正在生成" />);
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByRole("button", { name: "第 3 步" })).toHaveAttribute("aria-expanded", "true");

    for (const outcome of ["max_steps_exceeded", "cancelled", "failed"] as const) {
      rerender(<StepTimeline status={outcome} steps={steps} summary="异常终态 3 步" />);
      expect(screen.getByRole("button", { name: /异常终态 3 步/ })).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByRole("button", { name: "第 3 步" })).toHaveAttribute("aria-expanded", "true");
    }
  });

  it("外层先折叠时挂载的 running exec 在展开外层后自动展开一次，且 ExpandableRow 尊重预先手动关闭", async () => {
    const user = userEvent.setup({ delay: null });
    const s0Init = step(0, { status: "running" });
    const s0Running = step(0, { status: "running", toolCalls: [execTool("tu-delayed", "running")] });
    const { rerender } = render(<StepTimeline running status="streaming" steps={[s0Init]} summary="正在生成" />);

    await user.click(screen.getByRole("button", { name: "切换为按步查看" }));
    await user.click(screen.getByRole("button", { name: /正在生成/ }));
    rerender(<StepTimeline running status="streaming" steps={[s0Running]} summary="正在运行 cargo test" />);
    expect(screen.getByRole("button", { name: /^运行 cargo test/, hidden: true })).toHaveAttribute(
      "aria-expanded",
      "false",
    );

    await user.click(screen.getByRole("button", { name: /正在运行 cargo test/ }));
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");

    rerender(
      <StepTimeline
        status="completed"
        steps={[step(0, { toolCalls: [execTool("tu-delayed", "completed")] })]}
        summary="已完成 1 步"
      />,
    );
    const execBtn = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(execBtn).toHaveAttribute("aria-expanded", "true");
    await user.click(execBtn);
    expect(execBtn).toHaveAttribute("aria-expanded", "false");

    // ToolRow：在 autoExpand 激活前被手动展开再收起，后续 autoExpand 转真时不覆盖。
    const preCall = execTool("tu-pre-manual", "running", "bun test");
    const preStep = step(1, { status: "running", toolCalls: [preCall] });
    const standalone = render(
      <ul>
        <ToolRow step={preStep} call={preCall} nowMs={1000} stepVisible={false} approvals={[]} latestPendingApprovalKey={null} onResolveApproval={vi.fn()} />
      </ul>,
    );
    const preBtn = within(standalone.container).getByRole("button", { name: /^运行 bun test/ });
    await user.click(preBtn);
    await user.click(preBtn);
    standalone.rerender(
      <ul>
        <ToolRow step={preStep} call={preCall} nowMs={1200} stepVisible approvals={[]} latestPendingApprovalKey={null} onResolveApproval={vi.fn()} />
      </ul>,
    );
    expect(preBtn).toHaveAttribute("aria-expanded", "false");
  });
});
