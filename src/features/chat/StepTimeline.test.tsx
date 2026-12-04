import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import type { ChatStreamEvent, TimelineStep, TraceStepDto } from "@/types/chat";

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

describe("StepTimeline", () => {
  it("完成态胶囊：h-8 悬停填充、中性灰 ListChecks、tabular-nums 摘要与旋转 ChevronRight，默认收折", async () => {
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步 · 1.5s · 120 tokens" />);

    const capsule = screen.getByRole("button", { name: /已完成 1 步/ });
    expect(capsule).toHaveClass("h-8", "hover:bg-fill-hover", "rounded-sm", "text-fg-secondary");
    expect(capsule).toHaveAttribute("aria-expanded", "false");
    expect(capsule.className).not.toMatch(/success|green|shadow|border/);
    expect(screen.getByText("已完成 1 步 · 1.5s · 120 tokens")).toHaveClass("tabular-nums");
    expect(capsule.querySelector(".lucide-list-checks")).not.toBeNull();
    expect(capsule.querySelector(".animate-breathe")).toBeNull();
    expect(screen.queryByRole("status")).not.toBeInTheDocument();

    const chevron = capsule.querySelector(".lucide-chevron-right");
    expect(chevron).not.toHaveClass("rotate-90");
    await userEvent.click(capsule);
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    expect(chevron).toHaveClass("rotate-90");
  });

  it("运行态胶囊：6px 呼吸点与 role=status 的实时动作，不出现 ListChecks", () => {
    render(
      <StepTimeline
        running
        steps={[{ id: "r:step:0", stepIndex: 0, toolCalls: [], status: "running" }]}
        summary="正在执行 read_file README.md"
      />,
    );

    expect(screen.getByRole("status")).toHaveTextContent("正在执行 read_file README.md");
    const capsule = screen.getByRole("button", { name: /正在执行/ });
    expect(capsule.querySelector(".animate-breathe")).toHaveClass("size-1.5", "rounded-full", "bg-fg-secondary");
    expect(capsule.querySelector(".lucide-list-checks")).toBeNull();
  });

  it("单步多工具：1px 导轨无套框，推理行与每个工具各占一行，仅错误行切 text-danger", async () => {
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步" />);
    await userEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));

    const list = timelineList();
    expect(list).toHaveClass("border-l", "border-hairline");
    expect(list.className).not.toMatch(/shadow|rounded|bg-/);

    const rows = within(list).getAllByRole("listitem");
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

    const rows = within(timelineList()).getAllByRole("listitem");
    expect(rows).toHaveLength(1);
    const row = within(rows[0] as HTMLElement).getByRole("button");
    expect(row).toHaveTextContent("推理 内容已加密");
    expect(row).toHaveTextContent("900ms");

    await userEvent.click(row);
    const detail = screen.getByRole("region", { name: "推理与 Token 详情" });
    expect(detail).toHaveTextContent("部分推理内容已由模型加密，无法查看");
    expect(detail).toHaveTextContent("Token 输入 5 · 输出 7 · 推理 3");
    expect(document.body.innerHTML).not.toMatch(/opaque|payload|signature/);
  });

  it("纯文本步渲染 1 行模型步；失败步无错误工具时补异常行，取消步补中止行", async () => {
    render(
      <StepTimeline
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
    await userEvent.click(screen.getByRole("button", { name: /未完成 3 步/ }));

    const rows = within(timelineList()).getAllByRole("listitem");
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

  it("已取消步骤中的 error 工具是真实报错：图标与出参首行为 danger，另补中性中止行", async () => {
    render(
      <StepTimeline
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
    await userEvent.click(screen.getByRole("button", { name: /已停止 1 步/ }));

    const rows = within(timelineList()).getAllByRole("listitem");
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
    await userEvent.click(screen.getByRole("button", { name: /已停止 1 步/ }));

    const rows = within(timelineList()).getAllByRole("listitem");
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
    await userEvent.click(screen.getByRole("button", { name: /已停止 1 步/ }));
    const toolRow = screen.getByRole("button", { name: /^grep unwrap/ });
    expect(toolRow.querySelector(".lucide-wrench")).toHaveClass("text-fg-secondary");
    await userEvent.click(toolRow);
    const detail = screen.getByRole("region", { name: "grep unwrap 的详情" });
    expect(detail).toHaveTextContent("已中止");
    expect(detail).not.toHaveTextContent("无输出");
  });

  it("运行中的工具行显示呼吸点而非耗时，出参显示执行中", async () => {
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
    await userEvent.click(screen.getByRole("button", { name: /正在执行 grep unwrap/ }));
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

    const rows = within(timelineList()).getAllByRole("listitem");
    const failed = rows[0] as HTMLElement;
    // 说明行是 li 的直接子段落；折叠的展开区仍在 DOM 中，其中的状态行也叫“退出码 1”。
    expect(within(failed).getByText("退出码 1", { selector: "li > p" })).toHaveClass("text-meta", "text-danger");
    expect(within(failed).getByRole("button").querySelector(".lucide-terminal")).toHaveClass("text-danger");
    const blocked = rows[1] as HTMLElement;
    expect(within(blocked).getByText("命令命中内置高危拦截基线", { selector: "li > p" })).toHaveClass("text-danger");
  });

  it("cancelled 的内置工具仍中性显示“已中止”", async () => {
    render(
      <StepTimeline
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
    await userEvent.click(screen.getByRole("button", { name: /已停止 1 步/ }));

    const toolRow = within(timelineList()).getAllByRole("listitem")[0] as HTMLElement;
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

  it("运行中 terminal_exec 在展开时间轴后自动展开显示实时输出与截断提示，结束后保持展开并切换最终输出", async () => {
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
      <StepTimeline running steps={runningSteps} summary="正在运行 cargo test" />,
    );

    // 胶囊默认收敛，不因输出到达而自动展开。
    const capsule = screen.getByRole("button", { name: /正在运行 cargo test/ });
    expect(capsule).toHaveAttribute("aria-expanded", "false");

    // 展开时间轴后，运行中的 terminal_exec 行自动展开显示实时文本与截断提示。
    await userEvent.click(capsule);
    const execRow = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(execRow).toHaveAttribute("aria-expanded", "true");
    const detail = screen.getByRole("region", { name: "运行 cargo test 的详情" });
    expect(detail).toHaveTextContent("$ cargo test");
    const notice = within(detail).getByText("仅显示最近 64 KiB 输出");
    expect(notice).toHaveClass("text-fg-secondary");
    expect(detail.querySelector("[data-live-output]")).toHaveTextContent("line 1");
    expect(detail.querySelector("[data-live-output]")).toHaveTextContent("line 2");

    // tool_call_finished 到达：行保持展开（不自动收起），输出区切换为 T-032 最终视图。
    const finishedSteps = applyStepEvent(runningSteps, "r-live", {
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-term",
      toolName: "terminal_exec",
      output: { content: [{ type: "text", text: "exit_code: 0\nstdout:\nall passed\n" }], isError: false },
      durationMs: 420,
    });
    rerender(<StepTimeline steps={finishedSteps} summary="已完成 1 步" />);

    expect(execRow).toHaveAttribute("aria-expanded", "true");
    expect(detail.querySelector("[data-live-output]")).toBeNull();
    expect(within(detail).queryByText("仅显示最近 64 KiB 输出")).not.toBeInTheDocument();
    expect(detail).toHaveTextContent("退出码 0");
    expect(detail).toHaveTextContent("all passed");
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
    await userEvent.click(screen.getByRole("button", { name: /正在运行 npm test/ }));
    const execRow = screen.getByRole("button", { name: /^运行 npm test/ });
    expect(execRow).toHaveAttribute("aria-expanded", "true");

    await userEvent.click(execRow);
    expect(execRow).toHaveAttribute("aria-expanded", "false");

    rerender(<StepTimeline running steps={stepWith("first\nsecond\n")} summary="正在运行 npm test" />);
    expect(execRow).toHaveAttribute("aria-expanded", "false");
  });

  it("cancelled 终端调用保留已收到的实时输出且整行保持中性灰", async () => {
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

    render(<StepTimeline steps={cancelled} summary="已停止 1 步" />);
    await userEvent.click(screen.getByRole("button", { name: /已停止 1 步/ }));
    const toolItem = within(timelineList()).getAllByRole("listitem")[0] as HTMLElement;
    expect(within(toolItem).getByText("已中止", { selector: "li > p" })).toHaveClass("text-fg-secondary");
    expect(toolItem.querySelector(".text-danger")).toBeNull();

    await userEvent.click(within(toolItem).getByRole("button"));
    const detail = screen.getByRole("region", { name: "运行 cargo check 的详情" });
    expect(detail.querySelector("[data-live-output]")).toHaveTextContent("Checking agent-core");
  });
});
