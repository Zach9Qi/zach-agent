import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import { applyStepEvent } from "./timeline/step-reducer";
import { StepTimeline } from "./timeline/StepTimeline";

describe("StepTimeline 实时秒表、Anthropic 流首无 ↓0 与审批挂起暂停/恢复", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("等待首字跳动 X.Xs、Anthropic 流首仅展示真实上行绝不虚构 ↓0、首字到达即锁精确 ms 且 model_finished 补齐速率与 ↓", () => {
    vi.useFakeTimers();
    vi.setSystemTime(10_000);

    // 1. step_started 尚未收到首字：顶部与步头同步实时秒表，次行展示“等待首字 X.Xs”。
    let steps = applyStepEvent(
      [],
      "run-live",
      { type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" },
      10_000,
    );
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={steps} summary="等待模型响应" />,
    );
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));

    expect(screen.getByRole("status")).toHaveTextContent("等待模型响应");
    expect(document.querySelector("[data-summary-duration]")).toHaveTextContent("0.0s");
    expect(document.querySelector('[data-metric-group="timing"]')).toHaveTextContent("等待首字 0.0s");
    expect(document.querySelector('[data-timeline-row="model"] [data-row-metric]')).toHaveTextContent("0.0s");
    expect(document.querySelector('[data-metric-group="tokens"]')).toBeNull();
    expect(vi.getTimerCount()).toBe(1);

    act(() => {
      vi.advanceTimersByTime(300);
    });
    expect(document.querySelector("[data-summary-duration]")).toHaveTextContent("0.3s");
    expect(document.querySelector("[data-step-duration]")).toHaveTextContent("0.3s");
    expect(document.querySelector('[data-metric-group="timing"]')).toHaveTextContent("等待首字 0.3s");
    expect(document.querySelector('[data-timeline-row="model"] [data-row-metric]')).toHaveTextContent("0.3s");

    // 2. Anthropic message_start 仅带来真实上行 + 缓存读：绝不出现虚构 ↓0。
    steps = applyStepEvent(
      steps,
      "run-live",
      {
        type: "model_progress",
        stepIndex: 0,
        model: "claude-sonnet-4-5-20250929",
        usage: { inputTokens: 1500, cacheReadTokens: 1000 },
      },
      10_300,
    );
    rerender(<StepTimeline running status="streaming" steps={steps} summary="等待模型响应" />);
    const summaryTokenGroup = document.querySelector('[data-token-scope="summary"]') as HTMLElement;
    const stepTokenGroup = document.querySelector('[data-token-scope="step"]') as HTMLElement;
    expect(summaryTokenGroup).toHaveTextContent("↑1.5k");
    expect(summaryTokenGroup.querySelector('[data-token-direction="output"]')).toBeNull();
    expect(stepTokenGroup).toHaveTextContent("↑1.5k");
    expect(stepTokenGroup.querySelector('[data-token-direction="output"]')).toBeNull();
    // T-055：流首 liveUsage 已含缓存读，步头立即给出命中率。
    expect(document.querySelector('[data-metric-group="cache"]')).toHaveTextContent("缓存 67%");

    // 3. 首个内容块到达并收到 firstTokenMs=320：次行即刻锁定“首字 320ms”，整步耗时继续跳动。
    steps = applyStepEvent(
      steps,
      "run-live",
      { type: "model_progress", stepIndex: 0, firstTokenMs: 320 },
      10_320,
    );
    steps = applyStepEvent(
      steps,
      "run-live",
      { type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "正在推理方案" },
      10_320,
    );
    rerender(<StepTimeline running status="streaming" steps={steps} summary="正在思考" />);
    expect(document.querySelector('[data-metric-group="timing"]')).toHaveTextContent("首字 320ms");
    expect(document.querySelector('[data-metric-group="timing"]')).not.toHaveTextContent("等待首字");

    act(() => {
      vi.advanceTimersByTime(500);
    });
    // 整步与推理行继续跳动至 0.8s，首字保持锁定 320ms。
    expect(document.querySelector("[data-step-duration]")).toHaveTextContent("0.8s");
    expect(document.querySelector('[data-timeline-row="reasoning"] [data-row-metric]')).toHaveTextContent(
      "0.8s",
    );

    // 4. model_finished 到达：刷新精确速率与完整 ↑/↓；step_finished 后停止全部定时器。
    steps = applyStepEvent(
      steps,
      "run-live",
      {
        type: "model_finished",
        stepIndex: 0,
        model: "claude-sonnet-4-5-20250929",
        firstTokenMs: 320,
        modelDurationMs: 1320,
        usage: { inputTokens: 1500, outputTokens: 100, cacheReadTokens: 1000 },
        stopReason: { kind: "end_turn" },
      },
      11_320,
    );
    rerender(<StepTimeline running status="streaming" steps={steps} summary="正在生成" />);
    expect(document.querySelector('[data-metric-group="timing"]')).toHaveTextContent(
      "首字 320ms 100 tok/s",
    );
    expect(document.querySelector('[data-token-scope="step"]')).toHaveTextContent("↑1.5k ↓100");
    expect(document.querySelector('[data-token-scope="summary"]')).toHaveTextContent("↑1.5k ↓100");

    steps = applyStepEvent(
      steps,
      "run-live",
      {
        type: "step_finished",
        stepIndex: 0,
        durationMs: 1350,
        usage: { inputTokens: 1500, outputTokens: 100, cacheReadTokens: 1000 },
      },
      11_350,
    );
    rerender(<StepTimeline status="completed" steps={steps} summary="已完成 1 步" />);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("审批挂起期间汇总条/步头/工具行统一暂停并呈中性等待审批，同一步已完成工具保留 durationMs，审批批准后从 0.4s 连续续跑", () => {
    vi.useFakeTimers();
    vi.setSystemTime(20_000);
    // 仅追踪本时钟创建的 100ms interval（排除 jsdom focus fixup 内部渲染定时器）。
    const activeClockIntervals = new Set<number>();
    const origSetInterval = window.setInterval.bind(window);
    const origClearInterval = window.clearInterval.bind(window);
    vi.spyOn(window, "setInterval").mockImplementation(((
      handler: TimerHandler,
      timeout?: number,
      ...args: unknown[]
    ) => {
      const id = origSetInterval(handler, timeout, ...args);
      if (timeout === 100) activeClockIntervals.add(id);
      return id;
    }) as typeof window.setInterval);
    vi.spyOn(window, "clearInterval").mockImplementation(((id?: number) => {
      if (id !== undefined) activeClockIntervals.delete(id);
      origClearInterval(id);
    }) as typeof window.clearInterval);

    let steps = applyStepEvent(
      [],
      "run-ap",
      { type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" },
      20_000,
    );
    // 先执行并完成工具 1（180ms）。
    steps = applyStepEvent(
      steps,
      "run-ap",
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-done",
        toolName: "read",
        arguments: { path: "README.md" },
      },
      20_050,
    );
    steps = applyStepEvent(
      steps,
      "run-ap",
      {
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-done",
        toolName: "read",
        output: { content: [{ type: "text", text: "1| ok" }], isError: false },
        durationMs: 180,
      },
      20_230,
    );
    // 在 t=20_000+400 附近启动需审批的工具 2 并运行 400ms。
    steps = applyStepEvent(
      steps,
      "run-ap",
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-wait",
        toolName: "exec",
        arguments: { command: "cargo test" },
      },
      20_300,
    );

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={steps} summary="正在运行 cargo test" />,
    );
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(activeClockIntervals.size).toBe(1);
    act(() => {
      vi.advanceTimersByTime(700);
    });
    // 当前系统时间 20_700：步已运行 0.7s，工具 2 已运行 0.4s，工具 1 保持 180ms。
    expect(document.querySelector("[data-summary-duration]")).toHaveTextContent("0.7s");
    expect(document.querySelector("[data-step-duration]")).toHaveTextContent("0.7s");
    const toolMetricsBefore = Array.from(
      document.querySelectorAll('[data-timeline-row="tool"] [data-row-metric]'),
    );
    expect(toolMetricsBefore[0]).toHaveTextContent("180ms");
    expect(toolMetricsBefore[1]).toHaveTextContent("0.4s");

    // 在 t=20_700 触发审批挂起：暂停计时，停止后台 interval，三处显示中性“等待审批”。
    steps = applyStepEvent(
      steps,
      "run-ap",
      {
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-wait",
        toolName: "exec",
        arguments: { command: "cargo test" },
        reason: "执行测试命令需确认",
        rememberOptions: [],
      },
      20_700,
    );
    const pendingCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "run-ap",
      stepIndex: 0,
      toolUseId: "tu-wait",
      toolName: "exec",
      arguments: { command: "cargo test" },
      reason: "执行测试命令需确认",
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
    expect(activeClockIntervals.size).toBe(0);
    expect(document.querySelector("[data-summary-duration]")).toHaveTextContent("0.7s");
    // T-051 去重：仅顶部汇总条显示“等待审批”与呼吸点；步头与已挂卡工具行显示静态冻结耗时，无多余“等待审批”与呼吸点。
    expect(document.querySelector("[data-step-duration]")).toHaveTextContent("0.7s");
    expect(document.querySelector('[data-timeline-step="run-ap:step:0"] .animate-breathe')).toBeNull();

    const toolMetricsPaused = Array.from(
      document.querySelectorAll('[data-timeline-row="tool"] [data-row-metric]'),
    );
    expect(toolMetricsPaused[0]).toHaveTextContent("180ms");
    expect(toolMetricsPaused[1]).toHaveTextContent("0.4s");
    expect(toolMetricsPaused[1]?.querySelector(".animate-breathe")).toBeNull();
    // 挂起等待期间卡片外不产生告警语义，步头与已挂卡工具行不重复显示“等待审批”。
    expect(document.querySelector('[data-timeline-step="run-ap:step:0"]')).not.toHaveTextContent("等待审批");
    const alertsOutsideCard = Array.from(document.querySelectorAll('[role="alert"]')).filter(
      (node) => node.closest("[data-approval-card]") === null,
    );
    expect(alertsOutsideCard).toHaveLength(0);

    // 挂起等待 5000ms：计时严格静止在 0.7s。
    act(() => {
      vi.advanceTimersByTime(5000);
    });
    expect(document.querySelector("[data-summary-duration]")).toHaveTextContent("0.7s");

    // 在 t=25_700 审批批准恢复：不推进定时器，恢复首帧立刻从 0.7s（步）/ 0.4s（工具）连续续跑，绝不闪现 0.0s。
    steps = applyStepEvent(
      steps,
      "run-ap",
      {
        type: "approval_resolved",
        stepIndex: 0,
        toolUseId: "tu-wait",
        approved: true,
      },
      25_700,
    );
    const approvedCard: ApprovalCardItem = { ...pendingCard, status: "approved", submittedDecision: { kind: "approve_once" } };
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={steps}
        summary="正在运行 cargo test"
        hasPendingApproval={false}
        approvalsByStepId={new Map([[steps[0]?.id ?? "", [approvedCard]]])}
        latestPendingApprovalKey={null}
      />,
    );
    expect(activeClockIntervals.size).toBe(1);
    expect(document.querySelector("[data-summary-duration]")).toHaveTextContent("0.7s");
    expect(document.querySelector("[data-step-duration]")).toHaveTextContent("0.7s");
    const toolMetricsResumed = Array.from(
      document.querySelectorAll('[data-timeline-row="tool"] [data-row-metric]'),
    );
    expect(toolMetricsResumed[0]).toHaveTextContent("180ms");
    expect(toolMetricsResumed[1]).toHaveTextContent("0.4s");

    // 再跑 200ms：步到 0.9s，工具 2 到 0.6s。
    act(() => {
      vi.advanceTimersByTime(200);
    });
    expect(document.querySelector("[data-step-duration]")).toHaveTextContent("0.9s");
    expect(
      document.querySelectorAll('[data-timeline-row="tool"] [data-row-metric]')[1],
    ).toHaveTextContent("0.6s");
  });

  it("运行中 summary 含中点分隔符（如带 cwd 的终端命令）仍完整渲染顶部耗时与 Token 微分组", () => {
    vi.useFakeTimers();
    vi.setSystemTime(30_000);

    const runningStep: TimelineStep = {
      id: "r-dot:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5",
      startedAtMs: 29_500,
      liveUsage: { inputTokens: 1200 },
      toolCalls: [
        {
          toolUseId: "tu-cwd",
          toolName: "exec",
          arguments: { command: "echo a · b", cwd: "crates/agent-core" },
          startedAtMs: 29_700,
          status: "running",
        },
      ],
      status: "running",
    };

    render(
      <StepTimeline
        running
        status="streaming"
        steps={[runningStep]}
        summary="正在运行 echo a · b · crates/agent-core"
      />,
    );

    const status = screen.getByRole("status");
    expect(status).toHaveTextContent("正在运行 echo a · b · crates/agent-core");
    expect(status.querySelector("[data-summary-duration]")).toHaveTextContent("0.5s");
    expect(status.querySelector('[data-token-scope="summary"]')).toHaveTextContent("↑1.2k");
    expect(status.querySelector('[data-token-direction="output"]')).toBeNull();
  });

  it("缺失 startedAtMs 的运行步与工具/推理/模型行仅显示呼吸点，绝不虚构 0.0s", () => {
    const untimedSteps: TimelineStep[] = [
      {
        id: "r-untimed:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        toolCalls: [],
        status: "running",
      },
      {
        id: "r-untimed:step:1",
        stepIndex: 1,
        thinkingText: "正在分析",
        toolCalls: [],
        status: "running",
      },
      {
        id: "r-untimed:step:2",
        stepIndex: 2,
        toolCalls: [
          {
            toolUseId: "tu-untimed",
            toolName: "read",
            arguments: { path: "README.md" },
            status: "running",
          },
        ],
        status: "running",
      },
    ];

    render(
      <StepTimeline running status="streaming" steps={untimedSteps} summary="正在读取 README.md" />,
    );

    expect(document.querySelector("[data-summary-duration]")).toBeNull();
    expect(document.body.textContent).not.toContain("0.0s");
    // 切至按步视图核验步头与推理/模型/工具三类子行缺 startedAtMs 时均保留呼吸点且绝不虚构 0.0s。
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(document.querySelectorAll("[data-step-duration]")).toHaveLength(0);
    expect(document.querySelectorAll("[data-row-metric]")).toHaveLength(0);
    expect(document.querySelector('[data-metric-group="timing"]')).toBeNull();
    expect(document.body.textContent).not.toContain("0.0s");
    // 缺 startedAtMs 时各行仍保留呼吸点指示运行态。
    expect(document.querySelectorAll('[data-timeline-row="model"] .animate-breathe')).toHaveLength(1);
    expect(document.querySelectorAll('[data-timeline-row="reasoning"] .animate-breathe')).toHaveLength(1);
    expect(document.querySelectorAll('[data-timeline-row="tool"] .animate-breathe')).toHaveLength(1);
  });

  it("T-051 刚启动即被审批拦截的工具行（< 100ms）右侧留白，不渲染 0.0s、等待审批或多余呼吸点", () => {
    const step: TimelineStep = {
      id: "r-quick:step:0",
      stepIndex: 0,
      startedAtMs: 1000,
      pausedAtMs: 3000,
      toolCalls: [
        {
          toolUseId: "tu-list",
          toolName: "find",
          arguments: { path: "." },
          startedAtMs: 2980,
          pausedAtMs: 3000,
          status: "running",
        },
      ],
      status: "running",
    };
    const pendingCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "r-quick",
      stepIndex: 0,
      toolUseId: "tu-list",
      toolName: "find",
      arguments: { path: "." },
      reason: "工具 `find` 未命中任何放行规则，按默认策略需人工审批",
      rememberOptions: [],
      status: "pending",
    };

    render(
      <StepTimeline
        running
        status="streaming"
        steps={[step]}
        summary="等待审批"
        hasPendingApproval
        workspaceRoot={"C:\\work\\zach-agent"}
        approvalsByStepId={new Map([[step.id, [pendingCard]]])}
        latestPendingApprovalKey="r-quick:tu-list"
      />,
    );

    // 仅顶部汇总条带 1 个呼吸点与“等待审批”。
    expect(screen.getByRole("status")).toHaveTextContent("等待审批");
    expect(document.querySelectorAll("[data-step-timeline] .animate-breathe")).toHaveLength(1);
    // 刚启动（20ms < 100ms）即拦截的工具行右侧完全留白。
    expect(document.querySelector('[data-timeline-row="tool"] [data-row-metric]')).toBeNull();
    expect(document.body.textContent).not.toContain("0.0s");
    // 审批卡展示还原后的工作区路径。
    const card = screen.getByRole("group", { name: "请求查找工作区文件" });
    expect(card.querySelector("pre")).toHaveTextContent("C:\\work\\zach-agent");
    // 切入按步视图核验步头右侧静态冻结耗时 2.0s 且不重复“等待审批”。
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(document.querySelector("[data-step-duration]")).toHaveTextContent("2.0s");
    expect(document.querySelectorAll("[data-step-timeline] .animate-breathe")).toHaveLength(1);
  });

  it("T-051 exec 两阶段事件序（先 tool_call_started 再 approval_requested）暂收自动展开，获批恢复、拒绝不弹开且尊重手动展开", async () => {
    const runningCall: TimelineStep["toolCalls"][number] = {
      toolUseId: "tu-exec-wait",
      toolName: "exec",
      arguments: { command: "cargo test" },
      startedAtMs: 1000,
      status: "running",
    };
    const runningStep: TimelineStep = {
      id: "r-exec:step:0",
      stepIndex: 0,
      startedAtMs: 500,
      toolCalls: [runningCall],
      status: "running",
    };
    const pendingCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "r-exec",
      stepIndex: 0,
      toolUseId: "tu-exec-wait",
      toolName: "exec",
      arguments: { command: "cargo test" },
      reason: "执行终端命令需确认",
      rememberOptions: [],
      status: "pending",
    };

    // 阶段 1：先收到 tool_call_started(running)，自动展开为 "auto"。
    const { rerender } = render(
      <StepTimeline
        running
        status="streaming"
        steps={[runningStep]}
        summary="正在运行 cargo test"
      />,
    );
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");

    // 阶段 2：下一帧 approval_requested 到达，暂收空的“执行中”详情块。
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[
          {
            ...runningStep,
            pausedAtMs: 1020,
            toolCalls: [{ ...runningCall, pausedAtMs: 1020 }],
          },
        ]}
        summary="等待审批"
        hasPendingApproval
        approvalsByStepId={new Map([[runningStep.id, [pendingCard]]])}
        latestPendingApprovalKey="r-exec:tu-exec-wait"
      />,
    );
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "false");

    // 阶段 3a：获批恢复运行，autoExpand 重新激活自动展开。
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[runningStep]}
        summary="正在运行 cargo test"
        hasPendingApproval={false}
        approvalsByStepId={
          new Map([[runningStep.id, [{ ...pendingCard, status: "approved", submittedDecision: { kind: "approve_once" } }]]])
        }
        latestPendingApprovalKey={null}
      />,
    );
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");

    // 阶段 3b：若再次进入审批挂起后被拒绝结束（从未重新运行），详情块不得自动弹开。
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[
          {
            ...runningStep,
            pausedAtMs: 2000,
            toolCalls: [{ ...runningCall, pausedAtMs: 2000 }],
          },
        ]}
        summary="等待审批"
        hasPendingApproval
        approvalsByStepId={new Map([[runningStep.id, [pendingCard]]])}
        latestPendingApprovalKey="r-exec:tu-exec-wait"
      />,
    );
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "false");
    rerender(
      <StepTimeline
        running={false}
        status="completed"
        steps={[
          {
            ...runningStep,
            toolCalls: [{ ...runningCall, status: "error" }],
            status: "completed",
          },
        ]}
        summary="已完成 1 步"
        hasPendingApproval={false}
        approvalsByStepId={
          new Map([[runningStep.id, [{ ...pendingCard, status: "denied" }]]])
        }
        latestPendingApprovalKey={null}
      />,
    );
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /已完成 1 步/ }));
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "false");

    // 阶段 4：挂起期间用户主动点开详情，始终尊重手动选择不强行收回。
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[
          {
            ...runningStep,
            pausedAtMs: 3000,
            toolCalls: [{ ...runningCall, pausedAtMs: 3000 }],
          },
        ]}
        summary="等待审批"
        hasPendingApproval
        approvalsByStepId={new Map([[runningStep.id, [pendingCard]]])}
        latestPendingApprovalKey="r-exec:tu-exec-wait"
      />,
    );
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /^运行 cargo test/ }));
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");
  });

  it("T-051 无挂卡兜底审批暂停分支：工具行或推理行带 pausedAtMs 但无同 toolUseId 审批卡时显示静态“等待审批”且无呼吸点", () => {
    const pausedToolStep: TimelineStep = {
      id: "r-fallback:step:0",
      stepIndex: 0,
      startedAtMs: 1000,
      pausedAtMs: 1500,
      toolCalls: [
        {
          toolUseId: "tu-detached",
          toolName: "read",
          arguments: { path: "README.md" },
          startedAtMs: 1200,
          pausedAtMs: 1500,
          status: "running",
        },
      ],
      status: "running",
    };
    const pausedReasoningStep: TimelineStep = {
      id: "r-fallback:step:1",
      stepIndex: 1,
      startedAtMs: 2000,
      pausedAtMs: 2400,
      thinkingText: "分析安全边界",
      toolCalls: [],
      status: "running",
    };

    render(
      <StepTimeline
        running
        status="streaming"
        steps={[pausedToolStep, pausedReasoningStep]}
        summary="等待审批"
        hasPendingApproval
      />,
    );

    // 过程叙事流下：工具行与思考行均呈静态“等待审批”且无呼吸点。
    const processToolMetric = document.querySelector('[data-timeline-row="tool"] [data-row-metric]');
    expect(processToolMetric).toHaveTextContent("等待审批");
    expect(processToolMetric?.querySelector(".animate-breathe")).toBeNull();
    const processThinkingMetric = document.querySelector(
      '[data-process-block="thinking"] [data-row-metric]',
    );
    expect(processThinkingMetric).toHaveTextContent("等待审批");
    expect(processThinkingMetric?.querySelector(".animate-breathe")).toBeNull();

    // 切至按步视图下：工具行与推理行同样呈静态“等待审批”且无呼吸点。
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const toolMetric = document.querySelector('[data-timeline-row="tool"] [data-row-metric]');
    expect(toolMetric).toHaveTextContent("等待审批");
    expect(toolMetric?.querySelector(".animate-breathe")).toBeNull();
    const reasoningMetric = document.querySelector('[data-timeline-row="reasoning"] [data-row-metric]');
    expect(reasoningMetric).toHaveTextContent("等待审批");
    expect(reasoningMetric?.querySelector(".animate-breathe")).toBeNull();
  });

  it("跨分钟与跨小时的运行中实时秒表与终态汇总/步骤/详情自适应展示分时且保留精确悬停提示", () => {
    vi.useFakeTimers();
    vi.setSystemTime(200_000);

    const runningStep: TimelineStep = {
      id: "r-long:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5",
      startedAtMs: 75_000, // 运行 125s -> 2m 05s
      toolCalls: [],
      status: "running",
    };

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[runningStep]} summary="等待模型响应" />,
    );
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(document.querySelector("[data-summary-duration]")).toHaveTextContent("2m 05s");
    expect(document.querySelector("[data-step-duration]")).toHaveTextContent("2m 05s");
    expect(document.querySelector('[data-metric-group="timing"]')).toHaveTextContent("等待首字 2m 05s");

    // 切入超 1 小时终态：汇总条与步头紧凑显示时分，悬停提示与展开详情保留秒级精度。
    const completedStep: TimelineStep = {
      id: "r-long:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5",
      thinkingText: "分析构建日志",
      firstTokenMs: 65_000,
      modelDurationMs: 135_000,
      durationMs: 3_912_000,
      toolCalls: [
        {
          toolUseId: "tu-long",
          toolName: "exec",
          arguments: { command: "cargo test" },
          durationMs: 120_000,
          status: "completed",
        },
      ],
      status: "completed",
    };

    rerender(<StepTimeline status="completed" steps={[completedStep]} summary="已完成 1 步" />);
    const summaryDuration = document.querySelector("[data-summary-duration]") as HTMLElement;
    expect(summaryDuration).toHaveTextContent("1h 05m");
    expect(summaryDuration).toHaveAttribute("title", "本轮累计耗时 1h 05m 12s");

    // 点开外层时间轴与推理详情行核验步头、首字、工具与展开详情。
    fireEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));
    const stepDuration = document.querySelector("[data-step-duration]") as HTMLElement;
    expect(stepDuration).toHaveTextContent("1h 05m");
    expect(stepDuration).toHaveAttribute("title", "1h 05m 12s");
    expect(document.querySelector('[data-metric-group="timing"]')).toHaveTextContent("首字 1m 05s");
    expect(document.querySelector('[data-timeline-row="tool"] [data-row-metric]')).toHaveTextContent(
      "2m 00s",
    );
    fireEvent.click(screen.getByRole("button", { name: /推理/ }));
    const timingDetail = document.querySelector('[data-usage-section="timing"]') as HTMLElement;
    expect(timingDetail).toHaveTextContent("首字1m 05s");
    expect(timingDetail).toHaveTextContent("模型2m 15s");
    expect(timingDetail).toHaveTextContent("整步1h 05m 12s");
  });
});
