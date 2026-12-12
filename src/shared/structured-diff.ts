// 后端 write/edit 工具写入 ToolOutput.displayText 的结构化 JSON diff 协议解析（与 crates/tool-fs 对齐）。

import type { DiffLine } from "@/lib/line-diff";

export interface StructuredDiffHunk {
  oldStart: number;
  newStart: number;
  lines: DiffLine[];
}

function isDiffLine(value: unknown): value is DiffLine {
  if (typeof value !== "object" || value === null) return false;
  const item = value as Record<string, unknown>;
  return (
    (item.kind === "same" || item.kind === "del" || item.kind === "add") &&
    typeof item.text === "string"
  );
}

/** 解析后端 write/edit 写入 ToolOutput.displayText 的结构化 JSON diff；格式不符返回 null。 */
export function parseStructuredDiffPayload(raw: string): StructuredDiffHunk[] | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
    const hunksRaw = (parsed as Record<string, unknown>).hunks;
    if (!Array.isArray(hunksRaw)) return null;
    const hunks: StructuredDiffHunk[] = [];
    for (const entry of hunksRaw) {
      if (typeof entry !== "object" || entry === null || Array.isArray(entry)) return null;
      const obj = entry as Record<string, unknown>;
      if (
        typeof obj.oldStart !== "number" ||
        typeof obj.newStart !== "number" ||
        !Array.isArray(obj.lines) ||
        !obj.lines.every(isDiffLine)
      ) {
        return null;
      }
      hunks.push({
        oldStart: obj.oldStart,
        newStart: obj.newStart,
        lines: obj.lines,
      });
    }
    return hunks;
  } catch {
    return null;
  }
}
