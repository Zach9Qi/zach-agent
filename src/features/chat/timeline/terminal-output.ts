import { formatDuration } from "./step-format";

// ---- terminal_exec 出参解析（格式见 crates/tool-terminal/src/{process.rs,output.rs,lib.rs}）----

export type TerminalStatus =
  | { kind: "exit"; code: number }
  | { kind: "signal"; signal: number }
  | { kind: "timeout"; ms: number }
  | { kind: "running"; terminalId: string }
  | { kind: "unknown" };

export interface TerminalOutput {
  status: TerminalStatus;
  stdout?: string;
  stderr?: string;
  truncatedNotice?: string;
}

const TRUNCATION_NOTICE = /\n(\[输出已截断：丢弃了 \d+ 字节\])$/;
const STDOUT_HEADER = "stdout:\n";
const STDERR_HEADER = "stderr:\n";

function parseStatusHeader(line: string): TerminalStatus | null {
  if (line === "exit_code: unknown") return { kind: "unknown" };
  const exit = /^exit_code: (-?\d+)$/.exec(line);
  if (exit) return { kind: "exit", code: Number(exit[1]) };
  const signal = /^terminated_by_signal: (-?\d+)$/.exec(line);
  if (signal) return { kind: "signal", signal: Number(signal[1]) };
  const timeout = /^timeout: 命令执行超时（超过 (\d+) ms），已终止进程树$/.exec(line);
  if (timeout) return { kind: "timeout", ms: Number(timeout[1]) };
  const running = /^running: terminal_id=(\S+)$/.exec(line);
  if (running && running[1]) return { kind: "running", terminalId: running[1] };
  return null;
}

// 段落末尾的换行属于段分隔，不属于输出内容。
function trimSectionEnd(text: string): string {
  return text.replace(/\r?\n$/, "");
}

/** 解析 terminal_exec 出参；格式不符返回 null，由展示层回退为原文。 */
export function parseTerminalOutput(text: string): TerminalOutput | null {
  let body = text;
  let truncatedNotice: string | undefined;
  const notice = TRUNCATION_NOTICE.exec(body);
  if (notice) {
    truncatedNotice = notice[1];
    body = body.slice(0, notice.index);
  }

  const headerEnd = body.indexOf("\n");
  const status = parseStatusHeader(headerEnd === -1 ? body : body.slice(0, headerEnd));
  if (!status) return null;
  const result: TerminalOutput = { status };
  let rest = headerEnd === -1 ? "" : body.slice(headerEnd + 1);

  if (status.kind === "running") {
    // 后台或超时保活态（ADR-0026 第 4 节）：首行之后直接承接 vt100 脱敏纯文本，无 stdout/stderr 分段头。
    if (rest.length > 0) {
      result.stdout = trimSectionEnd(rest);
    }
    if (truncatedNotice) result.truncatedNotice = truncatedNotice;
    return result;
  }

  if (rest.startsWith(STDOUT_HEADER)) {
    const stdout = rest.slice(STDOUT_HEADER.length);
    // stdout 之后的 stderr 段总从新行开始（output.rs 在 stdout 不以换行结尾时补一个）。
    const separator = stdout.indexOf(`\n${STDERR_HEADER}`);
    if (separator === -1) {
      result.stdout = trimSectionEnd(stdout);
      rest = "";
    } else {
      result.stdout = trimSectionEnd(stdout.slice(0, separator + 1));
      rest = stdout.slice(separator + 1);
    }
  }
  if (rest.startsWith(STDERR_HEADER)) {
    result.stderr = trimSectionEnd(rest.slice(STDERR_HEADER.length));
    rest = "";
  }
  if (rest !== "") return null;
  if (truncatedNotice) result.truncatedNotice = truncatedNotice;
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
    case "running":
      return "正在终端中运行";
    case "unknown":
      return "退出码未知";
  }
}
