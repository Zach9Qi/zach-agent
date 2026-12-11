// 工具调用展示注册表：按 toolName 精确匹配 7 个受控内置工具（crates/tool-fs、crates/tool-terminal），
// 其余名字（含 M2 插件工具）一律走通用兜底，不按名字猜测，避免名字带 read 的插件被当成文件工具。
// 入参与出参都是宿主脱敏后的数据，字段缺失或类型不对时只丢弃派生部分，不抛异常。

import {
  FilePen,
  FileText,
  FolderOpen,
  List,
  Search,
  Terminal,
  Wrench,
  type LucideIcon,
} from "lucide-react";
import type { ReactNode } from "react";

import { parseStructuredDiffPayload } from "@/lib/line-diff";
import { workspaceBasename } from "@/lib/workspace-path";
import { asArgRecord, formatFileReadRange, parseEditOps } from "@/shared/builtin-tools";
import type { Platform } from "@/types/ipc-common";
import type { TimelineToolCall } from "@/types/ui-chat";

import {
  ABORTED_TOOL_TEXT,
  describeToolTarget,
  formatToolArguments,
  formatToolOutput,
} from "./step-format";
import { parseTerminalOutput, terminalStatusLabel } from "./terminal-output";
import {
  BuiltinDetail,
  DiffBlock,
  EditOpsDiff,
  GenericDetail,
  InlineTerminalDetail,
  TextBlock,
} from "./tool-details";

export interface ToolPresentation {
  icon: LucideIcon;
  action: string;
  target: string;
  runningLabel: string;
  detail: ReactNode;
  /** 详情容器视觉面：exec 直接使用终端色板面（零框套框），其余工具走常规浅底卡片面。 */
  detailSurface?: "subtle" | "terminal";
  /** status 为 error 时替代出参首行的说明行；缺省表示由调用方回退为出参首行。 */
  errorNote?: string;
}

// ---- 入参读取 ----

function argRecord(args: unknown): Record<string, unknown> {
  return asArgRecord(args) ?? {};
}

function stringField(record: Record<string, unknown>, key: string): string | undefined {
  const value = record[key];
  return typeof value === "string" && value.length > 0 ? value : undefined;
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

function isAbsolutePath(path: string): boolean {
  return /^[a-zA-Z]:[\\/]/.test(path) || path.startsWith("/") || path.startsWith("\\\\");
}

function isWindowsPath(path: string): boolean {
  return /^[a-zA-Z]:[\\/]/.test(path) || path.includes("\\");
}

function resolveTerminalCwdPath(
  explicitCwd: string | undefined,
  workspaceRoot: string | null | undefined,
): string | undefined {
  const cleanedExplicit = explicitCwd?.trim();
  const root = workspaceRoot?.trim() || undefined;
  if (!cleanedExplicit || cleanedExplicit === ".") {
    return root;
  }
  if (isAbsolutePath(cleanedExplicit) || !root) {
    return cleanedExplicit;
  }
  const sep = isWindowsPath(root) ? "\\" : "/";
  const trimmedRoot = root.replace(/[\\/]+$/, "");
  const normalizedRel = cleanedExplicit.replace(/^(?:\.[\\/])+/, "").replace(/[\\/]+/g, sep);
  return normalizedRel.length > 0 ? `${trimmedRoot}${sep}${normalizedRel}` : trimmedRoot;
}

function buildTerminalPrompt(
  cwdPath: string | undefined,
  platform: Platform | null | undefined,
): { text: string; title?: string; syntax: "powerShell" | "posix" } {
  const windowsStyle =
    platform === "windows" || (platform == null && cwdPath !== undefined && isWindowsPath(cwdPath));
  if (windowsStyle) {
    const normalized = cwdPath ? cwdPath.replaceAll("/", "\\") : undefined;
    return {
      text: normalized ? `PS ${normalized}>` : "PS>",
      ...(normalized ? { title: normalized } : {}),
      syntax: "powerShell",
    };
  }
  if (cwdPath) {
    const label = isAbsolutePath(cwdPath) ? workspaceBasename(cwdPath) : cwdPath;
    return {
      text: `${label} $`,
      title: cwdPath,
      syntax: "posix",
    };
  }
  return { text: "$", syntax: "posix" };
}

// ---- 各内置工具 ----

function presentRead(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const path = stringField(args, "path");
  const range = path ? formatFileReadRange(args) : undefined;
  return {
    icon: FileText,
    action: "读取",
    target: path ? joinTarget([path, range]) : "",
    runningLabel: withSubject("正在读取", path),
    detail: <BuiltinDetail toolName={call.toolName}>{outputBlock(call, "空文件")}</BuiltinDetail>,
  };
}

const WRITE_PREVIEW_LINES = 40;

function renderStructuredDiffBlock(displayText: string | undefined): ReactNode {
  if (!displayText) return null;
  const hunks = parseStructuredDiffPayload(displayText);
  if (!hunks || hunks.length === 0) return null;
  const flatLines = hunks.flatMap((hunk) => hunk.lines);
  return flatLines.length > 0 ? <DiffBlock lines={flatLines} /> : null;
}

function presentWrite(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const path = stringField(args, "path");
  const structuredDiff = renderStructuredDiffBlock(call.output?.displayText);
  let preview: ReactNode = structuredDiff;
  if (!preview) {
    const content = args.content;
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

function presentEdit(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const path = stringField(args, "path");
  const ops = parseEditOps(args);
  const hasAllReplace = ops.some((op) => op.all);
  let diff: ReactNode = renderStructuredDiffBlock(call.output?.displayText);
  if (!diff && ops.length > 0) {
    diff = <EditOpsDiff ops={ops} containerClassName="mt-2" />;
  }
  return {
    icon: FilePen,
    action: "编辑",
    target: path ? joinTarget([path, hasAllReplace ? "全部替换" : undefined]) : "",
    runningLabel: withSubject("正在编辑", path),
    detail: (
      <BuiltinDetail toolName={call.toolName}>
        {diff}
        {outputBlock(call)}
      </BuiltinDetail>
    ),
  };
}

function normalizeScopeLabel(path: string | undefined): string | undefined {
  if (!path || path === ".") return undefined;
  return path;
}

function presentGrep(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const pattern = stringField(args, "pattern");
  const path = normalizeScopeLabel(stringField(args, "path"));
  const glob = stringField(args, "glob");
  const target = joinTarget([pattern ? `/${pattern}/` : undefined, path, glob]);
  return {
    icon: Search,
    action: "搜索",
    target,
    runningLabel: withSubject("正在搜索", pattern ?? path),
    detail: <BuiltinDetail toolName={call.toolName}>{outputBlock(call)}</BuiltinDetail>,
  };
}

function presentFind(call: TimelineToolCall): ToolPresentation {
  const rawRecord = asArgRecord(call.arguments);
  if (!rawRecord) {
    return {
      icon: FolderOpen,
      action: "列出",
      target: "",
      runningLabel: "正在列出",
      detail: <BuiltinDetail toolName={call.toolName}>{outputBlock(call)}</BuiltinDetail>,
    };
  }
  const rawPath = stringField(rawRecord, "path");
  const hasInvalidPattern = rawRecord.pattern !== undefined && typeof rawRecord.pattern !== "string";
  const pattern = stringField(rawRecord, "pattern");
  const scope =
    rawPath === "." || (!rawPath && !pattern && !hasInvalidPattern)
      ? "工作区根目录"
      : normalizeScopeLabel(rawPath);
  return {
    icon: FolderOpen,
    action: pattern ? "查找" : "列出",
    target: joinTarget([scope, pattern]),
    runningLabel: withSubject(pattern ? "正在查找" : "正在列出", pattern ?? scope),
    detail: <BuiltinDetail toolName={call.toolName}>{outputBlock(call)}</BuiltinDetail>,
  };
}

export interface PresentToolOptions {
  workspaceRoot?: string | null | undefined;
  platform?: Platform | null | undefined;
  awaitingApproval?: boolean;
}

function presentExec(call: TimelineToolCall, options?: PresentToolOptions): ToolPresentation {
  const args = argRecord(call.arguments);
  const command = stringField(args, "command");
  const explicitCwd = stringField(args, "cwd");
  const lines = command?.trim().split(/\r?\n/) ?? [];
  const head = lines[0];
  const target = head ? joinTarget([lines.length > 1 ? `${head} …` : head, explicitCwd]) : "";
  const cwdPath = resolveTerminalCwdPath(explicitCwd, options?.workspaceRoot);
  const prompt = buildTerminalPrompt(cwdPath, options?.platform);

  const text = outputText(call);
  const parsed = text === undefined ? null : parseTerminalOutput(text);
  const statusLabel = parsed ? terminalStatusLabel(parsed.status) : undefined;
  const awaitingApproval = Boolean(options?.awaitingApproval);
  // 审批挂起期间命令尚未放行执行，不渲染呼吸光标，避免与顶部汇总条重复（T-051）。
  const running = call.status === "running" && !awaitingApproval;
  // 用户主动中止不是故障（T-026）；退出码 0 亦不是故障。
  const failed =
    parsed !== null
      ? call.status !== "cancelled" &&
        !(parsed.status.kind === "exit" && parsed.status.code === 0)
      : call.status === "error";

  const liveOutput =
    text === undefined && call.liveOutput && call.liveOutput.text.length > 0
      ? call.liveOutput
      : undefined;
  const displayAnsi =
    text !== undefined && call.output?.displayText !== undefined && call.output.displayText.length > 0
      ? call.output.displayText
      : undefined;

  const fallbackText =
    text !== undefined && parsed === null && displayAnsi === undefined
      ? text === ""
        ? "无输出"
        : text
      : undefined;

  // 成功终态（退出码 0）静默收尾，对齐真实终端观感；仅异常终态与中止态在底部克制标注状态。
  const detailStatusLabel =
    call.status === "cancelled"
      ? (statusLabel ?? ABORTED_TOOL_TEXT)
      : failed
        ? statusLabel
        : undefined;

  return {
    icon: Terminal,
    action: "运行",
    target,
    runningLabel: withSubject("正在运行", head),
    detailSurface: "terminal",
    detail: (
      <InlineTerminalDetail
        command={command}
        promptText={prompt.text}
        commandSyntax={prompt.syntax}
        cwdTitle={prompt.title}
        statusLabel={detailStatusLabel}
        running={running}
        failed={failed}
        liveOutput={liveOutput}
        displayAnsi={displayAnsi}
        stdout={parsed?.stdout}
        stderr={parsed?.stderr}
        fallbackText={fallbackText}
        truncatedNotice={parsed?.truncatedNotice}
      />
    ),
    ...(call.status === "error" && statusLabel ? { errorNote: statusLabel } : {}),
  };
}

function presentTerminals(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const tid = stringField(args, "id");
  if (tid) {
    return {
      icon: Terminal,
      action: "读取终端",
      target: tid,
      runningLabel: withSubject("正在读取终端", tid),
      detail: <BuiltinDetail toolName={call.toolName}>{outputBlock(call)}</BuiltinDetail>,
    };
  }
  return {
    icon: List,
    action: "查看终端",
    target: "",
    runningLabel: "正在查看终端",
    detail: <BuiltinDetail toolName={call.toolName}>{outputBlock(call)}</BuiltinDetail>,
  };
}

function presentGeneric(call: TimelineToolCall): ToolPresentation {
  const target = describeToolTarget(call.arguments);
  const text = outputText(call);
  const liveOutput =
    text === undefined && call.liveOutput && call.liveOutput.text.length > 0
      ? call.liveOutput
      : undefined;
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

type BuiltinPresenter = (
  call: TimelineToolCall,
  options?: PresentToolOptions,
) => ToolPresentation;

const BUILTIN_PRESENTERS: Readonly<Record<string, BuiltinPresenter>> = {
  read: presentRead,
  write: presentWrite,
  edit: presentEdit,
  grep: presentGrep,
  find: presentFind,
  exec: presentExec,
  terminals: presentTerminals,
};

export function presentTool(
  call: TimelineToolCall,
  options?: PresentToolOptions | string | null,
): ToolPresentation {
  const normalized: PresentToolOptions | undefined =
    typeof options === "string" || options === null ? { workspaceRoot: options } : options;
  const presenter = Object.hasOwn(BUILTIN_PRESENTERS, call.toolName)
    ? BUILTIN_PRESENTERS[call.toolName]
    : undefined;
  return (presenter ?? presentGeneric)(call, normalized);
}
