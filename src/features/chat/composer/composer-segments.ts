// 输入舱结构化分段、原子图片引用胶囊与 `#` 待发选图查询纯函数（T-144）。
// 零 React / DOM 依赖，归属底层纯单测层（docs/quality/testing-strategy.md）。

import type { PendingImageAttachment } from "@/types/ui-chat";

export type ComposerSegment =
  | { readonly kind: "text"; readonly text: string }
  | { readonly kind: "image_ref"; readonly attachmentId: string };

export interface ImageRefQueryMatch {
  readonly query: string;
  readonly replaceStart: number;
  readonly replaceEnd: number;
}

export interface PendingImageCandidate {
  readonly attachment: PendingImageAttachment;
  readonly index: number;
  readonly label: string;
}

export function normalizeComposerSegments(
  segments: readonly ComposerSegment[],
): ComposerSegment[] {
  const result: ComposerSegment[] = [];
  for (const segment of segments) {
    if (segment.kind === "text") {
      if (segment.text === "") continue;
      const last = result.at(-1);
      if (last?.kind === "text") {
        result[result.length - 1] = { kind: "text", text: last.text + segment.text };
      } else {
        result.push({ kind: "text", text: segment.text });
      }
    } else {
      result.push({ kind: "image_ref", attachmentId: segment.attachmentId });
    }
  }
  return result;
}

export function hasImageRefSegments(
  segments: readonly ComposerSegment[] | undefined,
): boolean {
  return Boolean(segments?.some((segment) => segment.kind === "image_ref"));
}

export function areComposerSegmentsEqual(
  a: readonly ComposerSegment[] | undefined,
  b: readonly ComposerSegment[] | undefined,
): boolean {
  const left = a ?? [];
  const right = b ?? [];
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    const l = left[i];
    const r = right[i];
    if (!l || !r || l.kind !== r.kind) return false;
    if (l.kind === "text" && r.kind === "text" && l.text !== r.text) return false;
    if (
      l.kind === "image_ref" &&
      r.kind === "image_ref" &&
      l.attachmentId !== r.attachmentId
    ) {
      return false;
    }
  }
  return true;
}

export function segmentsFromTextOrSegments(
  text: string,
  segments?: readonly ComposerSegment[],
): ComposerSegment[] {
  if (segments !== undefined) {
    return normalizeComposerSegments(segments);
  }
  return text === "" ? [] : [{ kind: "text", text }];
}

export function segmentsLength(segments: readonly ComposerSegment[]): number {
  let total = 0;
  for (const segment of segments) {
    total += segment.kind === "text" ? segment.text.length : 1;
  }
  return total;
}

export function serializeComposerSegments(
  segments: readonly ComposerSegment[],
  attachments: readonly PendingImageAttachment[] = [],
): string {
  const indexById = new Map<string, number>();
  for (let i = 0; i < attachments.length; i += 1) {
    const item = attachments[i];
    if (item) indexById.set(item.id, i + 1);
  }
  let output = "";
  for (const segment of segments) {
    if (segment.kind === "text") {
      output += segment.text;
    } else {
      const index = indexById.get(segment.attachmentId);
      if (index !== undefined) {
        output += `图 ${index}`;
      }
    }
  }
  return output;
}

export function sliceComposerSegments(
  segments: readonly ComposerSegment[],
  start: number,
  end: number,
): ComposerSegment[] {
  const total = segmentsLength(segments);
  const clampedStart = Math.max(0, Math.min(start, total));
  const clampedEnd = Math.max(clampedStart, Math.min(end, total));
  if (clampedStart === clampedEnd) return [];

  const result: ComposerSegment[] = [];
  let offset = 0;
  for (const segment of segments) {
    const len = segment.kind === "text" ? segment.text.length : 1;
    const segStart = offset;
    const segEnd = offset + len;
    offset = segEnd;

    if (segEnd <= clampedStart) continue;
    if (segStart >= clampedEnd) break;

    if (segment.kind === "image_ref") {
      result.push(segment);
    } else {
      const localStart = Math.max(0, clampedStart - segStart);
      const localEnd = Math.min(segment.text.length, clampedEnd - segStart);
      const piece = segment.text.slice(localStart, localEnd);
      if (piece !== "") {
        result.push({ kind: "text", text: piece });
      }
    }
  }
  return normalizeComposerSegments(result);
}

export function replaceComposerRange(
  segments: readonly ComposerSegment[],
  start: number,
  end: number,
  replacement: readonly ComposerSegment[],
): { readonly segments: ComposerSegment[]; readonly cursor: number } {
  const total = segmentsLength(segments);
  const clampedStart = Math.max(0, Math.min(start, total));
  const clampedEnd = Math.max(clampedStart, Math.min(end, total));
  const before = sliceComposerSegments(segments, 0, clampedStart);
  const after = sliceComposerSegments(segments, clampedEnd, total);
  const normalizedReplacement = normalizeComposerSegments(replacement);
  const next = normalizeComposerSegments([...before, ...normalizedReplacement, ...after]);
  return {
    segments: next,
    cursor: segmentsLength(before) + segmentsLength(normalizedReplacement),
  };
}

export function insertImageRefSegment(
  segments: readonly ComposerSegment[],
  start: number,
  end: number,
  attachmentId: string,
): { readonly segments: ComposerSegment[]; readonly cursor: number } {
  const total = segmentsLength(segments);
  const clampedStart = Math.max(0, Math.min(start, total));
  const clampedEnd = Math.max(clampedStart, Math.min(end, total));
  const after = sliceComposerSegments(segments, clampedEnd, total);
  const firstAfter = after[0];
  const needsTrailingSpace = !(firstAfter?.kind === "text" && /^\s/.test(firstAfter.text));
  const replacement: ComposerSegment[] = needsTrailingSpace
    ? [
        { kind: "image_ref", attachmentId },
        { kind: "text", text: " " },
      ]
    : [{ kind: "image_ref", attachmentId }];
  return replaceComposerRange(segments, clampedStart, clampedEnd, replacement);
}

export function segmentAtOffset(
  segments: readonly ComposerSegment[],
  offset: number,
):
  | { readonly kind: "image_ref"; readonly attachmentId: string }
  | { readonly kind: "text"; readonly char: string }
  | null {
  if (offset < 0) return null;
  let pos = 0;
  for (const segment of segments) {
    if (segment.kind === "image_ref") {
      if (offset === pos) {
        return { kind: "image_ref", attachmentId: segment.attachmentId };
      }
      pos += 1;
    } else {
      const end = pos + segment.text.length;
      if (offset < end) {
        return { kind: "text", char: segment.text[offset - pos] ?? "" };
      }
      pos = end;
    }
  }
  return null;
}

/**
 * 同步清理已被移除附件对应的胶囊：
 * 若被删胶囊原本紧跟单空格（插入胶囊时的自动尾随空格）且位于段首或紧邻前导空白，
 * 一并剥掉该多余空格，避免删图后残留空空格或双空格。
 */
export function removeAttachmentRefsFromSegments(
  segments: readonly ComposerSegment[],
  remainingAttachments: readonly PendingImageAttachment[],
): ComposerSegment[] {
  const validIds = new Set(remainingAttachments.map((item) => item.id));
  const kept: ComposerSegment[] = [];
  let stripNextLeadingSpace = false;

  for (const segment of segments) {
    if (segment.kind === "image_ref") {
      if (validIds.has(segment.attachmentId)) {
        stripNextLeadingSpace = false;
        kept.push(segment);
      } else {
        const prev = kept.at(-1);
        const precededByBoundaryOrSpace =
          prev === undefined || (prev.kind === "text" && /\s$/.test(prev.text));
        if (precededByBoundaryOrSpace) {
          stripNextLeadingSpace = true;
        }
      }
      continue;
    }

    let text = segment.text;
    if (stripNextLeadingSpace && text.startsWith(" ")) {
      text = text.slice(1);
    }
    stripNextLeadingSpace = false;
    if (text !== "") {
      kept.push({ kind: "text", text });
    }
  }

  return normalizeComposerSegments(kept);
}

/**
 * 仅在折叠光标位于文本段内且 `#` 前方为起点、空白、中文/标点或图片胶囊时触发选图查询；
 * 跳过英文/数字标识符内 `#`（如 `C#`、`foo#1`）以及跨空白/换行的历史 `#`。
 */
export function extractImageRefQuery(
  segments: readonly ComposerSegment[],
  selectionStart: number,
  selectionEnd: number,
): ImageRefQueryMatch | null {
  if (selectionStart !== selectionEnd || selectionStart < 0) return null;
  const cursor = selectionStart;
  let offset = 0;

  for (const segment of segments) {
    const len = segment.kind === "text" ? segment.text.length : 1;
    const segStart = offset;
    const segEnd = offset + len;
    offset = segEnd;

    if (segment.kind !== "text") {
      if (cursor === segEnd) {
        // 光标刚好落在胶囊之后，若下一个段为空或非文本则无 `#` 触发。
        continue;
      }
      if (cursor < segEnd) return null;
      continue;
    }

    if (cursor < segStart || cursor > segEnd) continue;
    const prefix = segment.text.slice(0, cursor - segStart);
    for (let i = prefix.length - 1; i >= 0; i -= 1) {
      const ch = prefix[i] ?? "";
      if (/\s/.test(ch)) return null;
      if (ch === "#") {
        const prevChar = i > 0 ? prefix[i - 1] : undefined;
        if (prevChar !== undefined && /[A-Za-z0-9_#]/.test(prevChar)) {
          return null;
        }
        const query = prefix.slice(i + 1);
        if (query.includes("#")) return null;
        return {
          query,
          replaceStart: segStart + i,
          replaceEnd: cursor,
        };
      }
    }
    return null;
  }

  return null;
}

/**
 * 按当前输入舱待发图片序号过滤候选列表：
 * - 空串、`图`、`img`、`image` 返回全部待发图；
 * - 数字或 `图1`/`img2` 按序号过滤（精确序号优先）；
 * - 含其他非序号字符（如 `#todo`）返回空数组，避免误拦普通标签文本。
 */
export function filterPendingImageCandidates(
  attachments: readonly PendingImageAttachment[],
  query: string,
): PendingImageCandidate[] {
  const candidates: PendingImageCandidate[] = attachments.map((attachment, idx) => ({
    attachment,
    index: idx + 1,
    label: `图 ${idx + 1}`,
  }));
  const trimmed = query.trim().toLowerCase();
  if (trimmed === "") return candidates;

  const stripped = trimmed.replace(/^(?:图|image|img)\s*/, "");
  if (stripped === "") return candidates;
  if (!/^\d+$/.test(stripped)) return [];

  const exact: PendingImageCandidate[] = [];
  const partial: PendingImageCandidate[] = [];
  for (const candidate of candidates) {
    const indexStr = String(candidate.index);
    if (indexStr === stripped) {
      exact.push(candidate);
    } else if (indexStr.includes(stripped)) {
      partial.push(candidate);
    }
  }
  return [...exact, ...partial];
}

export function resolveImageMenuNavigation(
  key: string,
  count: number,
  highlightedIndex: number,
): { readonly handled: false } | { readonly handled: true; readonly targetIndex: number } {
  if (count <= 0) return { handled: false };
  switch (key) {
    case "ArrowDown":
      return { handled: true, targetIndex: highlightedIndex < 0 ? 0 : (highlightedIndex + 1) % count };
    case "ArrowUp":
      return {
        handled: true,
        targetIndex: highlightedIndex < 0 ? count - 1 : (highlightedIndex - 1 + count) % count,
      };
    case "Home":
      return { handled: true, targetIndex: 0 };
    case "End":
      return { handled: true, targetIndex: count - 1 };
    default:
      return { handled: false };
  }
}
