import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import type { ChatStreamEvent, TraceStepDto } from "@/types/ipc-chat";
import type { TimelineStep } from "@/types/ui-chat";

import { MULTI_TOOL_STEP, timelineList, timelineRows, timelineSteps } from "./tests/step-timeline-fixtures.test.helper";
import { applyStepEvent, closeRunningSteps } from "./timeline/step-reducer";
import { StepTimeline } from "./timeline/StepTimeline";

describe("StepTimeline", () => {
  it("完成态胶囊：结构化微分组、非运行态与可点击展开，默认收折", async () => {
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步" />);

    const capsule = screen.getByRole("button", { name: "已完成 1 步 1.5s ↑100 ↓20" });
    expect(capsule).toHaveAttribute("aria-expanded", "false");
    expect(capsule).not.toHaveAttribute("aria-disabled");
    const durationGroup = capsule.querySelector('[data-metric-group="duration"]') as HTMLElement;
    const tokenGroup = capsule.querySelector('[data-metric-group="tokens"]') as HTMLElement;
    expect(durationGroup).toHaveTextContent("1.5s");
    expect(tokenGroup).toHaveTextContent("↑100 ↓20");
    expect(capsule.querySelector(".animate-breathe")).toBeNull();
    expect(screen.queryByRole("status")).not.toBeInTheDocument();

    await userEvent.setup({ delay: null }).click(capsule);
    expect(capsule).toHaveAttribute("aria-expanded", "true");
  });

  it("运行态胶囊：呼吸点与 role=status 的实时动作，默认进入过程叙事流并可切换按步视图", async () => {
    render(
      <StepTimeline
        running
        steps={[{ id: "r:step:0", stepIndex: 0, toolCalls: [], status: "running" }]}
        summary="正在执行 read_file README.md"
      />,
    );

    expect(screen.getByRole("status")).toHaveTextContent("正在执行 read_file README.md");
    const capsule = screen.getByRole("button", { name: /正在执行/ });
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    expect(capsule.querySelector(".animate-breathe")).not.toBeNull();
    // T-052：运行态默认过程叙事流，不显示“第 1 步”步头；点击右上轻量“按步”按钮可切入按步视图。
    expect(document.querySelector("[data-step-timeline]")).toHaveAttribute("data-timeline-view", "process");
    expect(screen.queryByRole("button", { name: /^第 1 步/ })).toBeNull();
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(document.querySelector("[data-step-timeline]")).toHaveAttribute("data-timeline-view", "steps");
    const stepHeader = screen.getByRole("button", { name: /^第 1 步/ });
    expect(stepHeader).toHaveAttribute("aria-expanded", "true");
  });

  it("单步多工具：轻量步头下推理行与每个工具各占一行，仅错误行展示脱敏错误说明", async () => {
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步" />);
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const list = timelineList();

    // T-036/T-038/T-040：外层含单步聚合容器（1 步完成态点开外层即默认展开该步），双行步头带清晰空格分隔，步内依次展示推理与工具行。
    const stepItems = timelineSteps(list);
    expect(stepItems).toHaveLength(1);
    const stepHeader = within(stepItems[0] as HTMLElement).getByRole("button", {
      name: "第 1 步 claude-sonnet-4-5 1.5s ↑100 ↓20",
    });
    expect(stepHeader).toHaveAttribute("aria-expanded", "true");
    expect(stepHeader.querySelector("[data-step-duration]")).toHaveTextContent("1.5s");
    expect(stepHeader.querySelector("[data-step-metrics]")).toHaveTextContent("↑100 ↓20");

    const rows = timelineRows(list);
    expect(rows.map((row) => row.dataset.timelineRow)).toEqual(["reasoning", "tool", "tool"]);

    const reasoning = within(rows[0] as HTMLElement).getByRole("button");
    expect(reasoning).toHaveTextContent("推理 先读 README");

    const readRow = within(rows[1] as HTMLElement).getByRole("button");
    expect(readRow).toHaveTextContent("read_file README.md");
    expect(readRow).toHaveTextContent("12ms");
    expect(rows[1]?.querySelector(":scope > p")).toBeNull();

    const cmdRow = within(rows[2] as HTMLElement).getByRole("button");
    expect(cmdRow).toHaveTextContent("run_cmd env");
    expect(within(rows[2] as HTMLElement).getByText("TOKEN=[REDACTED]", { selector: "p" })).toBeVisible();
  });

  it("每个工具行独立展开入参/出参详情块，脱敏位置显示 [REDACTED]", async () => {
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步" />);
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const cmdButton = screen.getByRole("button", { name: /run_cmd env/ });
    const readButton = screen.getByRole("button", { name: /read_file README\.md/ });
    await userEvent.setup({ delay: null }).click(cmdButton);
    expect(cmdButton).toHaveAttribute("aria-expanded", "true");
    expect(readButton).toHaveAttribute("aria-expanded", "false");

    const detail = screen.getByRole("region", { name: "run_cmd env 的详情" });
    expect(detail).toHaveTextContent('"api_key": "[REDACTED]"');
    expect(detail).toHaveTextContent("TOKEN=[REDACTED]");
    expect(screen.queryByRole("region", { name: "read_file README.md 的详情" })).not.toBeInTheDocument();
  });

  it("纯 RedactedThinking 步只显示加密占位，展开说明不可查看且无任何密文", async () => {
    render(
      <StepTimeline
        steps={[
          {
            id: "r:step:0",
            stepIndex: 0,
            durationMs: 900,
            usage: { inputTokens: 5, outputTokens: 7, reasoningTokens: 3 },
            hasRedactedThinking: true,
            toolCalls: [],
            status: "completed",
          },
        ]}
        summary="已完成 1 步"
      />,
    );
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const rows = timelineRows();
    expect(rows).toHaveLength(1);
    const row = within(rows[0] as HTMLElement).getByRole("button");
    expect(row).toHaveTextContent("推理 内容已加密");
    expect(row).toHaveTextContent("900ms");

    await userEvent.setup({ delay: null }).click(row);
    const detail = screen.getByRole("region", { name: "推理与 Token 详情" });
    expect(detail).toHaveTextContent("部分推理内容已由模型加密，无法查看");
    const tokenSection = detail.querySelector('dl[data-usage-section="tokens"]') as HTMLElement;
    expect(tokenSection).not.toBeNull();
    expect(tokenSection).toHaveTextContent("上行5");
    expect(tokenSection).toHaveTextContent("下行7");
    expect(tokenSection).toHaveTextContent("推理3");
    expect(document.body.innerHTML).not.toMatch(/opaque|payload|signature/);
  });

  it("纯文本步渲染 1 行模型步；失败步无错误工具时补异常行，取消步补中止行（异常终态默认展开异常步）", async () => {
    render(
      <StepTimeline
        status="failed"
        steps={[
          {
            id: "s:step:0",
            stepIndex: 0,
            model: "claude-sonnet-4-5",
            durationMs: 800,
            stopReason: { kind: "end_turn" },
            toolCalls: [],
            status: "completed",
          },
          { id: "s:step:1", stepIndex: 1, toolCalls: [], status: "failed", error: "上游拒绝 [REDACTED]" },
          { id: "s:step:2", stepIndex: 2, toolCalls: [], status: "cancelled" },
        ]}
        summary="未完成 3 步"
      />,
    );

    // T-052：异常终态外层默认展开，全部步骤（含前置已完成步、失败步与取消步）默认展开，且单步仍可手动收起。
    expect(screen.getByRole("button", { name: /未完成 3 步/ })).toHaveAttribute("aria-expanded", "true");
    const step0Header = screen.getByRole("button", { name: /^第 1 步/ });
    expect(step0Header).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: /^第 2 步/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: /^第 3 步/ })).toHaveAttribute("aria-expanded", "true");
    await userEvent.setup({ delay: null }).click(step0Header);
    expect(step0Header).toHaveAttribute("aria-expanded", "false");
    await userEvent.setup({ delay: null }).click(step0Header);
    expect(step0Header).toHaveAttribute("aria-expanded", "true");

    const rows = timelineRows();
    expect(rows.map((row) => row.dataset.timelineRow)).toEqual([
      "model",
      "model",
      "abnormal",
      "model",
      "abnormal",
    ]);
    expect(within(rows[0] as HTMLElement).getByRole("button")).toHaveTextContent(/^模型响应$/);

    const failedRow = rows[2] as HTMLElement;
    expect(failedRow).toHaveTextContent("执行失败");
    expect(within(failedRow).getByText("上游拒绝 [REDACTED]")).toBeVisible();

    const cancelledRow = rows[4] as HTMLElement;
    expect(cancelledRow).toHaveTextContent("已中止");
    expect(cancelledRow.querySelector("p")).toBeNull();
  });

  it("已取消步骤中的 error 工具保留真实报错说明，另补中止行（异常终态默认展开）", () => {
    render(
      <StepTimeline
        status="cancelled"
        steps={[
          {
            id: "s:step:0",
            stepIndex: 0,
            toolCalls: [
              {
                toolUseId: "tu-x",
                toolName: "run_cmd",
                arguments: { cmd: "build" },
                output: { content: [{ type: "text", text: "退出码 2\n详细日志" }], isError: true },
                durationMs: 40,
                status: "error",
              },
            ],
            status: "cancelled",
          },
        ]}
        summary="已停止 1 步"
      />,
    );

    expect(screen.getByRole("button", { name: /已停止 1 步/ })).toHaveAttribute("aria-expanded", "true");
    const rows = timelineRows();
    expect(rows.map((row) => row.dataset.timelineRow)).toEqual(["tool", "abnormal"]);
    const toolRow = rows[0] as HTMLElement;
    expect(within(toolRow).getByText("退出码 2", { selector: "p" })).toBeVisible();
    const abortedRow = rows[1] as HTMLElement;
    expect(abortedRow).toHaveTextContent("已中止");
    expect(abortedRow.querySelector("p")).toBeNull();
  });

  it("cancelled 工具中性显示，说明固定为“已中止”，展开区保留真实出参", async () => {
    // after_tool 期间取消：出参是工具真实输出（可带 isError），说明不取出参首行。
    render(
      <StepTimeline
        status="cancelled"
        steps={[
          {
            id: "s:step:0",
            stepIndex: 0,
            toolCalls: [
              {
                toolUseId: "tu-x",
                toolName: "run_cmd",
                arguments: { cmd: "build" },
                output: { content: [{ type: "text", text: "退出码 2\n详细日志" }], isError: true },
                durationMs: 40,
                status: "cancelled",
              },
            ],
            status: "cancelled",
          },
        ]}
        summary="已停止 1 步"
      />,
    );

    // T-036：cancelled 异常终态默认展开，工具行直接可见。
    expect(screen.getByRole("button", { name: /已停止 1 步/ })).toHaveAttribute("aria-expanded", "true");
    const rows = timelineRows();
    expect(rows.map((row) => row.dataset.timelineRow)).toEqual(["tool"]);
    const toolRow = rows[0] as HTMLElement;
    expect(within(toolRow).getByText("已中止", { selector: "p" })).toBeVisible();
    expect(within(toolRow).queryByText("退出码 2", { selector: "p" })).not.toBeInTheDocument();
    expect(within(toolRow).queryByRole("alert")).toBeNull();
    const button = within(toolRow).getByRole("button");
    await userEvent.setup({ delay: null }).click(button);
    const detail = screen.getByRole("region", { name: "run_cmd build 的详情" });
    expect(detail).toHaveTextContent("退出码 2");
    expect(detail).toHaveTextContent("详细日志");
  });

  it("cancelled 工具无出参时展开区显示“已中止”", async () => {
    render(
      <StepTimeline
        status="cancelled"
        steps={[
          {
            id: "s:step:0",
            stepIndex: 0,
            toolCalls: [{ toolUseId: "tu-g", toolName: "code_scan", arguments: { pattern: "unwrap" }, status: "cancelled" }],
            status: "cancelled",
          },
        ]}
        summary="已停止 1 步"
      />,
    );
    expect(screen.getByRole("button", { name: /已停止 1 步/ })).toHaveAttribute("aria-expanded", "true");
    const toolRow = screen.getByRole("button", { name: /^code_scan unwrap/ });
    await userEvent.setup({ delay: null }).click(toolRow);
    const detail = screen.getByRole("region", { name: "code_scan unwrap 的详情" });
    expect(detail).toHaveTextContent("已中止");
    expect(detail).not.toHaveTextContent("无输出");
  });

  it("运行中的工具行默认可见且显示呼吸点而非耗时，出参显示执行中", async () => {
    render(
      <StepTimeline
        running
        steps={[
          {
            id: "r:step:0",
            stepIndex: 0,
            toolCalls: [{ toolUseId: "t", toolName: "code_scan", arguments: { pattern: "unwrap" }, status: "running" }],
            status: "running",
          },
        ]}
        summary="正在执行 code_scan unwrap"
      />,
    );
    expect(screen.getByRole("button", { name: /正在执行 code_scan unwrap/ })).toHaveAttribute("aria-expanded", "true");
    const toolRow = screen.getByRole("button", { name: /^code_scan unwrap/ });
    expect(toolRow.querySelector(".animate-breathe")).not.toBeNull();
    await userEvent.setup({ delay: null }).click(toolRow);
    expect(screen.getByRole("region", { name: "code_scan unwrap 的详情" })).toHaveTextContent("执行中");
  });

  it("内置工具行显示中文动作、精简目标与对应图标，展开区名称为“动作 目标 的详情”", async () => {
    render(
      <StepTimeline
        steps={[
          {
            id: "b:step:0",
            stepIndex: 0,
            toolCalls: [
              {
                toolUseId: "b-1",
                toolName: "read",
                arguments: { path: "src/main.tsx", offset: 1, limit: 200 },
                output: { content: [{ type: "text", text: "1| import x" }], isError: false },
                durationMs: 3,
                status: "completed",
              },
              {
                toolUseId: "b-2",
                toolName: "find",
                arguments: { path: "." },
                output: { content: [{ type: "text", text: "src/" }], isError: false },
                durationMs: 2,
                status: "completed",
              },
              {
                toolUseId: "b-3",
                toolName: "exec",
                arguments: { command: "cargo test" },
                output: { content: [{ type: "text", text: "exit 0\nok\n" }], isError: false },
                durationMs: 900,
                status: "completed",
              },
            ],
            status: "completed",
          },
        ]}
        summary="已完成 1 步"
      />,
    );
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const readRow = screen.getByRole("button", { name: /^读取 src\/main\.tsx · 第 1–200 行/ });
    expect(readRow).not.toHaveTextContent("read");
    expect(screen.getByRole("button", { name: /^列出 工作区根目录/ })).toBeVisible();
    const execRow = screen.getByRole("button", { name: /^运行 cargo test/ });

    await userEvent.setup({ delay: null }).click(execRow);
    const detail = screen.getByRole("region", { name: "运行 cargo test 的详情" });
    expect(detail).toHaveAttribute("data-inline-terminal");
    expect(detail).not.toHaveTextContent("exec");
    expect(detail.querySelector("[data-inline-terminal-prompt]")).not.toBeNull();
    expect(detail).toHaveTextContent("cargo test");
    expect(detail).not.toHaveTextContent("退出码 0");
    expect(within(detail).getByRole("button", { name: "复制命令" })).toBeVisible();
    expect(within(detail).queryByRole("alert")).toBeNull();
  });

  it("exec 报错时说明行为解析出的“退出码 1”；解析失败回退出参首行", async () => {
    render(
      <StepTimeline
        steps={[
          {
            id: "e:step:0",
            stepIndex: 0,
            toolCalls: [
              {
                toolUseId: "e-1",
                toolName: "exec",
                arguments: { command: "cargo test" },
                output: { content: [{ type: "text", text: "exit 1\nerror: 1 failed\n" }], isError: true },
                durationMs: 1200,
                status: "error",
              },
              {
                toolUseId: "e-2",
                toolName: "exec",
                arguments: { command: "rm -rf /" },
                output: { content: [{ type: "text", text: "命令命中内置高危拦截基线\n详情" }], isError: true },
                durationMs: 1,
                status: "error",
              },
            ],
            status: "completed",
          },
        ]}
        summary="已完成 1 步"
      />,
    );
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const rows = timelineRows();
    const failed = rows[0] as HTMLElement;
    // exec 的退出码收敛在触发行右侧单处呈现，展开前后均不重复出现第二份“退出码 1”。
    expect(within(failed).getByText("退出码 1", { selector: "[data-tool-status]" })).toBeVisible();
    expect(within(failed).getAllByText("退出码 1")).toHaveLength(1);
    expect(failed.querySelector(":scope > p")).toBeNull();
    await userEvent.setup({ delay: null }).click(within(failed).getByRole("button", { name: /^运行 cargo test/ }));
    expect(within(failed).getAllByText("退出码 1")).toHaveLength(1);
    const blocked = rows[1] as HTMLElement;
    expect(within(blocked).getByText("命令命中内置高危拦截基线", { selector: "li > p" })).toBeVisible();
  });

  it("cancelled 的内置工具仍显示“已中止”且不误取错误退出码", () => {
    render(
      <StepTimeline
        status="cancelled"
        steps={[
          {
            id: "c:step:0",
            stepIndex: 0,
            toolCalls: [
              {
                toolUseId: "c-1",
                toolName: "exec",
                arguments: { command: "sleep 60" },
                output: { content: [{ type: "text", text: "exit 1" }], isError: true },
                status: "cancelled",
              },
            ],
            status: "cancelled",
          },
        ]}
        summary="已停止 1 步"
      />,
    );
    expect(screen.getByRole("button", { name: /已停止 1 步/ })).toHaveAttribute("aria-expanded", "true");

    const toolRow = timelineRows()[0] as HTMLElement;
    expect(within(toolRow).getByText("已中止", { selector: "[data-tool-status]" })).toBeVisible();
    expect(within(toolRow).getAllByText("已中止")).toHaveLength(1);
    expect(toolRow.querySelector(":scope > p")).toBeNull();
    expect(within(toolRow).queryByText("退出码 1")).not.toBeInTheDocument();
    expect(within(toolRow).queryByRole("alert")).toBeNull();
  });

  it("同一内置工具调用分别来自历史 DTO 与实时归并时，行文字与展开区文字完全相同", async () => {
    const args = { path: "src/lib.rs", edits: [{ old: "fn a() {\n  old();\n}", new: "fn a() {\n  new();\n}" }] };
    const output = { content: [{ type: "text" as const, text: "edited src/lib.rs (1 edit(s), +1 -1)" }], isError: false };
    const history: TraceStepDto = {
      id: "run-h:step:0",
      stepIndex: 0,
      toolCalls: [{ toolUseId: "h-1", toolName: "edit", arguments: args, output, durationMs: 5, status: "completed" }],
      status: "completed",
    };
    const live = [
      { type: "tool_call_started", stepIndex: 0, toolUseId: "h-1", toolName: "edit", arguments: args },
      { type: "tool_call_finished", stepIndex: 0, toolUseId: "h-1", toolName: "edit", output, durationMs: 5 },
    ] satisfies ChatStreamEvent[];
    const liveSteps = live.reduce<TimelineStep[]>((steps, event) => applyStepEvent(steps, "run-h", event), []);

    async function renderedText(steps: TimelineStep[]) {
      const { unmount } = render(<StepTimeline steps={steps} summary="已完成 1 步" />);
      await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /已完成 1 步/ }));
      const row = screen.getByRole("button", { name: /^编辑 src\/lib\.rs/ });
      await userEvent.setup({ delay: null }).click(row);
      const detail = screen.getByRole("region", { name: "编辑 src/lib.rs 的详情" });
      const texts = { row: row.textContent, detail: detail.textContent };
      unmount();
      return texts;
    }

    const fromHistory = await renderedText([history]);
    const fromLive = await renderedText(liveSteps);
    expect(fromLive).toEqual(fromHistory);
    expect(fromHistory.detail).toContain("+   new();");
  });

  it("运行中 exec 随流式时间轴自动展开显示实时输出与截断提示，结束后外层收折、点开外层即全步展开并按需查看最终输出", async () => {
    const runningSteps: TimelineStep[] = [
      {
        id: "r-live:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-term",
            toolName: "exec",
            arguments: { command: "cargo test" },
            status: "running",
            liveOutput: {
              text: "line 1\nline 2\n",
              truncated: true,
            },
          },
        ],
        status: "running",
      },
    ];

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={runningSteps} summary="正在运行 cargo test" />,
    );

    // T-036：流式期间外层与当前步默认展开，运行中 exec 立即自动展开显示实时文本与截断提示。
    const capsule = screen.getByRole("button", { name: /正在运行 cargo test/ });
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    const execRow = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(execRow).toHaveAttribute("aria-expanded", "true");
    const detail = screen.getByRole("region", { name: "运行 cargo test 的详情" });
    expect(detail).toHaveAttribute("data-inline-terminal");
    expect(detail.querySelector("[data-inline-terminal-prompt]")).not.toBeNull();
    expect(detail).toHaveTextContent("cargo test");
    const notice = within(detail).getByText("仅显示最近 64 KiB 输出");
    expect(notice).toBeVisible();
    expect(detail.querySelector("[data-live-output]")).toHaveTextContent("line 1");
    expect(detail.querySelector("[data-live-output]")).toHaveTextContent("line 2");
    expect(detail.querySelector("[data-inline-terminal-cursor]")).not.toBeNull();

    // tool_call_finished 后进入 completed：外层自动收折并切回终态按步回溯视图；点开外层即全步展开，工具详情按需点开并呈最终视图。
    const finishedSteps = applyStepEvent(runningSteps, "r-live", {
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-term",
      toolName: "exec",
      output: { content: [{ type: "text", text: "exit 0\nall passed\n" }], isError: false },
      durationMs: 420,
    });
    rerender(<StepTimeline status="completed" steps={finishedSteps} summary="已完成 1 步" />);

    expect(screen.getByRole("button", { name: /已完成 1 步/ })).toHaveAttribute("aria-expanded", "false");
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /已完成 1 步/ }));
    expect(screen.getByRole("button", { name: /^第 1 步/ })).toHaveAttribute("aria-expanded", "true");
    const finalExecRow = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(finalExecRow).toHaveAttribute("aria-expanded", "false");
    await userEvent.setup({ delay: null }).click(finalExecRow);
    const finalDetail = screen.getByRole("region", { name: "运行 cargo test 的详情" });
    expect(finalDetail.querySelector("[data-live-output]")).toBeNull();
    expect(within(finalDetail).queryByText("仅显示最近 64 KiB 输出")).not.toBeInTheDocument();
    expect(finalDetail).not.toHaveTextContent("退出码 0");
    expect(finalDetail).toHaveTextContent("all passed");
  });

  it("用户手动收起运行中的 exec 行后，后续增量不会重新抢夺展开状态", async () => {
    const stepWith = (text: string): TimelineStep[] => [
      {
        id: "r-manual:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-term",
            toolName: "exec",
            arguments: { command: "npm test" },
            status: "running",
            liveOutput: { text, truncated: false },
          },
        ],
        status: "running",
      },
    ];

    const { rerender } = render(<StepTimeline running steps={stepWith("first\n")} summary="正在运行 npm test" />);
    const execRow = screen.getByRole("button", { name: /^运行 npm test/ });
    expect(execRow).toHaveAttribute("aria-expanded", "true");

    await userEvent.setup({ delay: null }).click(execRow);
    expect(execRow).toHaveAttribute("aria-expanded", "false");

    rerender(<StepTimeline running steps={stepWith("first\nsecond\n")} summary="正在运行 npm test" />);
    expect(execRow).toHaveAttribute("aria-expanded", "false");
  });

  it("cancelled 终端调用默认展开保留已收到的实时输出且整行保持中性灰", async () => {
    const runningSteps: TimelineStep[] = [
      {
        id: "r-cancel:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-term",
            toolName: "exec",
            arguments: { command: "cargo check" },
            status: "running",
            liveOutput: { text: "Checking agent-core\n", truncated: false },
          },
        ],
        status: "running",
      },
    ];
    const cancelled = closeRunningSteps(runningSteps, "cancelled");

    render(<StepTimeline status="cancelled" steps={cancelled} summary="已停止 1 步" />);
    expect(screen.getByRole("button", { name: /已停止 1 步/ })).toHaveAttribute("aria-expanded", "true");
    const toolItem = timelineRows()[0] as HTMLElement;
    expect(within(toolItem).getByText("已中止", { selector: "[data-tool-status]" })).toBeVisible();
    expect(within(toolItem).getAllByText("已中止")).toHaveLength(1);
    expect(toolItem.querySelector(":scope > p")).toBeNull();
    expect(within(toolItem).queryByRole("alert")).toBeNull();

    // T-052：带当屏实时输出的已中止终端默认保持展开，立即可见实时输出，且支持点击收起。
    const toolBtn = within(toolItem).getByRole("button", { name: /^运行 cargo check/ });
    expect(toolBtn).toHaveAttribute("aria-expanded", "true");
    const detail = screen.getByRole("region", { name: "运行 cargo check 的详情" });
    expect(detail.querySelector("[data-live-output]")).toHaveTextContent("Checking agent-core");
    await userEvent.setup({ delay: null }).click(toolBtn);
    expect(toolBtn).toHaveAttribute("aria-expanded", "false");
  });
});
