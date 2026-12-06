import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem, ChatStreamEvent, TimelineStep, TraceStepDto } from "@/types/chat";

import { StepTimeline } from "./StepTimeline";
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
  it("完成态胶囊：h-8 悬停填充、中性灰 ListChecks、tabular-nums 摘要与旋转 ChevronRight，默认收折", async () => {
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步 · 1.5s · ↑100 ↓20" />);

    const capsule = screen.getByRole("button", { name: /已完成 1 步/ });
    expect(capsule).toHaveClass("h-8", "hover:bg-fill-hover", "rounded-sm", "text-fg-secondary");
    expect(capsule).toHaveAttribute("aria-expanded", "false");
    expect(capsule.className).not.toMatch(/success|green|shadow|border/);
    expect(screen.getByText("已完成 1 步 · 1.5s · ↑100 ↓20")).toHaveClass("tabular-nums");
    expect(capsule.querySelector(".lucide-list-checks")).not.toBeNull();
    expect(capsule.querySelector(".animate-breathe")).toBeNull();
    expect(screen.queryByRole("status")).not.toBeInTheDocument();

    const chevron = capsule.querySelector(".lucide-chevron-right");
    expect(chevron).not.toHaveClass("rotate-90");
    await userEvent.click(capsule);
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    expect(chevron).toHaveClass("rotate-90");
  });

  it("运行态胶囊：6px 呼吸点与 role=status 的实时动作，默认展开外层与当前步，不出现 ListChecks", () => {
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
    expect(capsule.querySelector(".animate-breathe")).toHaveClass("size-1.5", "rounded-full", "bg-fg-secondary");
    expect(capsule.querySelector(".lucide-list-checks")).toBeNull();
    const stepHeader = screen.getByRole("button", { name: /^第 1 步/ });
    expect(stepHeader).toHaveAttribute("aria-expanded", "true");
  });

  it("单步多工具：1px 导轨无套框，轻量步头下推理行与每个工具各占一行，仅错误行切 text-danger", async () => {
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步" />);
    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const list = timelineList();
    expect(list).toHaveClass("border-l", "border-hairline");
    expect(list.className).not.toMatch(/shadow|rounded|bg-/);

    // T-036/T-038：外层含单步聚合容器（1 步完成态点开外层即默认展开该步），步头左右分栏带清晰空格分隔，步内依次展示推理与工具行。
    const stepItems = timelineSteps(list);
    expect(stepItems).toHaveLength(1);
    const stepHeader = within(stepItems[0] as HTMLElement).getByRole("button", {
      name: "第 1 步 claude-sonnet-4-5 1.5s · ↑100 ↓20",
    });
    expect(stepHeader).toHaveAttribute("aria-expanded", "true");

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
    expect(detail).toHaveTextContent("Token ↑5 ↓7 · 推理 3");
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

    // T-036：异常终态外层默认展开，第 1 步（已完成非末步）默认折叠，第 2 步（failed）与第 3 步（cancelled/末步）默认展开。
    expect(screen.getByRole("button", { name: /未完成 3 步/ })).toHaveAttribute("aria-expanded", "true");
    const step0Header = screen.getByRole("button", { name: /^第 1 步/ });
    expect(step0Header).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByRole("button", { name: /^第 2 步/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: /^第 3 步/ })).toHaveAttribute("aria-expanded", "true");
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

  it("运行中 terminal_exec 随流式时间轴自动展开显示实时输出与截断提示，结束后外层收折、点开时该行保持展开并切换最终输出", async () => {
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

    // tool_call_finished 后进入 completed：外层自动收折，点击展开后工具行仍保持展开且已切换 T-032 最终视图。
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
    expect(screen.getByRole("button", { name: /^运行 cargo test/ })).toHaveAttribute("aria-expanded", "true");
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

    await userEvent.click(within(toolItem).getByRole("button"));
    const detail = screen.getByRole("region", { name: "运行 cargo check 的详情" });
    expect(detail.querySelector("[data-live-output]")).toHaveTextContent("Checking agent-core");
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

    // 流式期间外层与两步均展开，步内文本直接可见。
    const outer = screen.getByRole("button", { name: /正在生成/ });
    expect(outer).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 1 步 1.2s · ↑600 ↓240" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("先读取配置并排查。")).toBeVisible();
    expect(screen.getByText("最终回复结论")).toBeVisible();

    // 正常完成且用户未手动切换：外层自动收折，点开外层后两步默认收敛为折叠态（与历史加载一致）。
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
        summary="已完成 2 步 · 2.0s · ↑700 ↓260"
      />,
    );
    const completedOuter = screen.getByRole("button", { name: /已完成 2 步/ });
    expect(completedOuter).toHaveAttribute("aria-expanded", "false");

    await userEvent.click(completedOuter);
    expect(completedOuter).toHaveAttribute("aria-expanded", "true");
    const step1Header = screen.getByRole("button", { name: "第 1 步 1.2s · ↑600 ↓240" });
    const step2Header = screen.getByRole("button", { name: "第 2 步 claude-sonnet-4-5 800ms · ↑100 ↓20" });
    expect(step1Header).toHaveAttribute("aria-expanded", "false");
    expect(step2Header).toHaveAttribute("aria-expanded", "false");

    // 点开第 2 步：因为 closingStepId 命中，仅见模型响应行，绝不重复渲染已在底部铺出的“最终回复结论”。
    await userEvent.click(step2Header);
    expect(step2Header).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: /模型响应 claude-sonnet-4-5/ })).toBeVisible();
    expect(screen.queryByText("最终回复结论")).not.toBeInTheDocument();

    // 点开第 1 步：可见中间正文与工具行。
    await userEvent.click(step1Header);
    expect(screen.getByText("先读取配置并排查。")).toBeVisible();
    expect(screen.getByRole("button", { name: /^读取 README\.md/ })).toBeVisible();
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
    // 先收起再重新展开外层（manualOpen=true），同时手动收起第 1 步（manualOpen=false）。
    await userEvent.click(outer);
    expect(outer).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(outer);
    expect(outer).toHaveAttribute("aria-expanded", "true");
    const step1Header = screen.getByRole("button", { name: "第 1 步" });
    await userEvent.click(step1Header);
    expect(step1Header).toHaveAttribute("aria-expanded", "false");

    const doneSteps: TimelineStep[] = [
      liveSteps[0] as TimelineStep,
      { ...(liveSteps[1] as TimelineStep), status: "completed" },
    ];
    rerender(<StepTimeline status="completed" steps={doneSteps} summary="已完成 2 步" />);
    // 外层保持用户手动展开态；第 1 步保持手动折叠；未碰过的第 2 步收敛为折叠态。
    expect(screen.getByRole("button", { name: /已完成 2 步/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "false");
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
    // 先由用户手动收折第 1 步与外层时间轴。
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
    expect(stepLocked).toHaveAttribute("aria-expanded", "true");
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
    expect(screen.getByRole("button", { name: /正在运行 cargo test/ })).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(screen.getByRole("button", { name: /正在运行 cargo test/ }));
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "false");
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
    expect(within(trailingBox).queryByRole("button", { name: "始终允许" })).toBeNull();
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
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 3 步" })).toHaveAttribute("aria-expanded", "true");

    for (const outcome of ["max_steps_exceeded", "cancelled", "failed"] as const) {
      rerender(<StepTimeline status={outcome} steps={steps} summary="异常终态 3 步" />);
      expect(screen.getByRole("button", { name: /异常终态 3 步/ })).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "false");
      // 第 2 步虽为 completed 但含 error 工具，第 3 步为末步：均保持展开。
      expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByRole("button", { name: "第 3 步" })).toHaveAttribute("aria-expanded", "true");
    }
  });

  it("T-038 步头左右分栏：超长模型名仅截断自身并带 title，右侧 TTFT/速率/↑↓ 不被挤压，展开详情含完整细分", async () => {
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

    render(
      <StepTimeline
        status="completed"
        steps={[step]}
        summary="已完成 1 步 · 1.9s · ↑1,240 ↓100"
      />,
    );
    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步 · 1\.9s · ↑1,240 ↓100/ }));

    const headerBtn = screen.getByRole("button", {
      name: `第 1 步 ${longModel} 首字 420ms · 100.0 tok/s · ↑1,240 ↓100`,
    });
    const modelNode = headerBtn.querySelector("[data-step-model]") as HTMLElement;
    const metricsNode = headerBtn.querySelector("[data-step-metrics]") as HTMLElement;
    expect(modelNode).not.toBeNull();
    expect(modelNode).toHaveTextContent(longModel);
    expect(modelNode).toHaveAttribute("title", longModel);
    expect(modelNode).toHaveClass("min-w-0", "truncate", "text-meta", "text-fg-secondary");
    expect(metricsNode).not.toBeNull();
    expect(metricsNode).toHaveTextContent("首字 420ms · 100.0 tok/s · ↑1,240 ↓100");
    expect(metricsNode).toHaveClass("shrink-0", "text-meta", "text-fg-secondary", "tabular-nums");

    // 展开推理详情区：完整呈现模型名、首字/模型/整步耗时、输出速率及上下行/缓存读写/推理 Token。
    await userEvent.click(screen.getByRole("button", { name: /推理 先分析指标/ }));
    const detail = screen.getByRole("region", { name: "推理与 Token 详情" });
    expect(detail).toHaveTextContent(`模型 ${longModel}`);
    expect(detail).toHaveTextContent("耗时 首字 420ms · 模型 1.4s · 整步 1.9s · 100.0 tok/s");
    expect(detail).toHaveTextContent("Token ↑1,240 ↓100 · 缓存读 800 · 缓存写 120 · 推理 45");
  });

  it("T-038 ModelRow 展开模型步详情完整呈现停止原因与 UsageDetail，空白 model 回退未知且步头不渲染空模型元素", async () => {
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

    render(
      <StepTimeline
        status="completed"
        steps={[modelStep, blankModelStep]}
        summary="已完成 2 步 · 1.9s · ↑1,240 ↓100"
      />,
    );
    await userEvent.click(screen.getByRole("button", { name: /已完成 2 步 · 1\.9s · ↑1,240 ↓100/ }));

    // 第 1 步（有模型）：点开步头再点开“模型响应”，断言“模型步详情”内模型行不重复，且呈现停止原因与 UsageDetail 全量字段。
    const step1Header = screen.getByRole("button", {
      name: "第 1 步 claude-sonnet-4-5-20250929 首字 360ms · 100.0 tok/s · ↑1,240 ↓100",
    });
    const step1Item = step1Header.closest("[data-timeline-step]") as HTMLElement;
    await userEvent.click(step1Header);
    await userEvent.click(within(step1Item).getByRole("button", { name: /^模型响应 claude-sonnet-4-5-20250929/ }));
    const modelDetail1 = within(step1Item).getByRole("region", { name: "模型步详情" });
    expect(within(modelDetail1).getAllByText(/^模型 /)).toHaveLength(1);
    expect(modelDetail1).toHaveTextContent("模型 claude-sonnet-4-5-20250929");
    expect(modelDetail1).toHaveTextContent("停止原因 end_turn");
    expect(modelDetail1).toHaveTextContent("耗时 首字 360ms · 模型 1.4s · 整步 1.4s · 100.0 tok/s");
    expect(modelDetail1).toHaveTextContent("Token ↑1,240 ↓100 · 缓存读 600 · 缓存写 80 · 推理 20");

    // 第 2 步（纯空白 model）：步头不渲染 [data-step-model] 且按钮无障碍名称无多余空白；模型步详情回退“模型 未知”。
    const step2Header = screen.getByRole("button", { name: "第 2 步 500ms" });
    expect(step2Header.querySelector("[data-step-model]")).toBeNull();
    const step2Item = step2Header.closest("[data-timeline-step]") as HTMLElement;
    await userEvent.click(step2Header);
    await userEvent.click(within(step2Item).getByRole("button", { name: /^模型响应/ }));
    const modelDetail2 = within(step2Item).getByRole("region", { name: "模型步详情" });
    expect(within(modelDetail2).getAllByText(/^模型 /)).toHaveLength(1);
    expect(modelDetail2).toHaveTextContent("模型 未知");
    expect(modelDetail2).toHaveTextContent("停止原因 other custom_stop");
    expect(modelDetail2).toHaveTextContent("耗时 整步 500ms");
  });
});
