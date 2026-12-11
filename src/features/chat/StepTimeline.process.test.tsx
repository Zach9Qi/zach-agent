import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import { StepTimeline } from "./timeline/StepTimeline";

describe("StepTimeline 双模式展示、过程叙事流与审批卡归属收敛", () => {
  it("过程叙事流：实时思考先展开限高预览、正文到达后收为单行已思考；跨步探索簇离场自动收折、点击可展开；编辑带增删行数", async () => {
    const thinkingStep: TimelineStep = {
      id: "p:step:0",
      stepIndex: 0,
      startedAtMs: 1000,
      thinkingStartedAtMs: 1000,
      thinkingText: "先检查目录结构\n再定位折叠函数",
      toolCalls: [],
      status: "running",
    };
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[thinkingStep]} summary="正在思考" />,
    );

    // 思考进行中：自动展开实时预览，行内标题使用简洁“思考”避免与顶部“正在思考”重复。
    const thinkingBtn = screen.getByRole("button", { name: /^思考/ });
    expect(thinkingBtn).toHaveAttribute("aria-expanded", "true");
    const thinkingRegion = screen.getByRole("region", { name: "思考过程详情" });
    expect(thinkingRegion.querySelector("[data-live-thinking]")).not.toBeNull();
    expect(thinkingRegion).toHaveTextContent("再定位折叠函数");

    // 正文与跨两步只读探索到达，随后进入修改步：思考自动收成单行“已思考”，探索簇自动收成“已查阅 …”，编辑行展示中性灰 +N -M。
    const stepsMidRun: TimelineStep[] = [
      {
        id: "p:step:0",
        stepIndex: 0,
        thinkingText: "先检查目录结构\n再定位折叠函数",
        thinkingDurationMs: 1400,
        text: "我先核对时间轴与步骤组件。",
        toolCalls: [
          {
            toolUseId: "tu-list",
            toolName: "file_list",
            arguments: { path: "." },
            output: { content: [{ type: "text", text: "src/" }], isError: false },
            durationMs: 10,
            status: "completed",
          },
          {
            toolUseId: "tu-r1",
            toolName: "file_read",
            arguments: { path: "src/features/chat/StepTimeline.tsx" },
            output: { content: [{ type: "text", text: "1| export function StepTimeline" }], isError: false },
            durationMs: 15,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "p:step:1",
        stepIndex: 1,
        thinkingText: "再看 StepGroup 的自动展开逻辑",
        thinkingDurationMs: 600,
        toolCalls: [
          {
            toolUseId: "tu-r2",
            toolName: "file_read",
            arguments: { path: "src/features/chat/StepGroup.tsx" },
            output: { content: [{ type: "text", text: "1| export function StepGroup" }], isError: false },
            durationMs: 20,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "p:step:2",
        stepIndex: 2,
        text: "定位完成，更新步骤默认展开规则。",
        toolCalls: [
          {
            toolUseId: "tu-edit",
            toolName: "file_edit",
            arguments: {
              path: "src/features/chat/StepGroup.tsx",
              old_string: "if (totalSteps === 1) return true;\nreturn step.status === 'failed';",
              new_string: "return true;",
            },
            output: { content: [{ type: "text", text: "已替换 1 处" }], isError: false },
            durationMs: 8,
            status: "completed",
          },
        ],
        status: "running",
      },
    ];

    rerender(<StepTimeline running status="streaming" steps={stepsMidRun} summary="正在生成" />);

    // 第 1 步思考自动收折为单行“已思考”，带耗时 1.4s。
    const settledThinking = screen.getByRole("button", { name: /^已思考 先检查目录结构/ });
    expect(settledThinking).toHaveAttribute("aria-expanded", "false");
    expect(settledThinking).toHaveTextContent("1.4s");

    // 叙述正文左对齐直出，无缩进包壳。
    expect(screen.getByText("我先核对时间轴与步骤组件。")).toBeVisible();
    expect(screen.getByText("定位完成，更新步骤默认展开规则。")).toBeVisible();

    // 跨两步的 1 次列出 + 2 次读取已合并并自动收缩为 1 行摘要，点击可展开查看清单与吸收的思考。
    const clusterBtn = screen.getByRole("button", { name: /^已查阅 2 个文件、1 个目录/ });
    expect(clusterBtn).toHaveAttribute("aria-expanded", "false");
    expect(clusterBtn).toHaveTextContent("45ms");
    await userEvent.click(clusterBtn);
    expect(clusterBtn).toHaveAttribute("aria-expanded", "true");
    const detailList = screen.getByRole("list", { name: "查阅明细" });
    expect(within(detailList).getByRole("button", { name: /^已思考 再看 StepGroup/ })).toBeVisible();
    expect(within(detailList).getByRole("button", { name: /^读取 src\/features\/chat\/StepGroup\.tsx/ })).toBeVisible();

    // 编辑里程碑保留 +1 -2 增删行数统计。
    const editBtn = screen.getByRole("button", { name: /^编辑 src\/features\/chat\/StepGroup\.tsx/ });
    const statsEl = editBtn.querySelector("[data-tool-stats]") as HTMLElement;
    expect(statsEl).toHaveTextContent("+1 -2");
    expect(Array.from(statsEl.children).map((el) => el.textContent)).toEqual(["+1", "-2"]);
  });

  it("过程叙事流中 terminal_exec 运行中展开、成功离场后自动收起、失败保持展开，且始终尊重用户手动切换", async () => {
    const runningTerm: TimelineStep = {
      id: "pt:step:0",
      stepIndex: 0,
      toolCalls: [
        {
          toolUseId: "tu-ok-term",
          toolName: "terminal_exec",
          arguments: { command: "bun run lint" },
          liveOutput: { text: "checking...\n", truncated: false },
          status: "running",
        },
      ],
      status: "running",
    };
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[runningTerm]} summary="正在运行 bun run lint" />,
    );
    expect(screen.getByRole("button", { name: /^运行 bun run lint/ })).toHaveAttribute(
      "aria-expanded",
      "true",
    );

    // 命令成功结束且后续新步启动：成功终端自动收起详情仅留单行；同时新报错终端保持展开。
    const nextSteps: TimelineStep[] = [
      {
        id: "pt:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-ok-term",
            toolName: "terminal_exec",
            arguments: { command: "bun run lint" },
            output: { content: [{ type: "text", text: "exit_code: 0\nstdout:\nok\n" }], isError: false },
            durationMs: 320,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "pt:step:1",
        stepIndex: 1,
        toolCalls: [
          {
            toolUseId: "tu-fail-term",
            toolName: "terminal_exec",
            arguments: { command: "bun run test" },
            output: {
              content: [{ type: "text", text: "exit_code: 1\nstderr:\nAssertionError: failed\n" }],
              isError: true,
            },
            durationMs: 680,
            status: "error",
          },
        ],
        status: "completed",
      },
      {
        id: "pt:step:2",
        stepIndex: 2,
        text: "正在修复失败的测试。",
        toolCalls: [],
        status: "running",
      },
    ];
    rerender(<StepTimeline running status="streaming" steps={nextSteps} summary="正在生成" />);

    expect(screen.getByRole("button", { name: /^运行 bun run lint/ })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    const failBtn = screen.getByRole("button", { name: /^运行 bun run test/ });
    expect(failBtn).toHaveAttribute("aria-expanded", "true");
    // 用户手动收起失败终端后，后续更新不再强行重新展开。
    await userEvent.click(failBtn);
    expect(failBtn).toHaveAttribute("aria-expanded", "false");
    rerender(<StepTimeline running status="streaming" steps={[...nextSteps]} summary="正在生成" />);
    expect(failBtn).toHaveAttribute("aria-expanded", "false");
  });

  it("超长任务（>= 10 块）自动折叠更早过程并可展开，展开后新块到达不强行收回", async () => {
    const longSteps: TimelineStep[] = Array.from({ length: 11 }, (_, idx) => ({
      id: `long:step:${idx}`,
      stepIndex: idx,
      text: `阶段说明 ${idx + 1}`,
      toolCalls: [],
      status: idx === 10 ? ("running" as const) : ("completed" as const),
    }));

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={longSteps} summary="正在生成" />,
    );

    const olderBtn = screen.getByRole("button", { name: /^更早过程/ });
    expect(olderBtn).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByText("阶段说明 11")).toBeVisible();
    expect(screen.getByText("阶段说明 1").closest("[inert]")).not.toBeNull();

    await userEvent.click(olderBtn);
    expect(olderBtn).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("阶段说明 1")).toBeVisible();

    // 追加第 12 步：用户手动展开的更早过程保持展开。
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[
          ...longSteps.map((s) => ({ ...s, status: "completed" as const })),
          { id: "long:step:11", stepIndex: 11, text: "阶段说明 12", toolCalls: [], status: "running" },
        ]}
        summary="正在生成"
      />,
    );
    expect(screen.getByRole("button", { name: /^更早过程/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("阶段说明 1")).toBeVisible();
  });

  it("克制视图切换按生命周期隔离：运行中切换后大循环结束自动落回终态按步视图，终态展开后可切到过程视图且不重复收尾正文", async () => {
    const steps: TimelineStep[] = [
      {
        id: "sw:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        durationMs: 400,
        text: "中间检查结论",
        toolCalls: [
          {
            toolUseId: "tu-r",
            toolName: "file_read",
            arguments: { path: "README.md" },
            durationMs: 10,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "sw:step:1",
        stepIndex: 1,
        model: "claude-sonnet-4-5",
        durationMs: 300,
        text: "最终答案正文",
        toolCalls: [],
        status: "running",
      },
    ];

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={steps} summary="正在生成" />,
    );
    expect(document.querySelector("[data-step-timeline]")).toHaveAttribute("data-timeline-view", "process");

    // 运行中手动切到按步视图再切回过程视图，大循环结束仍自动落回终态按步视图。
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(document.querySelector("[data-step-timeline]")).toHaveAttribute("data-timeline-view", "steps");
    await userEvent.click(screen.getByRole("button", { name: "切换为过程视图" }));
    expect(document.querySelector("[data-step-timeline]")).toHaveAttribute("data-timeline-view", "process");

    const doneSteps: TimelineStep[] = [
      steps[0] as TimelineStep,
      { ...(steps[1] as TimelineStep), status: "completed" },
    ];
    rerender(
      <StepTimeline
        status="completed"
        closingStepId="sw:step:1"
        steps={doneSteps}
        summary="已完成 2 步"
      />,
    );
    // 收折态隐藏切换按钮；展开后默认按步视图且两步全展开。
    expect(document.querySelector("[data-step-timeline]")).toHaveAttribute("data-timeline-view", "steps");
    expect(screen.queryByRole("button", { name: /切换为/ })).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: /^已完成 2 步/ }));
    expect(screen.getByRole("button", { name: /^第 1 步/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: /^第 2 步/ })).toHaveAttribute("aria-expanded", "true");

    // 终态展开后可切到过程视图：展示中间正文与工具，绝不重复渲染 closingStepId 的收尾正文。
    await userEvent.click(screen.getByRole("button", { name: "切换为过程视图" }));
    expect(document.querySelector("[data-step-timeline]")).toHaveAttribute("data-timeline-view", "process");
    expect(screen.getByText("中间检查结论")).toBeVisible();
    expect(screen.queryByText("最终答案正文")).not.toBeInTheDocument();

    // 单步纯文本完成态切至过程视图回落模型响应行，不留空白区。
    rerender(
      <StepTimeline
        status="completed"
        closingStepId="sw:step:1"
        steps={[doneSteps[1] as TimelineStep]}
        summary="已完成 1 步"
      />,
    );
    expect(screen.getByRole("button", { name: /模型响应 claude-sonnet-4-5/ })).toBeVisible();
  });

  it("过程叙事流细节约束：活跃探索簇默认展开并在离场后自动收起（尊重手动切换）；思考流中手动收起、已思考点开全文与纯加密思考不弹空框；被拒终端不自动展开", async () => {
    // 1) 活跃探索簇（block.active=true）默认展开显示“正在查阅 …”，离场后自动收起，手动切换在后续 rerender 中保持。
    const activeExploreSteps: TimelineStep[] = [
      {
        id: "ex:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-ex-1",
            toolName: "file_list",
            arguments: { path: "." },
            output: { content: [{ type: "text", text: "src/" }], isError: false },
            durationMs: 5,
            status: "completed",
          },
          {
            toolUseId: "tu-ex-2",
            toolName: "file_read",
            arguments: { path: "src/app/App.tsx" },
            status: "running",
          },
        ],
        status: "running",
      },
    ];
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={activeExploreSteps} summary="正在读取 src/app/App.tsx" />,
    );
    const activeClusterBtn = screen.getByRole("button", { name: /^正在查阅 1 个文件、1 个目录/ });
    expect(activeClusterBtn).toHaveAttribute("aria-expanded", "true");

    // 探索完成且后续进入编辑动作：自动收起为 false。
    const settledExploreSteps: TimelineStep[] = [
      {
        id: "ex:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-ex-1",
            toolName: "file_list",
            arguments: { path: "." },
            output: { content: [{ type: "text", text: "src/" }], isError: false },
            durationMs: 5,
            status: "completed",
          },
          {
            toolUseId: "tu-ex-2",
            toolName: "file_read",
            arguments: { path: "src/app/App.tsx" },
            output: { content: [{ type: "text", text: "1| ok" }], isError: false },
            durationMs: 8,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "ex:step:1",
        stepIndex: 1,
        toolCalls: [
          {
            toolUseId: "tu-ex-edit",
            toolName: "file_edit",
            arguments: { path: "src/app/App.tsx", old_string: "a", new_string: "b" },
            status: "running",
          },
        ],
        status: "running",
      },
    ];
    rerender(
      <StepTimeline running status="streaming" steps={settledExploreSteps} summary="正在编辑 src/app/App.tsx" />,
    );
    const settledClusterBtn = screen.getByRole("button", { name: /^已查阅 1 个文件、1 个目录/ });
    expect(settledClusterBtn).toHaveAttribute("aria-expanded", "false");

    // 手动展开探索簇后，后续重渲染不得把它重新收起。
    await userEvent.click(settledClusterBtn);
    expect(settledClusterBtn).toHaveAttribute("aria-expanded", "true");
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[...settledExploreSteps, { id: "ex:step:2", stepIndex: 2, text: "继续", toolCalls: [], status: "running" }]}
        summary="正在生成"
      />,
    );
    expect(screen.getByRole("button", { name: /^已查阅 1 个文件、1 个目录/ })).toHaveAttribute(
      "aria-expanded",
      "true",
    );

    // 2) ProcessThinkingRow：流中手动收起后后续增量不强行弹开；点开“已思考”展开全文（max-h-48）；纯加密思考流中保持收起。
    const thinkStep: TimelineStep = {
      id: "th-ui:step:0",
      stepIndex: 0,
      thinkingText: "第一行思考\n第二行思考",
      toolCalls: [],
      status: "running",
    };
    const redactedStep: TimelineStep = {
      id: "th-ui:step:1",
      stepIndex: 1,
      hasRedactedThinking: true,
      toolCalls: [],
      status: "running",
    };
    rerender(
      <StepTimeline running status="streaming" steps={[thinkStep, redactedStep]} summary="正在思考" />,
    );
    const plainThinkBtn = screen.getByRole("button", { name: /^思考$/ });
    const redactedThinkBtn = screen.getByRole("button", { name: /^思考 内容已加密/ });
    expect(plainThinkBtn).toHaveAttribute("aria-expanded", "true");
    expect(redactedThinkBtn).toHaveAttribute("aria-expanded", "false");

    // 手动收起明文思考后追加思考增量，仍保持收起。
    await userEvent.click(plainThinkBtn);
    expect(plainThinkBtn).toHaveAttribute("aria-expanded", "false");
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[{ ...thinkStep, thinkingText: "第一行思考\n第二行思考\n第三行思考" }, redactedStep]}
        summary="正在思考"
      />,
    );
    expect(screen.getByRole("button", { name: /^思考 第一行思考/ })).toHaveAttribute(
      "aria-expanded",
      "false",
    );

    // 进入已思考态后点击可手动展开全文（max-h-48）。
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[{ ...thinkStep, text: "正文开始", thinkingDurationMs: 500 }]}
        summary="正在生成"
      />,
    );
    const doneThinkBtn = screen.getByRole("button", { name: /^已思考 第一行思考/ });
    expect(doneThinkBtn).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(doneThinkBtn);
    expect(doneThinkBtn).toHaveAttribute("aria-expanded", "true");
    const fullThinkRegion = screen.getByRole("region", { name: "思考过程详情" });
    expect(fullThinkRegion.querySelector("pre")).not.toBeNull();
    expect(fullThinkRegion).toHaveTextContent("第二行思考");

    // 3) 过程流中被审批拒绝的 terminal_exec（card.status === "denied"）在 streaming 中不自动弹开重复报错详情。
    const deniedStep: TimelineStep = {
      id: "dn:step:0",
      stepIndex: 0,
      toolCalls: [
        {
          toolUseId: "tu-dn",
          toolName: "terminal_exec",
          arguments: { command: "rm -rf /tmp/demo" },
          output: { content: [{ type: "text", text: "用户拒绝了本次工具调用" }], isError: true },
          status: "error",
        },
      ],
      status: "running",
    };
    const deniedCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "dn",
      stepIndex: 0,
      toolUseId: "tu-dn",
      toolName: "terminal_exec",
      arguments: { command: "rm -rf /tmp/demo" },
      reason: "高危命令需确认",
      riskLevel: "high",
      status: "denied",
    };
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[deniedStep]}
        summary="正在生成"
        approvalsByStepId={new Map([[deniedStep.id, [deniedCard]]])}
      />,
    );
    expect(screen.getByRole("button", { name: /^运行 rm -rf \/tmp\/demo/ })).toHaveAttribute(
      "aria-expanded",
      "false",
    );

    // 4) 运行中手动收折外层时间轴时隐藏视图切换按钮，重新展开后恢复显示。
    const liveOuter = screen.getByRole("button", { name: /正在生成/ });
    expect(screen.getByRole("button", { name: "切换为按步查看" })).toBeVisible();
    await userEvent.click(liveOuter);
    expect(liveOuter).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("button", { name: /切换为/ })).toBeNull();
    await userEvent.click(liveOuter);
    expect(liveOuter).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "切换为按步查看" })).toBeVisible();
  });

  it("T-053 已归属工具行的批准/拒绝/中止审批卡不再工具行下方渲染大卡片，拒绝无出参时由工具行回退承接，兜底仅渲染非批准状态", async () => {
    const step0: TimelineStep = {
      id: "t53:step:0",
      stepIndex: 0,
      toolCalls: [
        {
          toolUseId: "tu-ok",
          toolName: "file_list",
          arguments: { path: "." },
          durationMs: 20,
          status: "completed",
        },
        {
          toolUseId: "tu-denied-no-out",
          toolName: "terminal_exec",
          arguments: { command: "rm -rf /tmp/x" },
          status: "error",
        },
        {
          toolUseId: "tu-aborted",
          toolName: "file_write",
          arguments: { path: "notes.md" },
          status: "cancelled",
        },
      ],
      status: "completed",
    };
    const approvedCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "t53",
      stepIndex: 0,
      toolUseId: "tu-ok",
      toolName: "file_list",
      arguments: { path: "." },
      reason: "默认策略",
      riskLevel: "medium",
      status: "approved",
      submittedDecision: "once",
    };
    const deniedCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "t53",
      stepIndex: 0,
      toolUseId: "tu-denied-no-out",
      toolName: "terminal_exec",
      arguments: { command: "rm -rf /tmp/x" },
      reason: "高危命令",
      riskLevel: "high",
      status: "denied",
      resolvedReason: "用户拒绝了本次工具调用",
    };
    const abortedCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "t53",
      stepIndex: 0,
      toolUseId: "tu-aborted",
      toolName: "file_write",
      arguments: { path: "notes.md" },
      reason: "写入文件",
      riskLevel: "medium",
      status: "aborted",
    };
    const approvedTrailing: ApprovalCardItem = {
      sessionId: "s1",
      runId: "t53",
      stepIndex: 0,
      toolUseId: "tu-trailing-approved",
      toolName: "file_read",
      arguments: { path: "README.md" },
      reason: "默认策略",
      riskLevel: "medium",
      status: "approved",
      submittedDecision: "once",
    };

    const { rerender } = render(
      <StepTimeline
        running={false}
        status="completed"
        steps={[step0]}
        summary="已完成 1 步"
        approvalsByStepId={
          new Map([[step0.id, [approvedCard, deniedCard, abortedCard, approvedTrailing]]])
        }
      />,
    );

    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));
    // 归属工具行的全部已决卡与已批准兜底卡均退场，零 [data-approval-card] 与零空 [data-step-approvals]。
    expect(document.querySelectorAll("[data-approval-card]")).toHaveLength(0);
    expect(document.querySelector("[data-step-approvals]")).toBeNull();

    // 工具行自身完整承接拒绝说明与中止说明。
    const rows = Array.from(document.querySelectorAll('[data-timeline-row="tool"]')) as HTMLElement[];
    expect(rows).toHaveLength(3);
    expect(rows[1]?.querySelector("p")).toHaveTextContent("已拒绝：用户拒绝了本次工具调用");
    expect(rows[2]?.querySelector("p")).toHaveTextContent("已中止");
    expect(within(rows[2] as HTMLElement).queryByRole("alert")).toBeNull();

    // 无工具行承接的兜底拒绝卡渲染为单行轻量状态行（无交互按钮与详情块）。
    const deniedTrailing: ApprovalCardItem = {
      ...deniedCard,
      toolUseId: "tu-trailing-denied",
    };
    rerender(
      <StepTimeline
        running={false}
        status="completed"
        steps={[step0]}
        summary="已完成 1 步"
        approvalsByStepId={new Map([[step0.id, [approvedCard, deniedTrailing]]])}
      />,
    );
    const trailingBox = document.querySelector("[data-step-approvals]") as HTMLElement;
    expect(trailingBox).not.toBeNull();
    const compactCard = trailingBox.querySelector('[data-approval-card="tu-trailing-denied"]') as HTMLElement;
    expect(compactCard).not.toBeNull();
    expect(compactCard).toHaveAttribute("role", "status");
    expect(within(compactCard).queryByRole("button")).toBeNull();
    expect(compactCard.querySelector("pre")).toBeNull();
    expect(compactCard).toHaveTextContent("已拒绝：用户拒绝了本次工具调用");
  });

  it("T-053 竞态下 running（含 pausedAtMs）工具挂接 aborted 或无 reason 的 denied 审批卡：卡片退场、不误显等待审批且由工具行承接状态说明", () => {
    const raceStep: TimelineStep = {
      id: "t53-race:step:0",
      stepIndex: 0,
      toolCalls: [
        {
          toolUseId: "tu-race-abort",
          toolName: "terminal_exec",
          arguments: { command: "cargo test" },
          startedAtMs: 1000,
          pausedAtMs: 1500,
          status: "running",
        },
        {
          toolUseId: "tu-race-deny",
          toolName: "file_write",
          arguments: { path: "draft.md" },
          startedAtMs: 1000,
          pausedAtMs: 1600,
          status: "running",
        },
      ],
      status: "running",
    };
    const abortedCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "t53-race",
      stepIndex: 0,
      toolUseId: "tu-race-abort",
      toolName: "terminal_exec",
      arguments: { command: "cargo test" },
      reason: "终端命令需审批",
      riskLevel: "medium",
      status: "aborted",
    };
    const deniedNoReason: ApprovalCardItem = {
      sessionId: "s1",
      runId: "t53-race",
      stepIndex: 0,
      toolUseId: "tu-race-deny",
      toolName: "file_write",
      arguments: { path: "draft.md" },
      reason: "写入需审批",
      riskLevel: "medium",
      status: "denied",
    };

    render(
      <StepTimeline
        running
        status="streaming"
        steps={[raceStep]}
        summary="正在生成"
        approvalsByStepId={new Map([[raceStep.id, [abortedCard, deniedNoReason]]])}
      />,
    );

    expect(document.querySelectorAll("[data-approval-card]")).toHaveLength(0);
    const rows = Array.from(document.querySelectorAll('[data-timeline-row="tool"]')) as HTMLElement[];
    expect(rows).toHaveLength(2);

    // aborted 竞态行：终端触发行单处内联显示“已中止”，不倒退显示“等待审批”或呼吸点，且终端不自动展开。
    const abortRow = rows[0] as HTMLElement;
    expect(abortRow.querySelector("[data-tool-status]")).toHaveTextContent("已中止");
    expect(abortRow.querySelector("p")).toBeNull();
    expect(within(abortRow).queryByRole("alert")).toBeNull();
    expect(abortRow.querySelector("[data-row-metric]")).toBeNull();
    expect(within(abortRow).getByRole("button")).toHaveAttribute("aria-expanded", "false");

    // running + 无 resolvedReason 的 denied 行：立即显示“已拒绝”（无多余冒号），不显示“等待审批”。
    const denyRow = rows[1] as HTMLElement;
    expect(denyRow.querySelector("p")).toHaveTextContent(/^已拒绝$/);
    expect(denyRow.querySelector("[data-row-metric]")).toBeNull();
  });
});
