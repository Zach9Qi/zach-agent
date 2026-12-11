// 按行 LCS 差异，供审批预览与兼容回退展示“模型要求的替换”；真实行号结构化 Diff 由后端 displayText 提供。

/** 任一侧超过该行数时不计算差异（O(n·m) 表在时间轴里不划算），由展示层降级为原文/新文两段。 */
export const MAX_DIFF_LINES = 400;

export type DiffLineKind = "same" | "del" | "add";

export interface DiffLine {
  kind: DiffLineKind;
  text: string;
}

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

function splitLines(text: string): string[] {
  return text === "" ? [] : text.split(/\r?\n/);
}

/** 返回按顺序排列的差异行；同一位置的删除行排在新增行之前。超过 MAX_DIFF_LINES 时返回 null。 */
export function diffLines(before: string, after: string): DiffLine[] | null {
  const a = splitLines(before);
  const b = splitLines(after);
  if (a.length > MAX_DIFF_LINES || b.length > MAX_DIFF_LINES) return null;

  const width = b.length + 1;
  // lcs[i * width + j] 为 a[i..] 与 b[j..] 的最长公共子序列长度；400 行上限内 Uint16 足够。
  const lcs = new Uint16Array((a.length + 1) * width);
  for (let i = a.length - 1; i >= 0; i -= 1) {
    for (let j = b.length - 1; j >= 0; j -= 1) {
      lcs[i * width + j] =
        a[i] === b[j]
          ? (lcs[(i + 1) * width + j + 1] ?? 0) + 1
          : Math.max(lcs[(i + 1) * width + j] ?? 0, lcs[i * width + j + 1] ?? 0);
    }
  }

  const result: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    const left = a[i];
    const right = b[j];
    if (left !== undefined && right !== undefined && left === right) {
      result.push({ kind: "same", text: left });
      i += 1;
      j += 1;
    } else if (
      left !== undefined &&
      (right === undefined || (lcs[(i + 1) * width + j] ?? 0) >= (lcs[i * width + j + 1] ?? 0))
    ) {
      result.push({ kind: "del", text: left });
      i += 1;
    } else if (right !== undefined) {
      result.push({ kind: "add", text: right });
      j += 1;
    }
  }
  return result;
}
