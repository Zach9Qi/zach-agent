import { screen } from "@testing-library/react";

import type { TimelineStep } from "@/types/ui-chat";

export const MULTI_TOOL_STEP: TimelineStep = {
  id: "r1:step:0",
  stepIndex: 0,
  durationMs: 1500,
  usage: { inputTokens: 100, outputTokens: 20 },
  stopReason: { kind: "tool_use" },
  thinkingText: "先检查目录，再读取文件。",
  toolCalls: [
    {
      toolUseId: "tu-ok",
      toolName: "find",
      arguments: { path: "." },
      output: { content: [{ type: "text", text: "src/\nREADME.md" }], isError: false },
      durationMs: 12,
      status: "completed",
    },
    {
      toolUseId: "tu-err",
      toolName: "read",
      arguments: { path: "/etc/shadow", token: "[REDACTED]" },
      output: { content: [{ type: "text", text: "permission denied: [REDACTED]" }], isError: true },
      durationMs: 4,
      status: "error",
    },
  ],
  status: "completed",
};

export function timelineList(): HTMLElement {
  return screen.getByRole("list", { name: "执行步骤", hidden: true });
}
