// 工具调用展示注册表：按 toolName 精确匹配 5 个内置工具（crates/tool-fs、crates/tool-terminal），
// 其余名字（含 M2 插件工具）一律走通用兜底，不按名字猜测，避免名字带 read 的插件被当成文件工具。
// 入参与出参都是宿主脱敏后的数据，字段缺失或类型不对时只丢弃派生部分，不抛异常。

import { FilePen, FileText, FolderOpen, Terminal, Wrench, type LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

import { diffLines } from "@/lib/line-diff";
import type { TimelineToolCall } from "@/types/ui-chat";

import {
  BuiltinDetail,
  Caption,
  DiffBlock,
  GenericDetail,
  TerminalCommand,
  TerminalLiveOutput,
  TerminalResult,
  TextBlock,
} from "./tool-details";
import {
  ABORTED_TOOL_TEXT,
  describeToolTarget,
  formatToolArguments,
  formatToolOutput,
} from "./step-format";
import { parseTerminalOutput, terminalStatusLabel } from "./terminal-output";

export interface ToolPresentation {
  icon: LucideIcon;
  action: string;
  target: string;
  runningLabel: string;
  detail: ReactNode;
  /** status 为 error 时替代出参首行的说明行；缺省表示由调用方回退为出参首行。 */
  errorNote?: string;
}

// ---- 入参读取 ----

function argRecord(args: unknown): Record<string, unknown> {
  return typeof args === "object" && args !== null && !Array.isArray(args) ? (args as Record<string, unknown>) : {};
}

function stringField(record: Record<string, unknown>, key: string): string | undefined {
  const value = record[key];
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function positiveInt(record: Record<string, unknown>, key: string): number | undefined {
  const value = record[key];
  return typeof value === "number" && Number.isInteger(value) && value >= 1 ? value : undefined;
}

// ---- 出参与占位 ----

function outputText(call: TimelineToolCall): string | undefined {
  return call.output ? formatToolOutput(call.output) : undefined;
}

function outputPlaceholder(call: TimelineToolCall): string {
  if (call.status === "running") return "执行中";
  if (call.status === "cancelled") return ABORTED_TOOL_TEXT;
  return "无输出";
}

function outputBlock(call: TimelineToolCall, emptyText = "无输出"): ReactNode {
  const text = outputText(call);
  if (text === undefined) return <TextBlock text={outputPlaceholder(call)} />;
  return <TextBlock text={text === "" ? emptyText : text} />;
}

function joinTarget(parts: readonly (string | undefined)[]): string {
  return parts.filter((part): part is string => Boolean(part)).join(" · ");
}

function withSubject(verb: string, subject: string | undefined): string {
  return subject ? `${verb} ${subject}` : verb;
}

// ---- 各内置工具 ----

// tool-fs 的默认窗口与单次读取上限（crates/tool-fs/src/lib.rs MAX_READ_LIMIT）。
const DEFAULT_READ_OFFSET = 1;
const DEFAULT_READ_LIMIT = 200;
const MAX_READ_LIMIT = 1000;

function presentFileRead(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const path = stringField(args, "path");
  const offset = positiveInt(args, "offset");
  const limit = positiveInt(args, "limit");
  let range: string | undefined;
  if (path && (offset !== undefined || limit !== undefined)) {
    const start = offset ?? DEFAULT_READ_OFFSET;
    const end = start + Math.min(limit ?? DEFAULT_READ_LIMIT, MAX_READ_LIMIT) - 1;
    range = `第 ${start}–${end} 行`;
  }
  return {
    icon: FileText,
    action: "读取",
    target: path ? joinTarget([path, range]) : "",
    runningLabel: withSubject("正在读取", path),
    detail: <BuiltinDetail toolName={call.toolName}>{outputBlock(call, "空文件")}</BuiltinDetail>,
  };
}

const WRITE_PREVIEW_LINES = 40;

function presentFileWrite(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const path = stringField(args, "path");
  const content = args.content;
  let preview: ReactNode = null;
  if (typeof content === "string" && content.length > 0) {
    const lines = content.split(/\r?\n/);
    // 结尾换行不算一行剩余内容。
    if (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
    const rest = lines.length - WRITE_PREVIEW_LINES;
    preview = (
      <>
        <TextBlock text={lines.slice(0, WRITE_PREVIEW_LINES).join("\n")} />
        {rest > 0 && <p className="mt-1">… 另有 {rest} 行</p>}
      </>
    );
  }
  return {
    icon: FilePen,
    action: "写入",
    target: path ?? "",
    runningLabel: withSubject("正在写入", path),
    detail: (
      <BuiltinDetail toolName={call.toolName}>
        {outputBlock(call)}
        {preview}
      </BuiltinDetail>
    ),
  };
}

function presentFileEdit(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const path = stringField(args, "path");
  const oldString = args.old_string;
  const newString = args.new_string;
  let diff: ReactNode = null;
  if (typeof oldString === "string" && typeof newString === "string") {
    const lines = diffLines(oldString, newString);
    diff = lines ? (
      <DiffBlock lines={lines} />
    ) : (
      <>
        <Caption>原文</Caption>
        <pre className="whitespace-pre-wrap">{oldString}</pre>
        <Caption>新文</Caption>
        <pre className="whitespace-pre-wrap">{newString}</pre>
      </>
    );
  }
  return {
    icon: FilePen,
    action: "编辑",
    target: path ? joinTarget([path, args.replace_all === true ? "全部替换" : undefined]) : "",
    runningLabel: withSubject("正在编辑", path),
    detail: (
      <BuiltinDetail toolName={call.toolName}>
        {diff}
        {outputBlock(call)}
      </BuiltinDetail>
    ),
  };
}

function presentFileList(call: TimelineToolCall): ToolPresentation {
  const path = stringField(argRecord(call.arguments), "path");
  const subject = path === "." ? "工作区根目录" : path;
  return {
    icon: FolderOpen,
    action: "列出",
    target: subject ?? "",
    runningLabel: withSubject("正在列出", subject),
    detail: <BuiltinDetail toolName={call.toolName}>{outputBlock(call)}</BuiltinDetail>,
  };
}

function presentTerminalExec(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const command = stringField(args, "command");
  const lines = command?.trim().split(/\r?\n/) ?? [];
  const head = lines[0];
  const target = head ? joinTarget([lines.length > 1 ? `${head} …` : head, stringField(args, "cwd")]) : "";

  const text = outputText(call);
  const parsed = text === undefined ? null : parseTerminalOutput(text);
  const statusLabel = parsed ? terminalStatusLabel(parsed.status) : undefined;
  let result: ReactNode;
  if (text === undefined) {
    // 运行中与刚取消收口且尚未有最终出参时显示已收到的实时输出（ADR-0015 第 6 节）。
    result =
      call.liveOutput && call.liveOutput.text.length > 0 ? (
        <TerminalLiveOutput liveOutput={call.liveOutput} running={call.status === "running"} />
      ) : (
        <TextBlock text={outputPlaceholder(call)} />
      );
  } else if (parsed && statusLabel) {
    result = (
      <TerminalResult
        sections={{
          statusLabel,
          // 用户主动中止不是故障（T-026）：cancelled 时状态行同样保持中性。
          failed: call.status !== "cancelled" && !(parsed.status.kind === "exit" && parsed.status.code === 0),
          stdout: parsed.stdout,
          stderr: parsed.stderr,
          truncatedNotice: parsed.truncatedNotice,
        }}
      />
    );
  } else {
    result = <TextBlock text={text === "" ? "无输出" : text} />;
  }

  return {
    icon: Terminal,
    action: "运行",
    target,
    runningLabel: withSubject("正在运行", head),
    detail: (
      <BuiltinDetail toolName={call.toolName}>
        {command && <TerminalCommand command={command} />}
        {result}
      </BuiltinDetail>
    ),
    ...(call.status === "error" && statusLabel ? { errorNote: statusLabel } : {}),
  };
}

function presentGeneric(call: TimelineToolCall): ToolPresentation {
  const target = describeToolTarget(call.arguments);
  const text = outputText(call);
  const liveOutput =
    text === undefined && call.liveOutput && call.liveOutput.text.length > 0 ? call.liveOutput : undefined;
  return {
    icon: Wrench,
    action: call.toolName,
    target,
    runningLabel: target ? `正在执行 ${call.toolName} ${target}` : `正在执行 ${call.toolName}`,
    detail: (
      <GenericDetail
        argumentsText={formatToolArguments(call.arguments)}
        outputText={text ?? outputPlaceholder(call)}
        liveOutput={liveOutput}
        running={call.status === "running"}
      />
    ),
  };
}

const BUILTIN_PRESENTERS: Readonly<Record<string, (call: TimelineToolCall) => ToolPresentation>> = {
  file_read: presentFileRead,
  file_write: presentFileWrite,
  file_edit: presentFileEdit,
  file_list: presentFileList,
  terminal_exec: presentTerminalExec,
};

export function presentTool(call: TimelineToolCall): ToolPresentation {
  const presenter = Object.hasOwn(BUILTIN_PRESENTERS, call.toolName) ? BUILTIN_PRESENTERS[call.toolName] : undefined;
  return (presenter ?? presentGeneric)(call);
}
