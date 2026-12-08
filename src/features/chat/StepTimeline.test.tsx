import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ChatStreamEvent, TraceStepDto } from "@/types/ipc-chat";
import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import { StepTimeline } from "./StepTimeline";
import { ToolRow } from "./StepTimelineRows";
import { applyStepEvent, closeRunningSteps } from "./trace-steps";

const MULTI_TOOL_STEP: TraceStepDto = {
  id: "run-g:step:0",
  stepIndex: 0,
  model: "claude-sonnet-4-5",
  durationMs: 1500,
  usage: { inputTokens: 100, outputTokens: 20 },
  thinkingText: "先读 README\n再执行命令",
  toolCalls: [
    {
      toolUseId: "tu-1",
      toolName: "read_file",
      arguments: { path: "README.md" },
      output: { content: [{ type: "text", text: "# 标题" }], isError: false },
      durationMs: 12,
      status: "completed",
    },
    {
      toolUseId: "tu-2",
      toolName: "run_cmd",
      arguments: { cmd: "env", api_key: "[REDACTED]" },
      output: { content: [{ type: "text", text: "TOKEN=[REDACTED]" }], isError: true },
      durationMs: 30,
      status: "error",
    },
  ],
  status: "completed",
};

function timelineList() {
  return screen.getByRole("list", { name: "执行步骤", hidden: true });
}

function timelineRows(container: HTMLElement = timelineList()): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>("[data-timeline-row]"));
}

function timelineSteps(container: HTMLElement = timelineList()): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>("[data-timeline-step]"));
}

describe("StepTimeline", () => {
  it("完成态胶囊：min-h-8 悬停填充、中性灰 ListChecks、结构化微分组与旋转 ChevronRight，默认收折", async () => {
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步" />);

    const capsule = screen.getByRole("button", { name: "已完成 1 步 1.5s ↑100 ↓20" });
    expect(capsule).toHaveClass(
      "min-h-8",
      "flex-wrap",
      "hover:bg-fill-hover",
      "rounded-sm",
      "text-fg-secondary",
    );
    expect(capsule).toHaveAttribute("aria-expanded", "false");
    expect(capsule).toHaveClass("bg-surface-raised", "shadow-card");
    expect(capsule.className).not.toMatch(/success|green|border/);
    expect(screen.getByText("已完成 1 步")).toHaveClass("tabular-nums");
    const durationGroup = capsule.querySelector('[data-metric-group="duration"]') as HTMLElement;
    const tokenGroup = capsule.querySelector('[data-metric-group="tokens"]') as HTMLElement;
    expect(durationGroup).toHaveClass("bg-surface-subtle", "rounded-xs", "tabular-nums");
    expect(durationGroup).toHaveTextContent("1.5s");
    expect(tokenGroup).toHaveClass("bg-surface-subtle", "rounded-xs", "tabular-nums");
    expect(tokenGroup).toHaveTextContent("↑100 ↓20");
    const listChecks = capsule.querySelector(".lucide-list-checks");
    expect(listChecks).not.toBeNull();
    expect(listChecks).toHaveClass("text-fg-secondary");
    expect(listChecks).not.toHaveClass("text-accent");
    expect(capsule.querySelector(".animate-breathe")).toBeNull();
    expect(screen.queryByRole("status")).not.toBeInTheDocument();

    const chevron = capsule.querySelector(".lucide-chevron-right");
    expect(chevron).not.toHaveClass("rotate-90");
    await userEvent.click(capsule);
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    expect(chevron).toHaveClass("rotate-90");
  });

  it("运行态胶囊：6px 呼吸点与 role=status 的实时动作，默认进入过程叙事流并可切换按步视图，不出现 ListChecks", async () => {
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
    expect(capsule.querySelector(".animate-breathe")).toHaveClass("size-1.5", "rounded-full", "bg-accent");
    expect(capsule.querySelector(".lucide-list-checks")).toBeNull();
    // T-052：运行态默认过程叙事流，不显示“第 1 步”步头；点击右上轻量“按步”按钮可切入按步视图。
    expect(document.querySelector("[data-step-timeline]")).toHaveAttribute("data-timeline-view", "process");
    expect(screen.queryByRole("button", { name: /^第 1 步/ })).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(document.querySelector("[data-step-timeline]")).toHaveAttribute("data-timeline-view", "steps");
    const stepHeader = screen.getByRole("button", { name: /^第 1 步/ });
    expect(stepHeader).toHaveAttribute("aria-expanded", "true");
  });

  it("单步多工具：1px 导轨无套框，轻量步头下推理行与每个工具各占一行，仅错误行切 text-danger", async () => {
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步" />);
    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const list = timelineList();
    expect(list).toHaveClass("border-l", "border-hairline");
    expect(list.className).not.toMatch(/shadow|rounded|bg-/);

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
    expect(reasoning).toHaveClass("h-7");
    expect(reasoning).toHaveTextContent("推理 先读 README");
    expect(reasoning.querySelector(".lucide-lightbulb")).not.toBeNull();

    const readRow = within(rows[1] as HTMLElement).getByRole("button");
    expect(readRow).toHaveTextContent("read_file README.md");
    expect(readRow).toHaveTextContent("12ms");
    expect(readRow.querySelector(".lucide-wrench")).toHaveClass("text-fg-secondary");
    expect(rows[1]?.querySelector(".text-danger")).toBeNull();

    const cmdRow = within(rows[2] as HTMLElement).getByRole("button");
    expect(cmdRow).toHaveTextContent("run_cmd env");
    expect(cmdRow.querySelector(".lucide-wrench")).toHaveClass("text-danger");
    expect(within(rows[2] as HTMLElement).getByText("TOKEN=[REDACTED]", { selector: "p" })).toHaveClass(
      "text-meta",
      "text-danger",
    );
  });

  it("每个工具行独立展开入参/出参等宽块，脱敏位置显示 [REDACTED]", async () => {
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步" />);
    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const cmdButton = screen.getByRole("button", { name: /run_cmd env/ });
    const readButton = screen.getByRole("button", { name: /read_file README\.md/ });
    await userEvent.click(cmdButton);
    expect(cmdButton).toHaveAttribute("aria-expanded", "true");
    expect(readButton).toHaveAttribute("aria-expanded", "false");

    const detail = screen.getByRole("region", { name: "run_cmd env 的详情" });
    expect(detail).toHaveClass(
      "bg-surface-subtle",
      "rounded-sm",
      "font-mono",
      "text-meta",
      "max-h-48",
      "overflow-auto",
    );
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
    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const rows = timelineRows();
    expect(rows).toHaveLength(1);
    const row = within(rows[0] as HTMLElement).getByRole("button");
    expect(row).toHaveTextContent("推理 内容已加密");
    expect(row).toHaveTextContent("900ms");

    await userEvent.click(row);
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
    await userEvent.click(step0Header);
    expect(step0Header).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(step0Header);
    expect(step0Header).toHaveAttribute("aria-expanded", "true");

    const rows = timelineRows();
    expect(rows.map((row) => row.dataset.timelineRow)).toEqual([
      "model",
      "model",
      "abnormal",
      "model",
      "abnormal",
    ]);
    expect(within(rows[0] as HTMLElement).getByRole("button")).toHaveTextContent("模型响应 claude-sonnet-4-5");

    const failedRow = rows[2] as HTMLElement;
    expect(failedRow).toHaveTextContent("执行失败");
    expect(failedRow.querySelector(".lucide-circle-x")).toHaveClass("text-danger");
    expect(within(failedRow).getByText("上游拒绝 [REDACTED]")).toHaveClass("text-danger");

    const cancelledRow = rows[4] as HTMLElement;
    expect(cancelledRow).toHaveTextContent("已中止");
    expect(cancelledRow.querySelector(".text-danger")).toBeNull();
  });

  it("已取消步骤中的 error 工具是真实报错：图标与出参首行为 danger，另补中性中止行（异常终态默认展开）", () => {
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
    expect(within(toolRow).getByText("退出码 2", { selector: "p" })).toHaveClass("text-danger");
    expect(within(toolRow).getByRole("button").querySelector(".lucide-wrench")).toHaveClass("text-danger");
    const abortedRow = rows[1] as HTMLElement;
    expect(abortedRow).toHaveTextContent("已中止");
    expect(abortedRow.querySelector(".text-danger")).toBeNull();
  });

  it("cancelled 工具中性显示，说明固定为“已中止”，展开区保留真实出参", async () => {
    // after_tool 期间取消：出参是工具真实输出（可带 isError），说明不取出参首行，配色不随 isError 变红。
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
    expect(within(toolRow).getByText("已中止", { selector: "p" })).toHaveClass("text-fg-secondary");
    expect(within(toolRow).queryByText("退出码 2", { selector: "p" })).not.toBeInTheDocument();
    expect(toolRow.querySelector(".text-danger")).toBeNull();
    const button = within(toolRow).getByRole("button");
    expect(button.querySelector(".lucide-wrench")).toHaveClass("text-fg-secondary");
    await userEvent.click(button);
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
            toolCalls: [{ toolUseId: "tu-g", toolName: "grep", arguments: { pattern: "unwrap" }, status: "cancelled" }],
            status: "cancelled",
          },
        ]}
        summary="已停止 1 步"
      />,
    );
    expect(screen.getByRole("button", { name: /已停止 1 步/ })).toHaveAttribute("aria-expanded", "true");
    const toolRow = screen.getByRole("button", { name: /^grep unwrap/ });
    expect(toolRow.querySelector(".lucide-wrench")).toHaveClass("text-fg-secondary");
    await userEvent.click(toolRow);
    const detail = screen.getByRole("region", { name: "grep unwrap 的详情" });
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
            toolCalls: [{ toolUseId: "t", toolName: "grep", arguments: { pattern: "unwrap" }, status: "running" }],
            status: "running",
          },
        ]}
        summary="正在执行 grep unwrap"
      />,
    );
    expect(screen.getByRole("button", { name: /正在执行 grep unwrap/ })).toHaveAttribute("aria-expanded", "true");
    const toolRow = screen.getByRole("button", { name: /^grep unwrap/ });
    expect(toolRow.querySelector(".animate-breathe")).not.toBeNull();
    expect(toolRow.querySelector(".lucide-wrench")).not.toBeNull();
    await userEvent.click(toolRow);
    expect(screen.getByRole("region", { name: "grep unwrap 的详情" })).toHaveTextContent("执行中");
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
                toolName: "file_read",
                arguments: { path: "src/main.tsx", offset: 1, limit: 200 },
                output: { content: [{ type: "text", text: "1| import x" }], isError: false },
                durationMs: 3,
                status: "completed",
              },
              {
                toolUseId: "b-2",
                toolName: "file_list",
                arguments: { path: "." },
                output: { content: [{ type: "text", text: "src/" }], isError: false },
                durationMs: 2,
                status: "completed",
              },
              {
                toolUseId: "b-3",
                toolName: "terminal_exec",
                arguments: { command: "cargo test" },
                output: { content: [{ type: "text", text: "exit_code: 0\nstdout:\nok\n" }], isError: false },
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
    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const readRow = screen.getByRole("button", { name: /^读取 src\/main\.tsx · 第 1–200 行/ });
    expect(readRow.querySelector(".lucide-file-text")).toHaveClass("text-fg-secondary");
    expect(readRow).not.toHaveTextContent("file_read");
    const listRow = screen.getByRole("button", { name: /^列出 工作区根目录/ });
    expect(listRow.querySelector(".lucide-folder-open")).not.toBeNull();
    const execRow = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(execRow.querySelector(".lucide-terminal")).not.toBeNull();

    await userEvent.click(execRow);
    const detail = screen.getByRole("region", { name: "运行 cargo test 的详情" });
    expect(detail).toHaveTextContent("terminal_exec");
    expect(detail).toHaveTextContent("$ cargo test");
    expect(detail).toHaveTextContent("退出码 0");
    expect(detail.querySelector(".text-danger")).toBeNull();
  });

  it("terminal_exec 报错时说明行为解析出的“退出码 1”且为 text-danger；解析失败回退出参首行", async () => {
    render(
      <StepTimeline
        steps={[
          {
            id: "e:step:0",
            stepIndex: 0,
            toolCalls: [
              {
                toolUseId: "e-1",
                toolName: "terminal_exec",
                arguments: { command: "cargo test" },
                output: { content: [{ type: "text", text: "exit_code: 1\nstderr:\nerror: 1 failed\n" }], isError: true },
                durationMs: 1200,
                status: "error",
              },
              {
                toolUseId: "e-2",
                toolName: "terminal_exec",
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
    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const rows = timelineRows();
    const failed = rows[0] as HTMLElement;
    // 说明行是 li 的直接子段落；折叠的展开区仍在 DOM 中，其中的状态行也叫“退出码 1”。
    expect(within(failed).getByText("退出码 1", { selector: "li > p" })).toHaveClass("text-meta", "text-danger");
    expect(within(failed).getByRole("button").querySelector(".lucide-terminal")).toHaveClass("text-danger");
    const blocked = rows[1] as HTMLElement;
    expect(within(blocked).getByText("命令命中内置高危拦截基线", { selector: "li > p" })).toHaveClass("text-danger");
  });

  it("cancelled 的内置工具仍中性显示“已中止”", () => {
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
                toolName: "terminal_exec",
                arguments: { command: "sleep 60" },
                output: { content: [{ type: "text", text: "exit_code: 1" }], isError: true },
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
    expect(within(toolRow).getByText("已中止", { selector: "li > p" })).toHaveClass("text-fg-secondary");
    expect(within(toolRow).queryByText("退出码 1", { selector: "li > p" })).not.toBeInTheDocument();
    expect(within(toolRow).getByRole("button").querySelector(".lucide-terminal")).toHaveClass("text-fg-secondary");
    expect(toolRow.querySelector(".text-danger")).toBeNull();
  });

  it("同一内置工具调用分别来自历史 DTO 与实时归并时，行文字与展开区文字完全相同", async () => {
    const args = { path: "src/lib.rs", old_string: "fn a() {\n  old();\n}", new_string: "fn a() {\n  new();\n}" };
    const output = { content: [{ type: "text" as const, text: "已在 src/lib.rs 中替换 1 处匹配（共 20 字节）" }], isError: false };
    const history: TraceStepDto = {
      id: "run-h:step:0",
      stepIndex: 0,
      toolCalls: [{ toolUseId: "h-1", toolName: "file_edit", arguments: args, output, durationMs: 5, status: "completed" }],
      status: "completed",
    };
    const live = [
      { type: "tool_call_started", stepIndex: 0, toolUseId: "h-1", toolName: "file_edit", arguments: args },
      { type: "tool_call_finished", stepIndex: 0, toolUseId: "h-1", toolName: "file_edit", output, durationMs: 5 },
    ] satisfies ChatStreamEvent[];
    const liveSteps = live.reduce<TraceStepDto[]>((steps, event) => applyStepEvent(steps, "run-h", event), []);

    async function renderedText(steps: TraceStepDto[]) {
      const { unmount } = render(<StepTimeline steps={steps} summary="已完成 1 步" />);
      await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));
      const row = screen.getByRole("button", { name: /^编辑 src\/lib\.rs/ });
      await userEvent.click(row);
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

  it("运行中 terminal_exec 随流式时间轴自动展开显示实时输出与截断提示，结束后外层收折、点开外层即全步展开并按需查看最终输出", async () => {
    const runningSteps: TimelineStep[] = [
      {
        id: "r-live:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-term",
            toolName: "terminal_exec",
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

    // T-036：流式期间外层与当前步默认展开，运行中 terminal_exec 立即自动展开显示实时文本与截断提示。
    const capsule = screen.getByRole("button", { name: /正在运行 cargo test/ });
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    const execRow = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(execRow).toHaveAttribute("aria-expanded", "true");
    const detail = screen.getByRole("region", { name: "运行 cargo test 的详情" });
    expect(detail).toHaveTextContent("$ cargo test");
    const notice = within(detail).getByText("仅显示最近 64 KiB 输出");
    expect(notice).toHaveClass("text-fg-secondary");
    expect(detail.querySelector("[data-live-output]")).toHaveTextContent("line 1");
    expect(detail.querySelector("[data-live-output]")).toHaveTextContent("line 2");

    // tool_call_finished 后进入 completed：外层自动收折并切回终态按步回溯视图；点开外层即全步展开，工具详情按需点开并呈 T-032 最终视图。
    const finishedSteps = applyStepEvent(runningSteps, "r-live", {
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-term",
      toolName: "terminal_exec",
      output: { content: [{ type: "text", text: "exit_code: 0\nstdout:\nall passed\n" }], isError: false },
      durationMs: 420,
    });
    rerender(<StepTimeline status="completed" steps={finishedSteps} summary="已完成 1 步" />);

    expect(screen.getByRole("button", { name: /已完成 1 步/ })).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));
    expect(screen.getByRole("button", { name: /^第 1 步/ })).toHaveAttribute("aria-expanded", "true");
    const finalExecRow = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(finalExecRow).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(finalExecRow);
    const finalDetail = screen.getByRole("region", { name: "运行 cargo test 的详情" });
    expect(finalDetail.querySelector("[data-live-output]")).toBeNull();
    expect(within(finalDetail).queryByText("仅显示最近 64 KiB 输出")).not.toBeInTheDocument();
    expect(finalDetail).toHaveTextContent("退出码 0");
    expect(finalDetail).toHaveTextContent("all passed");
  });

  it("用户手动收起运行中的 terminal_exec 行后，后续增量不会重新抢夺展开状态", async () => {
    const stepWith = (text: string): TimelineStep[] => [
      {
        id: "r-manual:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-term",
            toolName: "terminal_exec",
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

    await userEvent.click(execRow);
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
            toolName: "terminal_exec",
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
    expect(within(toolItem).getByText("已中止", { selector: "li > p" })).toHaveClass("text-fg-secondary");
    expect(toolItem.querySelector(".text-danger")).toBeNull();

    // T-052：带当屏实时输出的已中止终端默认保持展开，立即可见实时输出，且支持点击收起。
    const toolBtn = within(toolItem).getByRole("button");
    expect(toolBtn).toHaveAttribute("aria-expanded", "true");
    const detail = screen.getByRole("region", { name: "运行 cargo check 的详情" });
    expect(detail.querySelector("[data-live-output]")).toHaveTextContent("Checking agent-core");
    await userEvent.click(toolBtn);
    expect(toolBtn).toHaveAttribute("aria-expanded", "false");
  });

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
          toolName: "file_read",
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

    await userEvent.click(completedOuter);
    expect(completedOuter).toHaveAttribute("aria-expanded", "true");
    const step1Header = screen.getByRole("button", { name: "第 1 步 1.2s ↑600 ↓240" });
    const step2Header = screen.getByRole("button", { name: "第 2 步 claude-sonnet-4-5 800ms ↑100 ↓20" });
    expect(step1Header).toHaveAttribute("aria-expanded", "true");
    expect(step2Header).toHaveAttribute("aria-expanded", "true");

    // 第 1 步中间正文与工具行直接可见；第 2 步命中 closingStepId 仅见模型响应行，绝不重复渲染收尾正文。
    expect(screen.getByText("先读取配置并排查。")).toBeVisible();
    expect(screen.getByRole("button", { name: /^读取 README\.md/ })).toBeVisible();
    expect(screen.getByRole("button", { name: /模型响应 claude-sonnet-4-5/ })).toBeVisible();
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
    await userEvent.click(outer);
    expect(outer).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(outer);
    expect(outer).toHaveAttribute("aria-expanded", "true");
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const step1Header = screen.getByRole("button", { name: "第 1 步" });
    expect(step1Header).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(step1Header);
    expect(step1Header).toHaveAttribute("aria-expanded", "true");
    const step2Header = screen.getByRole("button", { name: "第 2 步" });
    await userEvent.click(step2Header);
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
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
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
    await userEvent.click(step1Header);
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

  it("T-041 指标带 Token 与速率缩写：千级起按 k/M 显示并以 title 给出精确值，展开详情保留千分位原值", async () => {
    const bigStep: TimelineStep = {
      id: "big:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5",
      durationMs: 2500,
      modelDurationMs: 2000,
      usage: { inputTokens: 123_456, outputTokens: 2_468, cacheReadTokens: 1_234_567 },
      thinkingText: "长上下文推理",
      toolCalls: [],
      status: "completed",
    };
    render(
      <StepTimeline
        status="completed"
        steps={[bigStep]}
        summary="已完成 1 步"
        summaryUsage={{ inputTokens: 1_234_567, outputTokens: 98_765 }}
      />,
    );

    const summaryTokens = document.querySelector('[data-token-scope="summary"]') as HTMLElement;
    const summaryInput = summaryTokens.querySelector('[data-token-direction="input"]') as HTMLElement;
    const summaryOutput = summaryTokens.querySelector('[data-token-direction="output"]') as HTMLElement;
    expect(summaryInput).toHaveTextContent("1.2M");
    expect(summaryInput).toHaveAttribute("title", "上行 1,234,567");
    expect(summaryOutput).toHaveTextContent("98.8k");
    expect(summaryOutput).toHaveAttribute("title", "下行 98,765");

    // 完成态外层默认收折，点开后单步直接展开。
    await userEvent.click(screen.getByRole("button", { name: /^已完成 1 步/ }));
    const stepTokens = document.querySelector('[data-token-scope="step"]') as HTMLElement;
    expect(stepTokens.querySelector('[data-token-direction="input"]')).toHaveTextContent("123k");
    // 千级起同样缩写，title 仍给精确值。
    expect(stepTokens.querySelector('[data-token-direction="output"]')).toHaveTextContent("2.5k");
    expect(stepTokens.querySelector('[data-token-direction="output"]')).toHaveAttribute("title", "下行 2,468");

    // 2,468 tok × 1000 / 2000ms = 1,234 tok/s，指标带缩写为 1.2k。
    const timing = document.querySelector('[data-step-metrics] [data-metric-group="timing"]') as HTMLElement;
    expect(timing).toHaveTextContent("1.2k tok/s");
    expect(timing.querySelector("[data-metric-rate]")).toHaveAttribute("title", "1234.0 tok/s");

    await userEvent.click(screen.getByRole("button", { name: /推理 长上下文推理/ }));
    const detail = screen.getByRole("region", { name: "推理与 Token 详情" });
    expect(detail).toHaveTextContent("上行123,456");
    expect(detail).toHaveTextContent("缓存读1,234,567");
    expect(detail).toHaveTextContent("速率1234.0 tok/s");
  });

  it("T-041 流中 Token 增长逐帧平滑过渡到真实值，不直接跳变", () => {
    const frames = new Map<number, FrameRequestCallback>();
    let nextId = 1;
    vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((callback) => {
      const id = nextId;
      nextId += 1;
      frames.set(id, callback);
      return id;
    });
    vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation((id) => {
      frames.delete(id);
    });
    function flush(timestampMs: number) {
      const callbacks = [...frames.values()];
      frames.clear();
      act(() => {
        for (const callback of callbacks) callback(timestampMs);
      });
    }
    const outputOf = () =>
      Number(
        (
          document.querySelector('[data-token-scope="step"] [data-token-direction="output"]')
            ?.textContent ?? ""
        ).replace(/[^\d]/g, ""),
      );

    const base: TimelineStep = {
      id: "s:step:0",
      stepIndex: 0,
      liveUsage: { inputTokens: 1200, outputTokens: 100 },
      text: "生成中",
      toolCalls: [],
      status: "running",
    };
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[base]} summary="正在生成" />,
    );
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(outputOf()).toBe(100);

    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[{ ...base, liveUsage: { inputTokens: 1200, outputTokens: 900 } }]}
        summary="正在生成"
      />,
    );
    // 变化当帧仍是旧值，随动画帧逐步逼近，最终精确落到 900。
    expect(outputOf()).toBe(100);
    flush(0);
    flush(120);
    const mid = outputOf();
    expect(mid).toBeGreaterThan(100);
    expect(mid).toBeLessThan(900);
    flush(1000);
    expect(outputOf()).toBe(900);
  });

  it("T-041 回合收口时进行中的 Token 过渡立即落定：权威用量与流中最后累计相同也不继续递增", () => {
    const frames = new Map<number, FrameRequestCallback>();
    let nextId = 1;
    vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((callback) => {
      const id = nextId;
      nextId += 1;
      frames.set(id, callback);
      return id;
    });
    vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation((id) => {
      frames.delete(id);
    });
    function flush(timestampMs: number) {
      const callbacks = [...frames.values()];
      frames.clear();
      act(() => {
        for (const callback of callbacks) callback(timestampMs);
      });
    }
    const outputOf = (scope: "summary" | "step") =>
      document.querySelector(`[data-token-scope="${scope}"] [data-token-direction="output"]`)?.textContent ?? "";

    const base: TimelineStep = {
      id: "f:step:0",
      stepIndex: 0,
      liveUsage: { inputTokens: 1200, outputTokens: 100 },
      text: "生成中",
      toolCalls: [],
      status: "running",
    };
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[base]} summary="正在生成" />,
    );
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[{ ...base, liveUsage: { inputTokens: 1200, outputTokens: 900 } }]}
        summary="正在生成"
      />,
    );
    flush(0);
    flush(120);
    expect(Number(outputOf("step").replace(/[^\d]/g, ""))).toBeLessThan(900);
    expect(Number(outputOf("summary").replace(/[^\d]/g, ""))).toBeLessThan(900);

    // 收口：步与汇总的目标值仍为 900，不再推进动画帧也应同步显示精确终值。
    const settled: TimelineStep = { id: base.id, stepIndex: base.stepIndex, text: "生成中", toolCalls: [], status: "running" };
    rerender(
      <StepTimeline
        status="completed"
        steps={[
          {
            ...settled,
            usage: { inputTokens: 1200, outputTokens: 900 },
            durationMs: 700,
            status: "completed",
          },
        ]}
        summary="已完成 1 步"
        summaryUsage={{ inputTokens: 1200, outputTokens: 900 }}
      />,
    );
    expect(outputOf("step")).toBe("↓900");
    expect(outputOf("summary")).toBe("↓900");
    expect(frames.size).toBe(0);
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
          toolName: "terminal_exec",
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
      toolName: "terminal_exec",
      arguments: { command: "cargo test" },
      reason: "需要确认终端命令",
      riskLevel: "medium",
      status: "pending",
    };

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[step0]} summary="正在运行 cargo test" />,
    );
    // 切入按步视图并由用户手动收折第 1 步与外层时间轴。
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    await userEvent.click(screen.getByRole("button", { name: "第 1 步" }));
    await userEvent.click(screen.getByRole("button", { name: /正在运行 cargo test/ }));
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
    expect(outerLocked).toHaveClass("cursor-default");
    expect(outerLocked).not.toHaveClass("hover:bg-fill-hover");
    expect(outerLocked.querySelector("svg.lucide-chevron-right")).toBeNull();
    expect(stepLocked).toHaveAttribute("aria-expanded", "true");
    expect(stepLocked).toHaveAttribute("aria-disabled", "true");
    expect(stepLocked).toHaveClass("cursor-default");
    expect(stepLocked).not.toHaveClass("hover:bg-fill-hover");
    expect(stepLocked.querySelector("svg.lucide-chevron-right")).toHaveClass("invisible");
    expect(stepLocked.querySelector(".animate-breathe")).toBeNull();
    const denyBtn = screen.getByRole("button", { name: "拒绝" });
    expect(denyBtn).toBeVisible();
    expect(denyBtn).toHaveFocus();

    // 锁定期点击外层与步头折叠按钮：一律忽略，不关闭也不篡改先前的 manualOpen=false 记忆。
    await userEvent.click(outerLocked);
    await userEvent.click(stepLocked);
    expect(outerLocked).toHaveAttribute("aria-expanded", "true");
    expect(stepLocked).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "拒绝" })).toBeVisible();

    // 进入 submitting 状态等待 resolve_approval：外层与所属步保持穿透锁定、按钮置灰且点击折叠仍被忽略。
    const submittingCard: ApprovalCardItem = {
      ...pendingCard,
      status: "submitting",
      submittedDecision: "once",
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
    await userEvent.click(screen.getByRole("button", { name: /正在运行 cargo test/ }));
    await userEvent.click(screen.getByRole("button", { name: "第 1 步" }));
    expect(screen.getByRole("button", { name: /正在运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");

    // 审批裁决完成解除锁定：恢复先前手动收折状态（未被 pending/submitting 锁定期点击翻转）。
    const resolvedCard: ApprovalCardItem = { ...pendingCard, status: "approved", submittedDecision: "once" };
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
    expect(unlockedOuter).toHaveClass("hover:bg-fill-hover");
    expect(unlockedOuter.querySelector("svg.lucide-chevron-right")).not.toBeNull();
    await userEvent.click(unlockedOuter);
    const unlockedStep = screen.getByRole("button", { name: "第 1 步" });
    expect(unlockedStep).toHaveAttribute("aria-expanded", "false");
    expect(unlockedStep).not.toHaveAttribute("aria-disabled");
    expect(unlockedStep).toHaveClass("hover:bg-fill-hover");
    expect(unlockedStep.querySelector("svg.lucide-chevron-right")).not.toHaveClass("invisible");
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
      toolName: "file_read",
      arguments: { path: "/etc/shadow" },
      reason: "路径超出工作区",
      riskLevel: "high",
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
        toolCalls: [{ toolUseId: "t0", toolName: "file_read", arguments: { path: "a.rs" }, status: "completed" }],
        status: "completed",
      },
      {
        id: "r-abn:step:1",
        stepIndex: 1,
        toolCalls: [
          {
            toolUseId: "t1",
            toolName: "terminal_exec",
            arguments: { command: "cargo test" },
            output: { content: [{ type: "text", text: "exit_code: 1" }], isError: true },
            status: "error",
          },
        ],
        status: "completed",
      },
      {
        id: "r-abn:step:2",
        stepIndex: 2,
        text: "达到步数上限前的最后一步",
        toolCalls: [{ toolUseId: "t2", toolName: "file_list", arguments: { path: "." }, status: "completed" }],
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

  it("T-038/T-040 双行结构化步头：超长模型名在首行独享横向空间仅截断自身，次行微分组对齐无挤压，展开详情渲染 <dl> 键值网格", async () => {
    const longModel = "accounts/fireworks/models/deepseek-v3p1-very-long-snapshot-identifier-20261206";
    const step: TimelineStep = {
      id: "r-metrics:step:0",
      stepIndex: 0,
      model: longModel,
      durationMs: 1850,
      firstTokenMs: 420,
      modelDurationMs: 1420,
      stopReason: { kind: "end_turn" },
      usage: {
        inputTokens: 1240,
        outputTokens: 100,
        cacheReadTokens: 800,
        cacheCreationTokens: 120,
        reasoningTokens: 45,
      },
      thinkingText: "先分析指标",
      toolCalls: [],
      status: "completed",
    };

    render(<StepTimeline status="completed" steps={[step]} summary="已完成 1 步" />);
    await userEvent.click(
      screen.getByRole("button", { name: "已完成 1 步 1.9s 100 tok/s ↑1.2k ↓100 缓存 65%" }),
    );

    const headerBtn = screen.getByRole("button", {
      name: `第 1 步 ${longModel} 1.9s 首字 420ms 100 tok/s ↑1.2k ↓100 缓存 65%`,
    });
    const modelNode = headerBtn.querySelector("[data-step-model]") as HTMLElement;
    const durationNode = headerBtn.querySelector("[data-step-duration]") as HTMLElement;
    const metricsNode = headerBtn.querySelector("[data-step-metrics]") as HTMLElement;
    const timingGroup = metricsNode.querySelector('[data-metric-group="timing"]') as HTMLElement;
    const tokenGroup = metricsNode.querySelector('[data-metric-group="tokens"]') as HTMLElement;
    // T-055：Token 组之后的缓存命中微分组，title 给出精确读写与上行。
    const cacheGroup = metricsNode.querySelector('[data-metric-group="cache"]') as HTMLElement;
    expect(cacheGroup).toHaveTextContent("缓存 65%");
    expect(cacheGroup).toHaveClass("bg-surface-subtle", "rounded-xs");
    expect(cacheGroup.className).not.toMatch(/shadow|border/);
    expect(cacheGroup).toHaveAttribute("title", "缓存命中 65%：缓存读 800 / 上行 1,240 · 缓存写 120");
    expect(tokenGroup.compareDocumentPosition(cacheGroup) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(modelNode).not.toBeNull();
    expect(modelNode).toHaveTextContent(longModel);
    expect(modelNode).toHaveAttribute("title", longModel);
    expect(modelNode).toHaveClass("min-w-0", "truncate", "font-mono", "text-meta", "text-fg-secondary");
    expect(durationNode).toHaveTextContent("1.9s");
    expect(metricsNode).toHaveClass("flex-wrap", "pl-5.5", "text-meta", "tabular-nums");
    expect(timingGroup).toHaveClass("bg-surface-subtle", "rounded-xs");
    expect(timingGroup).toHaveTextContent("首字 420ms 100 tok/s");
    expect(tokenGroup).toHaveClass("bg-surface-subtle", "rounded-xs");
    expect(tokenGroup).toHaveTextContent("↑1.2k ↓100");
    expect(timingGroup.className).not.toMatch(/shadow|border/);
    expect(tokenGroup.className).not.toMatch(/shadow|border/);

    // 展开推理详情区：以 <dl> 键值网格分三段呈现模型名（break-all）、计时与 Token 细分。
    await userEvent.click(screen.getByRole("button", { name: /推理 先分析指标/ }));
    const detail = screen.getByRole("region", { name: "推理与 Token 详情" });
    const identityDl = detail.querySelector('dl[data-usage-section="identity"]') as HTMLElement;
    const timingDl = detail.querySelector('dl[data-usage-section="timing"]') as HTMLElement;
    const tokensDl = detail.querySelector('dl[data-usage-section="tokens"]') as HTMLElement;
    expect(identityDl).toHaveClass("border-t", "border-hairline");
    expect(identityDl.querySelector("dd")).toHaveClass("break-all");
    expect(identityDl).toHaveTextContent(`模型${longModel}`);
    expect(timingDl).toHaveClass("border-t", "border-hairline");
    expect(timingDl).toHaveTextContent("首字420ms");
    expect(timingDl).toHaveTextContent("模型1.4s");
    expect(timingDl).toHaveTextContent("整步1.9s");
    expect(timingDl).toHaveTextContent("速率100.0 tok/s");
    expect(tokensDl).toHaveClass("border-t", "border-hairline");
    expect(tokensDl).toHaveTextContent("上行1,240");
    expect(tokensDl).toHaveTextContent("下行100");
    expect(tokensDl).toHaveTextContent("缓存读800");
    expect(tokensDl).toHaveTextContent("缓存写120");
    expect(tokensDl).toHaveTextContent("缓存命中65%");
    expect(tokensDl).toHaveTextContent("推理45");
  });

  it("T-055 协议未上报缓存读时步头无缓存微分组、详情无缓存命中，真实 0 命中显示 0%", async () => {
    const base = {
      model: "gpt-5",
      durationMs: 900,
      firstTokenMs: 200,
      modelDurationMs: 800,
      stopReason: { kind: "end_turn" as const },
      thinkingText: "核对用量",
      toolCalls: [],
      status: "completed" as const,
    };
    const steps: TimelineStep[] = [
      { ...base, id: "r-cache:step:0", stepIndex: 0, usage: { inputTokens: 1200, outputTokens: 50 } },
      {
        ...base,
        id: "r-cache:step:1",
        stepIndex: 1,
        usage: { inputTokens: 1200, outputTokens: 50, cacheReadTokens: 0 },
      },
    ];
    render(<StepTimeline status="completed" steps={steps} summary="已完成 2 步" />);
    await userEvent.click(screen.getByRole("button", { name: /^已完成 2 步/ }));

    const step0 = document.querySelector('[data-timeline-step="r-cache:step:0"]') as HTMLElement;
    const step1 = document.querySelector('[data-timeline-step="r-cache:step:1"]') as HTMLElement;
    expect(step0.querySelector('[data-metric-group="tokens"]')).not.toBeNull();
    expect(step0.querySelector('[data-metric-group="cache"]')).toBeNull();
    expect(step0).not.toHaveTextContent("缓存命中");
    expect(step1.querySelector('[data-metric-group="cache"]')).toHaveTextContent("缓存 0%");
    // T-056：终态汇总条对真实 0 命中同样展示 0%，未上报步不稀释分母。
    const summaryCache = document.querySelector('[data-cache-scope="turn"]') as HTMLElement;
    expect(summaryCache).toHaveTextContent("缓存 0%");
    expect(summaryCache).toHaveAttribute("title", "本轮缓存命中 0%：缓存读 0 / 上行 1,200（统计 1 步）");
  });

  it("T-056 终态回合汇总条展示加权平均纯生成速率与本轮缓存命中率；运行态隐藏、终态显现", () => {
    const step0: TimelineStep = {
      id: "t56:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5",
      durationMs: 1500,
      firstTokenMs: 420,
      modelDurationMs: 1420,
      usage: { inputTokens: 900, outputTokens: 200, cacheReadTokens: 420, cacheCreationTokens: 80 },
      toolCalls: [],
      status: "completed",
    };
    const step1Live: TimelineStep = {
      id: "t56:step:1",
      stepIndex: 1,
      model: "claude-sonnet-4-5",
      startedAtMs: 10_000,
      liveUsage: { inputTokens: 1500, cacheReadTokens: 1000 },
      toolCalls: [],
      status: "running",
    };

    // 运行态：即便前序步已有权威速率/缓存且当前步带 liveUsage，汇总条不展示平均速率与缓存命中率。
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[step0, step1Live]} summary="正在生成" />,
    );
    const liveHeader = document.querySelector("[data-timeline-header]") as HTMLElement;
    expect(liveHeader.querySelector('[data-metric-group="duration"] .bg-hairline')).toBeNull();
    expect(liveHeader.querySelector('[data-rate-scope="turn"]')).toBeNull();
    expect(liveHeader.querySelector('[data-cache-scope="turn"]')).toBeNull();

    // 切入终态：汇总条同时展示总耗时、发丝竖线、加权平均纯生成速率（300 tok / 2000ms = 150 tok/s）与本轮缓存命中率（420/900 = 47%，第 2 步未上报不稀释）。
    const step1Done: TimelineStep = {
      id: "t56:step:1",
      stepIndex: 1,
      model: "claude-sonnet-4-5",
      durationMs: 1700,
      firstTokenMs: 300,
      modelDurationMs: 1300,
      usage: { inputTokens: 200, outputTokens: 100 },
      toolCalls: [],
      status: "completed",
    };
    rerender(<StepTimeline status="completed" steps={[step0, step1Done]} summary="已完成 2 步" />);

    const summaryBtn = screen.getByRole("button", {
      name: "已完成 2 步 3.2s 150 tok/s ↑1.1k ↓300 缓存 47%",
    });
    const durationGroup = summaryBtn.querySelector('[data-metric-group="duration"]') as HTMLElement;
    expect(durationGroup.querySelector("[data-summary-duration]")).toHaveTextContent("3.2s");
    expect(durationGroup.querySelector(".bg-hairline")).not.toBeNull();
    const rateNode = durationGroup.querySelector('[data-rate-scope="turn"]') as HTMLElement;
    expect(rateNode).toHaveTextContent("150 tok/s");
    expect(rateNode).toHaveAttribute(
      "title",
      "本轮平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 2 步）",
    );

    const tokenGroup = summaryBtn.querySelector('[data-token-scope="summary"]') as HTMLElement;
    const cacheGroup = summaryBtn.querySelector('[data-cache-scope="turn"]') as HTMLElement;
    expect(cacheGroup).toHaveTextContent("缓存 47%");
    expect(cacheGroup).toHaveAttribute(
      "title",
      "本轮缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80（统计 1 步）",
    );
    expect(tokenGroup.compareDocumentPosition(cacheGroup) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("T-056 终态仅有速率无整步耗时时不画多余分隔线；异常终态有已完成步照常展示、全无统计项则省略", () => {
    const rateOnlyStep: TimelineStep = {
      id: "t56-rate:step:0",
      stepIndex: 0,
      modelDurationMs: 1000,
      usage: { inputTokens: 100, outputTokens: 80 },
      toolCalls: [],
      status: "completed",
    };
    const { rerender } = render(
      <StepTimeline status="completed" steps={[rateOnlyStep]} summary="已完成 1 步" />,
    );
    const rateOnlyBtn = screen.getByRole("button", { name: "已完成 1 步 80.0 tok/s ↑100 ↓80" });
    const durationGroup = rateOnlyBtn.querySelector('[data-metric-group="duration"]') as HTMLElement;
    expect(durationGroup.querySelector("[data-summary-duration]")).toBeNull();
    expect(durationGroup.querySelector(".bg-hairline")).toBeNull();
    expect(durationGroup.querySelector('[data-rate-scope="turn"]')).toHaveTextContent("80.0 tok/s");
    expect(rateOnlyBtn.querySelector('[data-cache-scope="turn"]')).toBeNull();

    // 异常终态（cancelled）：前序已完成步贡献速率与缓存，后序被中止空步不稀释。
    rerender(
      <StepTimeline
        status="cancelled"
        steps={[
          {
            id: "t56-cancel:step:0",
            stepIndex: 0,
            durationMs: 1200,
            firstTokenMs: 200,
            modelDurationMs: 1200,
            usage: { inputTokens: 1000, outputTokens: 64, cacheReadTokens: 600 },
            toolCalls: [],
            status: "completed",
          },
          { id: "t56-cancel:step:1", stepIndex: 1, toolCalls: [], status: "cancelled" },
        ]}
        summary="已停止 2 步"
      />,
    );
    const cancelledBtn = screen.getByRole("button", {
      name: "已停止 2 步 1.2s 64.0 tok/s ↑1.0k ↓64 缓存 60%",
    });
    expect(cancelledBtn.querySelector('[data-rate-scope="turn"]')).toHaveAttribute(
      "title",
      "本轮平均速率 64.0 tok/s：下行 64 / 纯生成 1.0s（统计 1 步）",
    );
    expect(cancelledBtn.querySelector('[data-cache-scope="turn"]')).toHaveAttribute(
      "title",
      "本轮缓存命中 60%：缓存读 600 / 上行 1,000（统计 1 步）",
    );

    // 异常终态（failed）全部步骤均无可统计数据：绝不虚构 0 tok/s 或 0%。
    rerender(
      <StepTimeline
        status="failed"
        steps={[{ id: "t56-fail:step:0", stepIndex: 0, durationMs: 50, error: "超时", toolCalls: [], status: "failed" }]}
        summary="未完成 1 步"
      />,
    );
    const failedBtn = screen.getByRole("button", { name: "未完成 1 步 50ms" });
    expect(failedBtn.querySelector('[data-metric-group="duration"] .bg-hairline')).toBeNull();
    expect(failedBtn.querySelector('[data-rate-scope="turn"]')).toBeNull();
    expect(failedBtn.querySelector('[data-cache-scope="turn"]')).toBeNull();
  });

  it("T-038/T-040 ModelRow 展开模型步详情完整呈现停止原因与 <dl> 网格，空白 model 回退未知且极简步省略次行", async () => {
    const modelStep: TimelineStep = {
      id: "r-model:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5-20250929",
      durationMs: 1400,
      firstTokenMs: 360,
      modelDurationMs: 1360,
      stopReason: { kind: "end_turn" },
      usage: {
        inputTokens: 1240,
        outputTokens: 100,
        cacheReadTokens: 600,
        cacheCreationTokens: 80,
        reasoningTokens: 20,
      },
      toolCalls: [],
      status: "completed",
    };
    const blankModelStep: TimelineStep = {
      id: "r-model:step:1",
      stepIndex: 1,
      model: "   ",
      durationMs: 500,
      stopReason: { kind: "other", value: "custom_stop" },
      toolCalls: [],
      status: "completed",
    };

    render(<StepTimeline status="completed" steps={[modelStep, blankModelStep]} summary="已完成 2 步" />);
    await userEvent.click(
      screen.getByRole("button", { name: "已完成 2 步 1.9s 100 tok/s ↑1.2k ↓100 缓存 48%" }),
    );

    // 第 1 步（有模型）：T-052 终态全步默认展开，直接点开“模型响应”核验三段 <dl> 细分。
    const step1Header = screen.getByRole("button", {
      name: "第 1 步 claude-sonnet-4-5-20250929 1.4s 首字 360ms 100 tok/s ↑1.2k ↓100 缓存 48%",
    });
    expect(step1Header).toHaveAttribute("aria-expanded", "true");
    const step1Item = step1Header.closest("[data-timeline-step]") as HTMLElement;
    await userEvent.click(within(step1Item).getByRole("button", { name: /^模型响应 claude-sonnet-4-5-20250929/ }));
    const modelDetail1 = within(step1Item).getByRole("region", { name: "模型步详情" });
    const identity1 = modelDetail1.querySelector('dl[data-usage-section="identity"]') as HTMLElement;
    const timing1 = modelDetail1.querySelector('dl[data-usage-section="timing"]') as HTMLElement;
    const tokens1 = modelDetail1.querySelector('dl[data-usage-section="tokens"]') as HTMLElement;
    expect(within(identity1).getAllByText("模型")).toHaveLength(1);
    expect(identity1).toHaveTextContent("模型claude-sonnet-4-5-20250929");
    expect(identity1).toHaveTextContent("停止原因end_turn");
    expect(timing1).toHaveTextContent("首字360ms");
    expect(timing1).toHaveTextContent("模型1.4s");
    expect(timing1).toHaveTextContent("整步1.4s");
    expect(timing1).toHaveTextContent("速率100.0 tok/s");
    expect(tokens1).toHaveTextContent("上行1,240");
    expect(tokens1).toHaveTextContent("下行100");
    expect(tokens1).toHaveTextContent("缓存读600");
    expect(tokens1).toHaveTextContent("缓存写80");
    expect(tokens1).toHaveTextContent("缓存命中48%");
    expect(tokens1).toHaveTextContent("推理20");

    // 第 2 步（纯空白 model + 极简步无 TTFT/速率/Token）：默认展开且步头不渲染模型与次行；模型步详情回退“模型 未知”。
    const step2Header = screen.getByRole("button", { name: "第 2 步 500ms" });
    expect(step2Header).toHaveAttribute("aria-expanded", "true");
    expect(step2Header.querySelector("[data-step-model]")).toBeNull();
    expect(step2Header.querySelector("[data-step-metrics]")).toBeNull();
    const step2Item = step2Header.closest("[data-timeline-step]") as HTMLElement;
    await userEvent.click(within(step2Item).getByRole("button", { name: /^模型响应/ }));
    const modelDetail2 = within(step2Item).getByRole("region", { name: "模型步详情" });
    const identity2 = modelDetail2.querySelector('dl[data-usage-section="identity"]') as HTMLElement;
    const timing2 = modelDetail2.querySelector('dl[data-usage-section="timing"]') as HTMLElement;
    expect(within(identity2).getAllByText("模型")).toHaveLength(1);
    expect(identity2).toHaveTextContent("模型未知");
    expect(identity2).toHaveTextContent("停止原因other custom_stop");
    expect(timing2).toHaveTextContent("整步500ms");
    expect(modelDetail2.querySelector('dl[data-usage-section="tokens"]')).toBeNull();
  });

  describe("T-040 实时秒表、Anthropic 流首无 ↓0 与审批挂起暂停/恢复", () => {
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
          toolName: "file_read",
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
          toolName: "file_read",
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
          toolName: "terminal_exec",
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
          toolName: "terminal_exec",
          arguments: { command: "cargo test" },
          reason: "执行测试命令需确认",
          riskLevel: "medium",
        },
        20_700,
      );
      const pendingCard: ApprovalCardItem = {
        sessionId: "s1",
        runId: "run-ap",
        stepIndex: 0,
        toolUseId: "tu-wait",
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
        reason: "执行测试命令需确认",
        riskLevel: "medium",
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
      expect(document.querySelector("[data-step-duration]")).toHaveClass("text-fg-secondary");
      expect(document.querySelector('[data-timeline-step="run-ap:step:0"] .animate-breathe')).toBeNull();

      const toolMetricsPaused = Array.from(
        document.querySelectorAll('[data-timeline-row="tool"] [data-row-metric]'),
      );
      expect(toolMetricsPaused[0]).toHaveTextContent("180ms");
      expect(toolMetricsPaused[1]).toHaveTextContent("0.4s");
      expect(toolMetricsPaused[1]).toHaveClass("text-fg-secondary");
      expect(toolMetricsPaused[1]?.querySelector(".animate-breathe")).toBeNull();
      // 琥珀色仅允许出现在高风险 ApprovalCard 内部，常规卡整卡亦无琥珀色。
      const warningsOutsideCard = Array.from(document.querySelectorAll(".text-warning")).filter(
        (node) => node.closest("[data-approval-card]") === null,
      );
      expect(warningsOutsideCard).toHaveLength(0);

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
      const approvedCard: ApprovalCardItem = { ...pendingCard, status: "approved", submittedDecision: "once" };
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

    it("UsageDetail 仅渲染真实已上报键：Anthropic 流首仅知上行与缓存读时不虚构下行 0", async () => {
      const partialStep: TimelineStep = {
        id: "r-partial:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5-20250929",
        startedAtMs: 1000,
        liveUsage: { inputTokens: 1500, cacheReadTokens: 1000 },
        thinkingText: "先分析上下文",
        toolCalls: [],
        status: "running",
      };
      render(<StepTimeline running status="streaming" steps={[partialStep]} summary="正在思考" />);

      await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
      await userEvent.click(screen.getByRole("button", { name: /推理 先分析上下文/ }));
      const detail = screen.getByRole("region", { name: "推理与 Token 详情" });
      const tokensDl = detail.querySelector('dl[data-usage-section="tokens"]') as HTMLElement;
      expect(tokensDl).not.toBeNull();
      expect(tokensDl).toHaveTextContent("上行1,500");
      expect(tokensDl).toHaveTextContent("缓存读1,000");
      expect(tokensDl).not.toHaveTextContent("下行");
      expect(tokensDl).not.toHaveTextContent("推理");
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
            toolName: "terminal_exec",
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
              toolName: "file_read",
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

    it("外层先折叠时挂载的运行中 terminal_exec 在展开外层后自动展开一次，手动收起后不抢夺且结束后保持当前态", async () => {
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
            toolName: "terminal_exec",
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
      await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));

      // 用户在终端开始前先收起外层时间轴。
      const outer = screen.getByRole("button", { name: /正在生成/ });
      await userEvent.click(outer);
      expect(outer).toHaveAttribute("aria-expanded", "false");

      // 外层收起状态下 terminal_exec 挂载，此时 stepVisible=false，不应提前自动展开。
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
      await userEvent.click(screen.getByRole("button", { name: /正在运行 cargo test/ }));
      const execRow = screen.getByRole("button", { name: /^运行 cargo test/ });
      expect(execRow).toHaveAttribute("aria-expanded", "true");

      // 终端结束（autoExpand 退回 false）：自动展开态保持不收起。
      const finishedStep: TimelineStep = {
        ...withRunningTerminal,
        status: "completed",
        toolCalls: [
          {
            toolUseId: "tu-delayed",
            toolName: "terminal_exec",
            arguments: { command: "cargo test" },
            output: { content: [{ type: "text", text: "exit_code: 0\nstdout:\nok\n" }], isError: false },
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
      await userEvent.click(screen.getByRole("button", { name: /^运行 cargo test/ }));
      expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute(
        "aria-expanded",
        "false",
      );
    });

    it("ExpandableRow 在 autoExpand 激活前被用户手动展开再收起，后续 autoExpand 变真时不覆盖用户选择", async () => {
      const runningCall: TimelineStep["toolCalls"][number] = {
        toolUseId: "tu-pre-manual",
        toolName: "terminal_exec",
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
      await userEvent.click(rowButton);
      expect(rowButton).toHaveAttribute("aria-expanded", "true");
      await userEvent.click(rowButton);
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

    it("T-051 刚启动即被审批拦截的工具行（< 100ms）右侧留白，不渲染 0.0s、等待审批或多余呼吸点", () => {
      const step: TimelineStep = {
        id: "r-quick:step:0",
        stepIndex: 0,
        startedAtMs: 1000,
        pausedAtMs: 3000,
        toolCalls: [
          {
            toolUseId: "tu-list",
            toolName: "file_list",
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
        toolName: "file_list",
        arguments: { path: "." },
        reason: "工具 `file_list` 未命中任何放行规则，按默认策略需人工审批",
        riskLevel: "medium",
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
      // 审批卡对齐到 px-2 容器并展示还原后的工作区路径。
      const card = screen.getByRole("group", { name: "请求列出目录" });
      expect(card.parentElement).toHaveClass("px-2");
      expect(card.querySelector("pre")).toHaveTextContent("C:\\work\\zach-agent");
      // 切入按步视图核验步头右侧静态冻结耗时 2.0s 且不重复“等待审批”。
      fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
      expect(document.querySelector("[data-step-duration]")).toHaveTextContent("2.0s");
      expect(document.querySelectorAll("[data-step-timeline] .animate-breathe")).toHaveLength(1);
    });

    it("T-051 terminal_exec 两阶段事件序（先 tool_call_started 再 approval_requested）暂收自动展开，获批恢复、拒绝不弹开且尊重手动展开", async () => {
      const runningCall: TimelineStep["toolCalls"][number] = {
        toolUseId: "tu-exec-wait",
        toolName: "terminal_exec",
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
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
        reason: "执行终端命令需确认",
        riskLevel: "medium",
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
            new Map([[runningStep.id, [{ ...pendingCard, status: "approved", submittedDecision: "once" }]]])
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
      await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));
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
      await userEvent.click(screen.getByRole("button", { name: /^运行 cargo test/ }));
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
            toolName: "file_read",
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
  });

  describe("T-052 双模式展示：运行态过程叙事流、终态全步展开与克制视图切换", () => {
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

      // 思考进行中：自动展开限高 max-h-24 预览，行内标题使用简洁“思考”避免与顶部“正在思考”重复。
      const thinkingBtn = screen.getByRole("button", { name: /^思考/ });
      expect(thinkingBtn).toHaveAttribute("aria-expanded", "true");
      const thinkingRegion = screen.getByRole("region", { name: "思考过程详情" });
      expect(thinkingRegion.querySelector("[data-live-thinking]")).toHaveClass("max-h-24");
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

      // 编辑里程碑保留 +1 -2 语义增删着色统计。
      const editBtn = screen.getByRole("button", { name: /^编辑 src\/features\/chat\/StepGroup\.tsx/ });
      const statsEl = editBtn.querySelector("[data-tool-stats]");
      expect(statsEl).toHaveTextContent("+1 -2");
      expect(statsEl?.querySelector(".text-success")).toHaveTextContent("+1");
      expect(statsEl?.querySelector(".text-danger")).toHaveTextContent("-2");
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
      expect(fullThinkRegion.querySelector("pre")).toHaveClass("max-h-48");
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

      // 工具行自身完整承接拒绝红字说明与中止中性说明。
      const rows = Array.from(document.querySelectorAll('[data-timeline-row="tool"]')) as HTMLElement[];
      expect(rows).toHaveLength(3);
      expect(rows[1]?.querySelector("p")).toHaveTextContent("已拒绝：用户拒绝了本次工具调用");
      expect(rows[1]?.querySelector("p")).toHaveClass("text-danger");
      expect(rows[2]?.querySelector("p")).toHaveTextContent("已中止");
      expect(rows[2]?.querySelector("p")).toHaveClass("text-fg-secondary");

      // 无工具行承接的兜底拒绝卡渲染为单行轻量状态行（无大卡片边框与详情块）。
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
      expect(compactCard).not.toHaveClass("border-border-strong");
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

      // aborted 竞态行：显示中性“已中止”，不倒退显示“等待审批”或呼吸点，且终端不自动展开。
      const abortRow = rows[0] as HTMLElement;
      expect(abortRow.querySelector("p")).toHaveTextContent("已中止");
      expect(abortRow.querySelector("p")).toHaveClass("text-fg-secondary");
      expect(abortRow.querySelector("[data-row-metric]")).toBeNull();
      expect(within(abortRow).getByRole("button")).toHaveAttribute("aria-expanded", "false");

      // running + 无 resolvedReason 的 denied 行：立即显示红字“已拒绝”（无多余冒号），不显示“等待审批”。
      const denyRow = rows[1] as HTMLElement;
      expect(denyRow.querySelector("p")).toHaveTextContent(/^已拒绝$/);
      expect(denyRow.querySelector("p")).toHaveClass("text-danger");
      expect(denyRow.querySelector("[data-row-metric]")).toBeNull();
    });
  });
});
