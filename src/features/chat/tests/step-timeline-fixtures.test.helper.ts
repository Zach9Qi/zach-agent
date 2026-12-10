import { screen } from "@testing-library/react";

import type { TraceStepDto } from "@/types/ipc-chat";

export const MULTI_TOOL_STEP: TraceStepDto = {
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

export function timelineList(): HTMLElement {
  return screen.getByRole("list", { name: "执行步骤", hidden: true });
}

export function timelineRows(container: HTMLElement = timelineList()): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>("[data-timeline-row]"));
}

export function timelineSteps(container: HTMLElement = timelineList()): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>("[data-timeline-step]"));
}
