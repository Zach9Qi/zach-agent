// 内置工具出参解析纯函数（read / grep / terminals），零 React/DOM 依赖（T-096）。
import type { ToolOutputDto } from "@/types/ipc-chat";

export type ParsedReadTextOutput =
  | { kind: "empty" }
  | { kind: "raw"; text: string }
  | {
      kind: "code";
      code: string;
      lineNumbers: number[];
      startLine: number;
      endLine: number;
      truncatedNotice?: string;
    };

export type ParsedReadImage =
  | {
      kind: "local_file";
      displayPath: string;
      mediaType: string;
      width: number;
      height: number;
      byteSize: number;
      summaryText?: string;
    }
  | {
      kind: "attachment";
      attachmentId: string;
      mediaType: string;
      width: number;
      height: number;
      byteSize: number;
      sourceLabel?: string;
      summaryText?: string;
    };

const READ_LINE_RE = /^\s*(\d+)\| (.*)$/;
const READ_TRUNCATED_RE = /\n(\[truncated: showing lines \d+-\d+ of \d+;[^\]]*\])$/;

const SAFE_IMAGE_MIME_TYPES = new Set([
  "image/png",
  "image/jpeg",
  "image/webp",
  "image/gif",
]);

/** 从 read / 工具出参提取轻量化光栅图引用元数据（绝不含 Base64，明确拒绝 SVG 等脚本载体）。 */
export function extractReadImage(output: ToolOutputDto | undefined): ParsedReadImage | null {
  if (!output || output.isError) return null;
  let extracted: ParsedReadImage | null = null;
  let summaryText: string | undefined;

  for (const block of output.content) {
    if (block.type === "text" && block.text.trim().length > 0 && !summaryText) {
      summaryText = block.text.trim();
    } else if (block.type === "image_ref") {
      const ref = block.imageRef;
      if (
        !SAFE_IMAGE_MIME_TYPES.has(ref.mediaType.toLowerCase()) ||
        ref.width <= 0 ||
        ref.height <= 0
      ) {
        continue;
      }
      if (ref.kind === "local_file" && ref.displayPath.length > 0) {
        extracted = {
          kind: "local_file",
          displayPath: ref.displayPath,
          mediaType: ref.mediaType,
          width: ref.width,
          height: ref.height,
          byteSize: ref.byteSize,
        };
      } else if (ref.kind === "attachment" && ref.attachmentId.length > 0) {
        extracted = {
          kind: "attachment",
          attachmentId: ref.attachmentId,
          mediaType: ref.mediaType,
          width: ref.width,
          height: ref.height,
          byteSize: ref.byteSize,
          ...(ref.sourceLabel ? { sourceLabel: ref.sourceLabel } : {}),
        };
      }
    }
  }
  if (!extracted) return null;
  return summaryText ? { ...extracted, summaryText } : extracted;
}

/** 解析 read 文本输出的行号前缀与可选截断尾部；格式不符时原样回退 raw。 */
export function parseReadTextOutput(raw: string): ParsedReadTextOutput {
  const trimmed = raw.trim();
  if (trimmed === "" || trimmed === "[empty file]") {
    return { kind: "empty" };
  }

  let body = raw.replace(/\r\n/g, "\n");
  let truncatedNotice: string | undefined;
  const truncMatch = READ_TRUNCATED_RE.exec(body);
  if (truncMatch?.[1]) {
    truncatedNotice = truncMatch[1];
    body = body.slice(0, truncMatch.index);
  }

  const rawLines = body.split("\n");
  const codeLines: string[] = [];
  const lineNumbers: number[] = [];
  for (const line of rawLines) {
    const m = READ_LINE_RE.exec(line);
    if (!m?.[1] || m[2] === undefined) {
      return { kind: "raw", text: raw };
    }
    const lineNo = Number.parseInt(m[1], 10);
    if (!Number.isSafeInteger(lineNo) || lineNo <= 0) {
      return { kind: "raw", text: raw };
    }
    lineNumbers.push(lineNo);
    codeLines.push(m[2]);
  }

  if (lineNumbers.length === 0) {
    return { kind: "empty" };
  }
  const startLine = lineNumbers[0] ?? 1;
  const endLine = lineNumbers[lineNumbers.length - 1] ?? startLine;
  const code = codeLines.join("\n");
  return truncatedNotice
    ? { kind: "code", code, lineNumbers, startLine, endLine, truncatedNotice }
    : { kind: "code", code, lineNumbers, startLine, endLine };
}

export interface GrepFileMatchEntry {
  lineNo: number;
  text: string;
  isContext: boolean;
}

export interface GrepFileGroup {
  filePath: string;
  entries: GrepFileMatchEntry[];
}

export type ParsedGrepOutput =
  | { kind: "empty" }
  | { kind: "content"; groups: GrepFileGroup[]; truncatedNotice?: string }
  | { kind: "count"; items: { filePath: string; count: number }[]; truncatedNotice?: string }
  | { kind: "files"; files: string[]; truncatedNotice?: string }
  | { kind: "raw"; text: string };

const GREP_TRUNCATED_RE = /\n?(\[truncated: showing \d+ (?:files|matches);[^\]]*\])$/;
const GREP_CONTENT_MATCH_RE = /^(.+?):(\d+):(.*)$/;
const GREP_COUNT_RE = /^(.+?):(\d+)$/;

function parseGrepContextLine(
  line: string,
  sortedKnownFiles: readonly string[],
): { filePath: string; lineNo: number; text: string } | null {
  for (const filePath of sortedKnownFiles) {
    const prefix = `${filePath}-`;
    if (!line.startsWith(prefix)) continue;
    const m = /^(\d+)-(.*)$/.exec(line.slice(prefix.length));
    if (m?.[1] && m[2] !== undefined) {
      return { filePath, lineNo: Number.parseInt(m[1], 10), text: m[2] };
    }
  }
  return null;
}

/** 解析 grep 三模式（files / count / content）输出为清晰结构，保留无匹配与截断提示。 */
export function parseGrepOutput(raw: string): ParsedGrepOutput {
  const normalized = raw.replace(/\r\n/g, "\n").trim();
  if (normalized === "" || normalized === "[no matches]") {
    return { kind: "empty" };
  }

  let body = normalized;
  let truncatedNotice: string | undefined;
  const truncMatch = GREP_TRUNCATED_RE.exec(body);
  if (truncMatch?.[1]) {
    truncatedNotice = truncMatch[1];
    body = body.slice(0, truncMatch.index).trimEnd();
  }
  if (!body) {
    return { kind: "empty" };
  }

  const lines = body.split("\n");
  const knownFiles = new Set<string>();
  let hasContentMatch = false;

  for (const line of lines) {
    const m = GREP_CONTENT_MATCH_RE.exec(line);
    if (m?.[1]) {
      knownFiles.add(m[1]);
      hasContentMatch = true;
    }
  }

  if (hasContentMatch) {
    // 按路径长度降序尝试已知命中文件前缀，防止文件名自身含 "-数字-"（如 T-096-...）截断误判。
    const sortedKnownFiles = [...knownFiles].sort((a, b) => b.length - a.length);
    const groupMap = new Map<string, GrepFileGroup>();
    for (const line of lines) {
      if (line === "--") continue;
      const match = GREP_CONTENT_MATCH_RE.exec(line);
      if (match?.[1] && match[2] && match[3] !== undefined) {
        const filePath = match[1];
        const lineNo = Number.parseInt(match[2], 10);
        let group = groupMap.get(filePath);
        if (!group) {
          group = { filePath, entries: [] };
          groupMap.set(filePath, group);
        }
        group.entries.push({ lineNo, text: match[3], isContext: false });
        continue;
      }
      const ctx = parseGrepContextLine(line, sortedKnownFiles);
      if (ctx) {
        let group = groupMap.get(ctx.filePath);
        if (!group) {
          group = { filePath: ctx.filePath, entries: [] };
          groupMap.set(ctx.filePath, group);
        }
        group.entries.push({ lineNo: ctx.lineNo, text: ctx.text, isContext: true });
        continue;
      }
      return { kind: "raw", text: raw };
    }
    const groups = [...groupMap.values()];
    return truncatedNotice
      ? { kind: "content", groups, truncatedNotice }
      : { kind: "content", groups };
  }

  const countItems: { filePath: string; count: number }[] = [];
  let allCount = true;
  for (const line of lines) {
    const m = GREP_COUNT_RE.exec(line);
    if (!m?.[1] || !m[2]) {
      allCount = false;
      break;
    }
    countItems.push({ filePath: m[1], count: Number.parseInt(m[2], 10) });
  }
  if (allCount && countItems.length > 0) {
    return truncatedNotice
      ? { kind: "count", items: countItems, truncatedNotice }
      : { kind: "count", items: countItems };
  }

  // 检查是否符合相对路径文件列表；含明显错误提示语句时退回 raw。
  if (
    lines.some(
      (line) =>
        line.startsWith("invalid ") ||
        line.startsWith("failed ") ||
        line.startsWith("cannot ") ||
        line.startsWith("parameter "),
    )
  ) {
    return { kind: "raw", text: raw };
  }
  return truncatedNotice
    ? { kind: "files", files: lines, truncatedNotice }
    : { kind: "files", files: lines };
}

export interface TerminalListRow {
  terminalId: string;
  shell: string;
  state: string;
  cwd: string;
  flags?: string;
}

export type ParsedTerminalsOutput =
  | { kind: "empty" }
  | { kind: "list"; rows: TerminalListRow[]; truncatedNotice?: string }
  | { kind: "detail"; header: string; body: string; truncatedNotice?: string }
  | { kind: "raw"; text: string };

const TERMINAL_LIST_TRUNCATED_RE = /\n(\[truncated: terminal list truncated\])$/;
const TERMINAL_LIST_LINE_RE = /^([^\s|]+)\s+\|\s+([^|]+?)\s+\|\s+([^\s|]+)\s+\|\s+(.+)$/;
const TERMINAL_FLAGS_SUFFIX_RE = /^(.*)\s+\(([^)]+)\)$/;
const TERMINAL_DETAIL_HEADER_RE = /^(id=\S+\s+state=\S+\s+cwd=[^\n]+?)(?:\n([\s\S]*))?$/;
const TERMINAL_DETAIL_TRUNCATED_RE = /^(\[truncated: \d+B omitted\])(?:\n([\s\S]*))?$/;

/** 解析 terminals 工具列表或单终端输出。 */
export function parseTerminalsOutput(raw: string, hasId: boolean): ParsedTerminalsOutput {
  const normalized = raw.replace(/\r\n/g, "\n").trim();
  if (normalized === "" || normalized === "[no open terminals]") {
    return hasId ? { kind: "detail", header: "", body: "" } : { kind: "empty" };
  }

  if (hasId) {
    const m = TERMINAL_DETAIL_HEADER_RE.exec(normalized);
    if (!m?.[1]) return { kind: "raw", text: raw };
    let rest = (m[2] ?? "").replace(/^\n+/, "");
    // Rust format_terminals_read_output 非空时在头信息后固定插入一行 `---`。
    if (rest === "---") {
      rest = "";
    } else if (rest.startsWith("---\n")) {
      rest = rest.slice(4);
    }
    let truncatedNotice: string | undefined;
    const trunc = TERMINAL_DETAIL_TRUNCATED_RE.exec(rest);
    if (trunc?.[1]) {
      truncatedNotice = trunc[1];
      rest = trunc[2] ?? "";
    }
    return {
      kind: "detail",
      header: m[1].trim(),
      body: rest,
      ...(truncatedNotice ? { truncatedNotice } : {}),
    };
  }

  let body = normalized;
  let truncatedNotice: string | undefined;
  const trunc = TERMINAL_LIST_TRUNCATED_RE.exec(body);
  if (trunc?.[1]) {
    truncatedNotice = trunc[1];
    body = body.slice(0, trunc.index).trimEnd();
  }

  const rows: TerminalListRow[] = [];
  for (const line of body.split("\n")) {
    const m = TERMINAL_LIST_LINE_RE.exec(line);
    if (!m?.[1] || !m[2] || !m[3] || !m[4]) {
      return { kind: "raw", text: raw };
    }
    const rawCwdAndFlags = m[4].trim();
    const flagMatch = TERMINAL_FLAGS_SUFFIX_RE.exec(rawCwdAndFlags);
    const cwd = flagMatch?.[1]?.trim() ?? rawCwdAndFlags;
    const flags = flagMatch?.[2]?.trim();
    rows.push({
      terminalId: m[1].trim(),
      shell: m[2].trim(),
      state: m[3].trim(),
      cwd,
      ...(flags ? { flags } : {}),
    });
  }
  return truncatedNotice
    ? { kind: "list", rows, truncatedNotice }
    : { kind: "list", rows };
}
