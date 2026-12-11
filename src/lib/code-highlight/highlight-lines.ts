// lowlight HAST 逐行纯文本与语法分词拆分器（T-096）：
// 妥善处理跨行注释/字符串 span 闭合，严格执行 >64 KiB / >1500 行 / 单行 >2000 字符性能熔断。
import type { Element as HastElement, ElementContent, Root } from "hast";

import { resolveHighlightLanguage, syntaxLowlight } from "./languages";

export const MAX_HIGHLIGHT_BYTES = 64 * 1024;
export const MAX_HIGHLIGHT_LINES = 1500;
export const MAX_HIGHLIGHT_LINE_LENGTH = 2000;

export interface HighlightToken {
  text: string;
  classes?: readonly string[];
}

export interface TextSpanFlag {
  text: string;
  changed: boolean;
}

export interface MergedDiffToken {
  text: string;
  classes?: readonly string[];
  changed: boolean;
}

const utf8Encoder = new TextEncoder();

function splitPlainLines(code: string): string[] {
  return code.split(/\r?\n/);
}

function isWithinHighlightBudget(code: string, lines: readonly string[]): boolean {
  if (lines.length > MAX_HIGHLIGHT_LINES) return false;
  if (code.length > MAX_HIGHLIGHT_BYTES) return false;
  for (const line of lines) {
    if (line.length > MAX_HIGHLIGHT_LINE_LENGTH) return false;
  }
  return utf8Encoder.encode(code).byteLength <= MAX_HIGHLIGHT_BYTES;
}

function sameClasses(a: readonly string[] | undefined, b: readonly string[] | undefined): boolean {
  if (a === b) return true;
  if (!a || !b || a.length !== b.length) return false;
  return a.every((item, idx) => item === b[idx]);
}

function pushTokenToLine(lines: HighlightToken[][], text: string, classes: readonly string[]): void {
  if (text.length === 0) return;
  const currentLine = lines[lines.length - 1];
  if (!currentLine) return;

  const classList = classes.length > 0 ? classes : undefined;
  const prev = currentLine[currentLine.length - 1];
  if (prev && sameClasses(prev.classes, classList)) {
    prev.text += text;
    return;
  }
  currentLine.push(classList ? { text, classes: classList } : { text });
}

function extractElementClasses(node: HastElement): string[] {
  const raw: unknown = node.properties.className;
  if (Array.isArray(raw)) {
    return raw.filter((item): item is string => typeof item === "string" && item.length > 0);
  }
  if (typeof raw === "string" && raw.length > 0) {
    return raw.split(/\s+/).filter(Boolean);
  }
  return [];
}

function appendTextWithNewlines(
  lines: HighlightToken[][],
  value: string,
  classes: readonly string[],
): void {
  let cursor = 0;
  for (let i = 0; i <= value.length; i += 1) {
    if (i === value.length || value[i] === "\n") {
      if (i > cursor) {
        pushTokenToLine(lines, value.slice(cursor, i), classes);
      }
      if (i < value.length) {
        lines.push([]);
      }
      cursor = i + 1;
    }
  }
}

function collectHastLines(
  children: readonly ElementContent[],
  lines: HighlightToken[][],
  classStack: readonly string[],
): void {
  for (const child of children) {
    if (child.type === "text") {
      appendTextWithNewlines(lines, child.value, classStack);
    } else if (child.type === "element") {
      const ownClasses = extractElementClasses(child);
      const nextStack = ownClasses.length > 0 ? [...classStack, ...ownClasses] : classStack;
      collectHastLines(child.children, lines, nextStack);
    }
  }
}

/**
 * 将源代码一次性高亮并切分为严格逐行闭合的 HighlightToken 数组。
 * 超过体积/行数/单行长度熔断阈值，或语言未识别时返回无类名纯文本行。
 */
export function highlightCodeToLineRuns(
  code: string,
  languageHint?: string | null,
): HighlightToken[][] {
  const rawLines = splitPlainLines(code);
  const lang = resolveHighlightLanguage(languageHint);
  if (!lang || !isWithinHighlightBudget(code, rawLines)) {
    return rawLines.map((line) => (line.length > 0 ? [{ text: line }] : []));
  }

  const normalized = rawLines.join("\n");
  const tree: Root = syntaxLowlight.highlight(lang, normalized);
  const lines: HighlightToken[][] = [[]];
  collectHastLines(tree.children as readonly ElementContent[], lines, []);
  return lines;
}

/**
 * 将单行的语法分词区间与 Diff 行内字符级差异区间按边界交集切分，保证两种高亮可同时叠加。
 */
export function mergeLineTokensWithDiff(
  lineText: string,
  tokens: readonly HighlightToken[],
  diffSegments?: readonly TextSpanFlag[],
): MergedDiffToken[] {
  if (!diffSegments || diffSegments.length === 0) {
    if (tokens.length === 0) return lineText.length > 0 ? [{ text: lineText, changed: false }] : [];
    return tokens.map((tok) =>
      tok.classes ? { text: tok.text, classes: tok.classes, changed: false } : { text: tok.text, changed: false },
    );
  }
  if (lineText.length === 0) return [];

  const tokenRanges: { start: number; end: number; classes?: readonly string[] }[] = [];
  let tokPos = 0;
  for (const tok of tokens) {
    const start = tokPos;
    const end = start + tok.text.length;
    if (end > start) {
      tokenRanges.push(tok.classes ? { start, end, classes: tok.classes } : { start, end });
    }
    tokPos = end;
  }

  const diffRanges: { start: number; end: number; changed: boolean }[] = [];
  let diffPos = 0;
  for (const seg of diffSegments) {
    const start = diffPos;
    const end = start + seg.text.length;
    if (end > start) {
      diffRanges.push({ start, end, changed: seg.changed });
    }
    diffPos = end;
  }

  const cutSet = new Set<number>([0, lineText.length]);
  for (const r of tokenRanges) {
    cutSet.add(Math.min(r.start, lineText.length));
    cutSet.add(Math.min(r.end, lineText.length));
  }
  for (const r of diffRanges) {
    cutSet.add(Math.min(r.start, lineText.length));
    cutSet.add(Math.min(r.end, lineText.length));
  }
  const cuts = [...cutSet].sort((a, b) => a - b);

  const out: MergedDiffToken[] = [];
  let tokIdx = 0;
  let diffIdx = 0;
  for (let i = 0; i < cuts.length - 1; i += 1) {
    const start = cuts[i] ?? 0;
    const end = cuts[i + 1] ?? 0;
    if (end <= start) continue;

    while (tokIdx < tokenRanges.length && (tokenRanges[tokIdx]?.end ?? 0) <= start) tokIdx += 1;
    while (diffIdx < diffRanges.length && (diffRanges[diffIdx]?.end ?? 0) <= start) diffIdx += 1;

    const tok = tokenRanges[tokIdx];
    const classes = tok && tok.start <= start && tok.end >= end ? tok.classes : undefined;
    const diff = diffRanges[diffIdx];
    const changed = Boolean(diff && diff.start <= start && diff.end >= end && diff.changed);
    const slice = lineText.slice(start, end);

    const prev = out[out.length - 1];
    if (prev && prev.changed === changed && sameClasses(prev.classes, classes)) {
      prev.text += slice;
    } else {
      out.push(classes ? { text: slice, classes, changed } : { text: slice, changed });
    }
  }
  return out;
}
