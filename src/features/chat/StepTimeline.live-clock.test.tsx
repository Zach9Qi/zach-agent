import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import { applyStepEvent } from "./timeline/step-reducer";
import { StepTimeline } from "./timeline/StepTimeline";

describe("StepTimeline 实时计时、审批暂停续跑与两阶段自动展开", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("流式按秒表推进并在 completed/unmount 后停止定时器，同时流首不虚构 ↓0", () => {
    vi.useFakeTimers();
    vi.setSystemTime(10_000);

    let steps = applyStepEvent([], "r-live", { type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" }, 9500);
    steps = applyStepEvent(steps, "r-live", { type: "model_progress", stepIndex: 0, usage: { inputTokens: 1200 } }, 9700);

    const { rerender, unmount } = render(
      <StepTimeline running status="streaming" steps={steps} summary="等待模型响应" />,
    );
    expect(vi.getTimerCount()).toBeGreaterThan(0);
    const status = screen.getByRole("status");
    expect(status).toHaveTextContent("0.5s");
    expect(status).toHaveTextContent("↑1.2k");
    expect(status).not.toHaveTextContent("↓0");

    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(screen.getByRole("button", { name: /^第 1 步/ })).toHaveTextContent("等待首字 0.5s");

    act(() => {
      vi.advanceTimersByTime(300);
    });
    expect(screen.getByRole("status")).toHaveTextContent("0.8s");

    steps = applyStepEvent(steps, "r-live", { type: "model_progress", stepIndex: 0, firstTokenMs: 350 }, 9850);
    rerender(<StepTimeline running status="streaming" steps={steps} summary="正在生成" />);
    expect(screen.getByRole("button", { name: /^第 1 步/ })).toHaveTextContent("首字 350ms");

    unmount();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("审批挂起暂停计时并冻结为静态耗时、批准后连续续跑不回跳 0.0s", () => {
    vi.useFakeTimers();
    vi.setSystemTime(20_000);

    let steps = applyStepEvent([], "run-ap", { type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" }, 20_000);
    steps = applyStepEvent(steps, "run-ap", { type: "tool_call_started", stepIndex: 0, toolUseId: "tu-done", toolName: "read", arguments: { path: "README.md" } }, 20_050);
    steps = applyStepEvent(steps, "run-ap", { type: "tool_call_finished", stepIndex: 0, toolUseId: "tu-done", toolName: "read", output: { content: [{ type: "text", text: "1| ok" }], isError: false }, durationMs: 180 }, 20_230);
    steps = applyStepEvent(steps, "run-ap", { type: "tool_call_started", stepIndex: 0, toolUseId: "tu-wait", toolName: "exec", arguments: { command: "cargo test" } }, 20_300);

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={steps} summary="正在运行 cargo test" />,
    );
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    act(() => {
      vi.advanceTimersByTime(700);
    });
    expect(screen.getByRole("status")).toHaveTextContent("0.7s");
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveTextContent("0.4s");

    steps = applyStepEvent(
      steps,
      "run-ap",
      { type: "approval_requested", stepIndex: 0, toolUseId: "tu-wait", toolName: "exec", arguments: { command: "cargo test" }, reason: "需确认", rememberOptions: [] },
      20_700,
    );
    const pendingCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "run-ap",
      stepIndex: 0,
      toolUseId: "tu-wait",
      toolName: "exec",
      arguments: { command: "cargo test" },
      reason: "需确认",
      rememberOptions: [],
      status: "pending",
    };
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={steps}
        summary="等待审批"
        hasPendingApproval
        approvalsByStepId={new Map([[steps[0]?.id ?? "", [pendingCard]]])}
        latestPendingApprovalKey="run-ap:tu-wait"
      />,
    );
    expect(vi.getTimerCount()).toBe(0);
    expect(screen.getByRole("status")).toHaveTextContent("0.7s");
    expect(screen.getByRole("button", { name: /^第 1 步/ })).not.toHaveTextContent("等待审批");
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveTextContent("0.4s");
    expect(screen.queryByRole("alert")).toBeNull();

    act(() => {
      vi.advanceTimersByTime(5000);
    });
    expect(screen.getByRole("status")).toHaveTextContent("0.7s");

    steps = applyStepEvent(steps, "run-ap", { type: "approval_resolved", stepIndex: 0, toolUseId: "tu-wait", approved: true }, 25_700);
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={steps}
        summary="正在运行 cargo test"
        hasPendingApproval={false}
        approvalsByStepId={new Map([[steps[0]?.id ?? "", [{ ...pendingCard, status: "approved", submittedDecision: { kind: "approve_once" } }]]])}
        latestPendingApprovalKey={null}
      />,
    );
    expect(vi.getTimerCount()).toBeGreaterThan(0);
    expect(screen.getByRole("status")).toHaveTextContent("0.7s");
    act(() => {
      vi.advanceTimersByTime(200);
    });
    expect(screen.getByRole("button", { name: /^第 1 步/ })).toHaveTextContent("0.9s");
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveTextContent("0.6s");
  });

  it("缺 startedAtMs 不虚构 0.0s；无挂卡兜底 pausedAtMs 在过程与按步视图均显示静态等待审批", () => {
    const untimed: TimelineStep[] = [
      { id: "u:0", stepIndex: 0, model: "claude-sonnet-4-5", toolCalls: [], status: "running" },
      { id: "u:1", stepIndex: 1, thinkingText: "分析", toolCalls: [], status: "running" },
      { id: "u:2", stepIndex: 2, toolCalls: [{ toolUseId: "tu-u", toolName: "read", arguments: { path: "README.md" }, status: "running" }], status: "running" },
    ];
    const { unmount } = render(<StepTimeline running status="streaming" steps={untimed} summary="正在读取 README.md" />);
    expect(document.body.textContent).not.toContain("0.0s");
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(document.body.textContent).not.toContain("0.0s");
    unmount();

    const detached: TimelineStep[] = [
      { id: "d:0", stepIndex: 0, startedAtMs: 1000, pausedAtMs: 1500, toolCalls: [{ toolUseId: "tu-d", toolName: "read", arguments: { path: "README.md" }, startedAtMs: 1200, pausedAtMs: 1500, status: "running" }], status: "running" },
      { id: "d:1", stepIndex: 1, startedAtMs: 2000, pausedAtMs: 2400, thinkingText: "分析安全边界", toolCalls: [], status: "running" },
    ];
    const detachedView = render(
      <StepTimeline running status="streaming" steps={detached} summary="等待审批" hasPendingApproval />,
    );
    expect(detachedView.getByRole("button", { name: /^读取 README\.md/ })).toHaveTextContent("等待审批");
    expect(detachedView.getByRole("button", { name: /^思考 分析安全边界/ })).toHaveTextContent("等待审批");
    fireEvent.click(detachedView.getByRole("button", { name: "切换为按步查看" }));
    expect(detachedView.getByRole("button", { name: /^读取 README\.md/ })).toHaveTextContent("等待审批");
    expect(detachedView.getByRole("button", { name: /^推理 分析安全边界/ })).toHaveTextContent("等待审批");
  });

  it("T-051 exec 两阶段事件序暂收自动展开、获批恢复、拒绝不弹开且尊重手动展开", async () => {
    const user = userEvent.setup({ delay: null });
    const call: TimelineStep["toolCalls"][number] = { toolUseId: "tu-ex", toolName: "exec", arguments: { command: "cargo test" }, startedAtMs: 1000, status: "running" };
    const step: TimelineStep = { id: "e:0", stepIndex: 0, startedAtMs: 500, toolCalls: [call], status: "running" };
    const card: ApprovalCardItem = { sessionId: "s1", runId: "e", stepIndex: 0, toolUseId: "tu-ex", toolName: "exec", arguments: { command: "cargo test" }, reason: "需确认", rememberOptions: [], status: "pending" };

    const { rerender } = render(<StepTimeline running status="streaming" steps={[step]} summary="正在运行 cargo test" />);
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");

    const paused = { ...step, pausedAtMs: 1020, toolCalls: [{ ...call, pausedAtMs: 1020 }] };
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[paused]}
        summary="等待审批"
        hasPendingApproval
        approvalsByStepId={new Map([[step.id, [card]]])}
        latestPendingApprovalKey="e:tu-ex"
      />,
    );
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "false");

    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[step]}
        summary="正在运行 cargo test"
        hasPendingApproval={false}
        approvalsByStepId={new Map([[step.id, [{ ...card, status: "approved", submittedDecision: { kind: "approve_once" } }]]])}
        latestPendingApprovalKey={null}
      />,
    );
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");

    rerender(
      <StepTimeline
        running={false}
        status="completed"
        steps={[{ ...step, toolCalls: [{ ...call, status: "error" }], status: "completed" }]}
        summary="已完成 1 步"
        approvalsByStepId={new Map([[step.id, [{ ...card, status: "denied" }]]])}
      />,
    );
    await user.click(screen.getByRole("button", { name: /已完成 1 步/ }));
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "false");

    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[paused]}
        summary="等待审批"
        hasPendingApproval
        approvalsByStepId={new Map([[step.id, [card]]])}
        latestPendingApprovalKey="e:tu-ex"
      />,
    );
    await user.click(screen.getByRole("button", { name: /^运行 cargo test/ }));
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");
  });

  it("T-171 重试等待态按整秒倒计时递减至即将重试，缺 startedAtMs 仍驱动且 step_retry_resolved 后停止定时器", () => {
    vi.useFakeTimers();
    vi.setSystemTime(50_000);

    // 即使运行步尚无 startedAtMs，存在 retryWait 时也必须开启时钟驱动每秒倒计时。
    const untimedRetryStep: TimelineStep = {
      id: "r-wait:step:0",
      stepIndex: 0,
      status: "running",
      toolCalls: [],
      retryWait: {
        attemptIndex: 1,
        maxAttempts: 5,
        delayMs: 3_000,
        scheduledAtMs: 50_000,
        reason: "上游连接中断，准备重连",
        recovery: "transient_transport",
      },
    };

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[untimedRetryStep]} summary="等待重试" />,
    );
    expect(vi.getTimerCount()).toBeGreaterThan(0);
    expect(screen.getByText("等待重试 · 第 2/5 次尝试 · 剩余 3s")).toBeVisible();

    // 子秒推进（400ms）保持整秒显示不抖动，满 1s 后递减至 2s → 1s → 即将重试。
    act(() => {
      vi.advanceTimersByTime(400);
    });
    expect(screen.getByText("等待重试 · 第 2/5 次尝试 · 剩余 3s")).toBeVisible();

    act(() => {
      vi.advanceTimersByTime(600);
    });
    expect(screen.getByText("等待重试 · 第 2/5 次尝试 · 剩余 2s")).toBeVisible();

    act(() => {
      vi.advanceTimersByTime(1_000);
    });
    expect(screen.getByText("等待重试 · 第 2/5 次尝试 · 剩余 1s")).toBeVisible();

    act(() => {
      vi.advanceTimersByTime(1_000);
    });
    expect(screen.getByText("等待重试 · 第 2/5 次尝试 · 即将重试")).toBeVisible();

    // step_retry_resolved 清除等待态后立即退场并释放后台定时器（无其他计时目标）。
    const resolvedUntimed = applyStepEvent(
      [untimedRetryStep],
      "r-wait",
      { type: "step_retry_resolved", stepIndex: 0, attemptIndex: 1, resolution: "triggered" },
      53_000,
    );
    rerender(
      <StepTimeline running status="streaming" steps={resolvedUntimed} summary="等待模型响应" />,
    );
    expect(screen.queryByText(/等待重试 · 第/)).toBeNull();
    expect(vi.getTimerCount()).toBe(0);

    // 经 applyStepEvent 完整事件链验证 scheduledAtMs 与倒计时归零后清除。
    let liveSteps = applyStepEvent([], "r-ev", { type: "step_started", stepIndex: 0, model: "gpt-5" }, 53_000);
    liveSteps = applyStepEvent(
      liveSteps,
      "r-ev",
      {
        type: "step_retry_scheduled",
        stepIndex: 0,
        attemptIndex: 2,
        maxAttempts: 5,
        delayMs: 2_000,
        reason: "服务限流",
        recovery: "rate_limited_or_overloaded",
        resetDraft: false,
      },
      53_000,
    );
    rerender(<StepTimeline running status="streaming" steps={liveSteps} summary="等待重试" />);
    expect(screen.getByText("等待重试 · 第 3/5 次尝试 · 剩余 2s")).toBeVisible();

    act(() => {
      vi.advanceTimersByTime(1_000);
    });
    expect(screen.getByText("等待重试 · 第 3/5 次尝试 · 剩余 1s")).toBeVisible();

    liveSteps = applyStepEvent(
      liveSteps,
      "r-ev",
      { type: "step_retry_resolved", stepIndex: 0, attemptIndex: 2, resolution: "skipped_wait" },
      54_000,
    );
    rerender(<StepTimeline running status="streaming" steps={liveSteps} summary="等待模型响应" />);
    expect(screen.queryByText(/等待重试 · 第/)).toBeNull();
  });
});
