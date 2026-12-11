import { formatDuration } from "./step-format";

// ---- exec 出参解析（格式见 crates/tool-terminal/src/{output.rs,pty_exec.rs}）----

export type TerminalStatus =
  | { kind: "exit"; code: number }
  | { kind: "signal"; signal: number }
  | { kind: "timeout"; ms: number }
  | { kind: "unknown" };

export interface TerminalOutput {
  status: TerminalStatus;
  stdout?: string;
  stderr?: string;
  truncatedNotice?: string;
}

const TRUNCATION_LINE_RE =
  /^\[truncated: \d+B omitted(?:; full log saved to .+ \(use read with offset\/limit\))?\]$/;

function parseStatusHeader(line: string): TerminalStatus | null {
  const exit = /^exit (-?\d+)$/.exec(line);
  if (exit) return { kind: "exit", code: Number(exit[1]) };
  const timeout = /^timeout (\d+)ms$/.exec(line);
  if (timeout) return { kind: "timeout", ms: Number(timeout[1]) };
  return null;
}

// 段落末尾的换行属于段分隔，不属于输出内容。
function trimSectionEnd(text: string): string {
  return text.replace(/\r?\n$/, "");
}

/** 解析 exec 出参；格式不符返回 null，由展示层回退为原文。 */
export function parseTerminalOutput(text: string): TerminalOutput | null {
  const headerEnd = text.indexOf("\n");
  const header = headerEnd === -1 ? text : text.slice(0, headerEnd);
  const status = parseStatusHeader(header);
  if (!status) return null;

  const result: TerminalOutput = { status };
  if (headerEnd === -1) return result;

  const rest = trimSectionEnd(text.slice(headerEnd + 1));
  if (rest === "") return result;

  const lines = rest.split("\n");
  const markerIndex = lines.findIndex((line) => TRUNCATION_LINE_RE.test(line));
  if (markerIndex !== -1) {
    const markerLine = lines[markerIndex];
    if (markerLine !== undefined) {
      result.truncatedNotice = markerLine;
    }
    const headLines = lines.slice(0, markerIndex);
    const tailLines = lines.slice(markerIndex + 1);
    if (headLines.length > 0 && tailLines.length > 0) {
      result.stdout = [...headLines, "…", ...tailLines].join("\n");
    } else if (headLines.length > 0) {
      result.stdout = headLines.join("\n");
    } else if (tailLines.length > 0) {
      result.stdout = tailLines.join("\n");
    }
    return result;
  }

  result.stdout = rest;
  return result;
}

export function terminalStatusLabel(status: TerminalStatus): string {
  switch (status.kind) {
    case "exit":
      return `退出码 ${status.code}`;
    case "signal":
      return `被信号 ${status.signal} 终止`;
    case "timeout":
      return `超时（${formatDuration(status.ms)}）已终止`;
    case "unknown":
      return "退出码未知";
  }
}
