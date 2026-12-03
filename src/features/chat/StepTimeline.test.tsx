import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import type { TraceStepDto } from "@/types/chat";

import { StepTimeline } from "./StepTimeline";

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
    expect(readRow.querySelector(".lucide-file-text")).toHaveClass("text-fg-secondary");
    expect(rows[1]?.querySelector(".text-danger")).toBeNull();

    const cmdRow = within(rows[2] as HTMLElement).getByRole("button");
    expect(cmdRow).toHaveTextContent("run_cmd env");
    expect(cmdRow.querySelector(".lucide-terminal")).toHaveClass("text-danger");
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

    const detail = screen.getByRole("region", { name: "run_cmd 的入参与出参" });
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
    expect(screen.queryByRole("region", { name: "read_file 的入参与出参" })).not.toBeInTheDocument();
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
    expect(within(toolRow).getByRole("button").querySelector(".lucide-terminal")).toHaveClass("text-danger");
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
    expect(button.querySelector(".lucide-terminal")).toHaveClass("text-fg-secondary");
    await userEvent.click(button);
    const detail = screen.getByRole("region", { name: "run_cmd 的入参与出参" });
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
    expect(toolRow.querySelector(".lucide-search")).toHaveClass("text-fg-secondary");
    await userEvent.click(toolRow);
    const detail = screen.getByRole("region", { name: "grep 的入参与出参" });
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
    expect(toolRow.querySelector(".lucide-search")).not.toBeNull();
    await userEvent.click(toolRow);
    expect(screen.getByRole("region", { name: "grep 的入参与出参" })).toHaveTextContent("执行中");
  });
});
