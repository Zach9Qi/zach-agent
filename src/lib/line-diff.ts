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

export interface InlineDiffSegment {
  text: string;
  changed: boolean;
}

export interface SplitDiffCell {
  kind: DiffLineKind;
  lineNo: number;
  text: string;
  inlineSegments?: readonly InlineDiffSegment[];
}

export interface SplitDiffRow {
  left: SplitDiffCell | null;
  right: SplitDiffCell | null;
}

export interface UnifiedDiffRow {
  kind: DiffLineKind;
  oldLineNo: number | null;
  newLineNo: number | null;
  text: string;
  inlineSegments?: readonly InlineDiffSegment[];
}

const MAX_INLINE_LCS_TOKENS = 240;
const INLINE_TOKEN_RE = /[A-Za-z0-9_]+|./gsu;

function tokenizeInlineUnits(text: string): string[] {
  return text.match(INLINE_TOKEN_RE) ?? [];
}

function mergeAdjacentSegments(segments: InlineDiffSegment[]): InlineDiffSegment[] {
  const merged: InlineDiffSegment[] = [];
  for (const seg of segments) {
    if (seg.text.length === 0) continue;
    const prev = merged[merged.length - 1];
    if (prev && prev.changed === seg.changed) {
      prev.text += seg.text;
    } else {
      merged.push({ text: seg.text, changed: seg.changed });
    }
  }
  return merged;
}

/**
 * 计算一对删改行之间的语义粒度行内差异：按标识符与单字符分词（不拆碎变量名），
 * 先裁前后相同缀再对中段做受限 LCS。
 */
export function computeInlineCharDiff(
  oldText: string,
  newText: string,
): { oldSegments: InlineDiffSegment[]; newSegments: InlineDiffSegment[] } {
  if (oldText === newText) {
    return {
      oldSegments: oldText.length > 0 ? [{ text: oldText, changed: false }] : [],
      newSegments: newText.length > 0 ? [{ text: newText, changed: false }] : [],
    };
  }

  const a = tokenizeInlineUnits(oldText);
  const b = tokenizeInlineUnits(newText);
  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix + prefix < a.length &&
    suffix + prefix < b.length &&
    a[a.length - 1 - suffix] === b[b.length - 1 - suffix]
  ) {
    suffix += 1;
  }

  const prefixText = a.slice(0, prefix).join("");
  const suffixText = suffix > 0 ? a.slice(a.length - suffix).join("") : "";
  const aMid = a.slice(prefix, a.length - suffix);
  const bMid = b.slice(prefix, b.length - suffix);

  const oldSegs: InlineDiffSegment[] = [];
  const newSegs: InlineDiffSegment[] = [];
  if (prefixText) {
    oldSegs.push({ text: prefixText, changed: false });
    newSegs.push({ text: prefixText, changed: false });
  }

  if (aMid.length === 0 || bMid.length === 0 || aMid.length > MAX_INLINE_LCS_TOKENS || bMid.length > MAX_INLINE_LCS_TOKENS) {
    if (aMid.length > 0) oldSegs.push({ text: aMid.join(""), changed: true });
    if (bMid.length > 0) newSegs.push({ text: bMid.join(""), changed: true });
  } else {
    const width = bMid.length + 1;
    const lcs = new Uint16Array((aMid.length + 1) * width);
    for (let i = aMid.length - 1; i >= 0; i -= 1) {
      for (let j = bMid.length - 1; j >= 0; j -= 1) {
        lcs[i * width + j] =
          aMid[i] === bMid[j]
            ? (lcs[(i + 1) * width + j + 1] ?? 0) + 1
            : Math.max(lcs[(i + 1) * width + j] ?? 0, lcs[i * width + j + 1] ?? 0);
      }
    }
    let i = 0;
    let j = 0;
    while (i < aMid.length || j < bMid.length) {
      const chA = aMid[i];
      const chB = bMid[j];
      if (chA !== undefined && chB !== undefined && chA === chB) {
        oldSegs.push({ text: chA, changed: false });
        newSegs.push({ text: chB, changed: false });
        i += 1;
        j += 1;
      } else if (
        chA !== undefined &&
        (chB === undefined || (lcs[(i + 1) * width + j] ?? 0) >= (lcs[i * width + j + 1] ?? 0))
      ) {
        oldSegs.push({ text: chA, changed: true });
        i += 1;
      } else if (chB !== undefined) {
        newSegs.push({ text: chB, changed: true });
        j += 1;
      }
    }
  }

  if (suffixText) {
    oldSegs.push({ text: suffixText, changed: false });
    newSegs.push({ text: suffixText, changed: false });
  }

  return {
    oldSegments: mergeAdjacentSegments(oldSegs),
    newSegments: mergeAdjacentSegments(newSegs),
  };
}

/**
 * 将 Hunk 差异行配对为严格水平对齐的左右分栏 Split Diff 行模型（单侧缺行补 null 占位槽）。
 */
export function pairDiffLinesToSplitRows(
  lines: readonly DiffLine[],
  oldStart = 1,
  newStart = 1,
): SplitDiffRow[] {
  const rows: SplitDiffRow[] = [];
  let oldNo = oldStart;
  let newNo = newStart;
  let i = 0;

  while (i < lines.length) {
    const cur = lines[i];
    if (!cur) break;
    if (cur.kind === "same") {
      rows.push({
        left: { kind: "same", lineNo: oldNo, text: cur.text },
        right: { kind: "same", lineNo: newNo, text: cur.text },
      });
      oldNo += 1;
      newNo += 1;
      i += 1;
      continue;
    }

    const dels: string[] = [];
    while (i < lines.length && lines[i]?.kind === "del") {
      dels.push(lines[i]?.text ?? "");
      i += 1;
    }
    const adds: string[] = [];
    while (i < lines.length && lines[i]?.kind === "add") {
      adds.push(lines[i]?.text ?? "");
      i += 1;
    }

    const span = Math.max(dels.length, adds.length);
    for (let k = 0; k < span; k += 1) {
      const delText = dels[k];
      const addText = adds[k];
      const inlineDiff =
        delText !== undefined && addText !== undefined
          ? computeInlineCharDiff(delText, addText)
          : null;

      let left: SplitDiffCell | null = null;
      if (delText !== undefined) {
        left = inlineDiff
          ? { kind: "del", lineNo: oldNo, text: delText, inlineSegments: inlineDiff.oldSegments }
          : { kind: "del", lineNo: oldNo, text: delText };
        oldNo += 1;
      }

      let right: SplitDiffCell | null = null;
      if (addText !== undefined) {
        right = inlineDiff
          ? { kind: "add", lineNo: newNo, text: addText, inlineSegments: inlineDiff.newSegments }
          : { kind: "add", lineNo: newNo, text: addText };
        newNo += 1;
      }

      rows.push({ left, right });
    }
  }
  return rows;
}

/**
 * 为单栏 Unified Diff 附加真实旧/新双行号及成对删改的行内字符级高亮区间。
 */
export function annotateUnifiedDiffRows(
  lines: readonly DiffLine[],
  oldStart = 1,
  newStart = 1,
): UnifiedDiffRow[] {
  const rows: UnifiedDiffRow[] = [];
  let oldNo = oldStart;
  let newNo = newStart;
  let i = 0;

  while (i < lines.length) {
    const cur = lines[i];
    if (!cur) break;
    if (cur.kind === "same") {
      rows.push({ kind: "same", oldLineNo: oldNo, newLineNo: newNo, text: cur.text });
      oldNo += 1;
      newNo += 1;
      i += 1;
      continue;
    }

    const dels: string[] = [];
    while (i < lines.length && lines[i]?.kind === "del") {
      dels.push(lines[i]?.text ?? "");
      i += 1;
    }
    const adds: string[] = [];
    while (i < lines.length && lines[i]?.kind === "add") {
      adds.push(lines[i]?.text ?? "");
      i += 1;
    }

    const pairCount = Math.min(dels.length, adds.length);
    const pairDiffs = Array.from({ length: pairCount }, (_, idx) =>
      computeInlineCharDiff(dels[idx] ?? "", adds[idx] ?? ""),
    );

    for (let k = 0; k < dels.length; k += 1) {
      const delText = dels[k] ?? "";
      const segs = pairDiffs[k]?.oldSegments;
      rows.push(
        segs
          ? { kind: "del", oldLineNo: oldNo, newLineNo: null, text: delText, inlineSegments: segs }
          : { kind: "del", oldLineNo: oldNo, newLineNo: null, text: delText },
      );
      oldNo += 1;
    }

    for (let k = 0; k < adds.length; k += 1) {
      const addText = adds[k] ?? "";
      const segs = pairDiffs[k]?.newSegments;
      rows.push(
        segs
          ? { kind: "add", oldLineNo: null, newLineNo: newNo, text: addText, inlineSegments: segs }
          : { kind: "add", oldLineNo: null, newLineNo: newNo, text: addText },
      );
      newNo += 1;
    }
  }
  return rows;
}
