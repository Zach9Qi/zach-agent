// 工具调用展示注册表：按 toolName 精确匹配 9 个受控内置工具（crates/tool-fs、crates/tool-terminal、crates/prompt-kit），
// 其余名字（含 M2 插件工具）一律走通用兜底，不按名字猜测，避免名字带 read 的插件被当成文件工具。
// 入参与出参都是宿主脱敏后的数据，字段缺失或类型不对时只丢弃派生部分，不抛异常。

import type { ReactNode } from "react";

import type { IconComponent } from "@/lib/icon-types";
import { workspaceBasename } from "@/lib/workspace-path";
import { BUILTIN_TOOL_ICONS, getBuiltinToolIcon } from "@/shared/builtin-tool-icons";
import {
  asArgRecord,
  formatFileReadRange,
  isBuiltinToolName,
  parseEditOps,
  type BuiltinToolName,
} from "@/shared/builtin-tools";
import { parseStructuredDiffPayload } from "@/shared/structured-diff";
import type { Platform } from "@/types/ipc-common";
import type { TerminalShellSyntax } from "@/types/ipc-terminal";
import type { TimelineToolCall } from "@/types/ui-chat";

import { ToolDetailFrame } from "./code-surface";
import { ResponsiveDiffView } from "./responsive-diff-view";
import {
  ABORTED_TOOL_TEXT,
  describeToolTarget,
  formatToolArguments,
  formatToolOutput,
} from "./step-format";
import { parseTerminalOutput, terminalStatusLabel } from "./terminal-output";
import {
  EditOpsDiff,
  GenericDetail,
  InlineTerminalDetail,
} from "./tool-details";
import {
  extractReadImage,
  parseGrepOutput,
  parseSkillLoadDisplayMeta,
  parseSkillResourceDisplayMeta,
  parseTerminalsOutput,
  readTrimmedField,
} from "./tool-output-parsers";
import { SkillLoadDetailView, SkillResourceDetailView } from "./skill-tool-views";
import {
  FramedTextDetail,
  GrepDetailView,
  ReadDetailView,
  TerminalsDetailView,
  WriteDetailView,
} from "./tool-result-views";

export interface ToolPresentation {
  icon: IconComponent;
  action: string;
  target: string;
  runningLabel: string;
  detail: ReactNode;
  /** 详情容器视觉面：framed 对齐固定顶栏与滚动视口，exec 使用终端色板面，通用工具保留 subtle。 */
  detailSurface?: "subtle" | "framed" | "terminal";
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

function normalizeScopeLabel(path: string | undefined): string | undefined {
  if (!path || path === ".") return undefined;
  return path;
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

function resolveTerminalSyntax(
  shellSyntax: TerminalShellSyntax | null | undefined,
  platform: Platform | null | undefined,
  cwdPath: string | undefined,
): "powerShell" | "posix" {
  if (shellSyntax === "powerShell" || shellSyntax === "posix") {
    return shellSyntax;
  }
  const windowsStyle =
    platform === "windows" || (platform == null && cwdPath !== undefined && isWindowsPath(cwdPath));
  return windowsStyle ? "powerShell" : "posix";
}

function buildTerminalPrompt(
  cwdPath: string | undefined,
  platform: Platform | null | undefined,
  shellSyntax?: TerminalShellSyntax | null | undefined,
): { dir?: string; title?: string; syntax: "powerShell" | "posix" } {
  const syntax = resolveTerminalSyntax(shellSyntax, platform, cwdPath);
  if (!cwdPath) {
    return { syntax };
  }
  const dir = isAbsolutePath(cwdPath) ? workspaceBasename(cwdPath) : cwdPath;
  const title =
    platform === "windows" || isWindowsPath(cwdPath) ? cwdPath.replaceAll("/", "\\") : cwdPath;
  return { dir, title, syntax };
}

// ---- 各内置工具 ----

function presentRead(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const path = stringField(args, "path");
  const range = path ? formatFileReadRange(args) : undefined;
  return {
    icon: BUILTIN_TOOL_ICONS.read,
    action: "读取",
    target: path ? joinTarget([path, range]) : "",
    runningLabel: withSubject("正在读取", path),
    detailSurface: "framed",
    detail: (
      <ReadDetailView
        path={path}
        raw={outputText(call)}
        placeholder={outputPlaceholder(call)}
        image={extractReadImage(call.output)}
      />
    ),
  };
}

function presentWrite(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const path = stringField(args, "path");
  const displayText = call.output?.displayText;
  const hunks = displayText ? parseStructuredDiffPayload(displayText) : null;
  return {
    icon: BUILTIN_TOOL_ICONS.write,
    action: "写入",
    target: path ?? "",
    runningLabel: withSubject("正在写入", path),
    detailSurface: "framed",
    detail: (
      <WriteDetailView
        path={path}
        content={args.content}
        hunks={hunks}
        statusSummary={outputText(call) ?? outputPlaceholder(call)}
      />
    ),
  };
}

function presentEdit(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const path = stringField(args, "path");
  const ops = parseEditOps(args);
  const hasAllReplace = ops.some((op) => op.all);
  const statusText = outputText(call) ?? outputPlaceholder(call);
  const displayText = call.output?.displayText;
  const structuredHunks = displayText ? parseStructuredDiffPayload(displayText) : null;
  const headerLabel = path ? (hasAllReplace ? `${path} · 全部替换` : path) : undefined;

  let detail: ReactNode;
  if (structuredHunks && structuredHunks.length > 0) {
    detail = (
      <ResponsiveDiffView
        hunks={structuredHunks}
        filePath={path}
        headerLabel={headerLabel}
        statusText={statusText || undefined}
      />
    );
  } else if (ops.length > 0) {
    detail = (
      <EditOpsDiff
        ops={ops}
        filePath={path}
        headerLabel={headerLabel}
        statusText={statusText || undefined}
        framed
        showHeader
      />
    );
  } else {
    detail = <FramedTextDetail text={statusText || "无输出"} headerLabel={headerLabel} />;
  }

  return {
    icon: BUILTIN_TOOL_ICONS.edit,
    action: "编辑",
    target: path ? joinTarget([path, hasAllReplace ? "全部替换" : undefined]) : "",
    runningLabel: withSubject("正在编辑", path),
    detailSurface: "framed",
    detail,
  };
}

function presentGrep(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const pattern = stringField(args, "pattern");
  const path = normalizeScopeLabel(stringField(args, "path"));
  const glob = stringField(args, "glob");
  const literal = args.literal === true;
  const ignoreCase = args.ignore_case === true;
  const target = joinTarget([pattern ? `/${pattern}/` : undefined, path, glob]);
  const raw = outputText(call);

  const detail =
    raw === undefined || call.status === "error" || call.output?.isError ? (
      <FramedTextDetail
        text={raw ?? outputPlaceholder(call)}
        headerLabel={target || "搜索结果"}
        copyText={raw}
      />
    ) : (
      <GrepDetailView
        parsed={parseGrepOutput(raw)}
        raw={raw}
        headerLabel={target || "搜索结果"}
        pattern={pattern}
        literal={literal}
        ignoreCase={ignoreCase}
      />
    );

  return {
    icon: BUILTIN_TOOL_ICONS.grep,
    action: "搜索",
    target,
    runningLabel: withSubject("正在搜索", pattern ?? path),
    detailSurface: "framed",
    detail,
  };
}

function presentFind(call: TimelineToolCall): ToolPresentation {
  const rawRecord = asArgRecord(call.arguments);
  const raw = outputText(call);
  if (!rawRecord) {
    return {
      icon: BUILTIN_TOOL_ICONS.find,
      action: "列出",
      target: "",
      runningLabel: "正在列出",
      detailSurface: "framed",
      detail: (
        <FramedTextDetail
          text={raw === undefined ? outputPlaceholder(call) : raw || "无输出"}
          copyText={raw || undefined}
        />
      ),
    };
  }
  const rawPath = stringField(rawRecord, "path");
  const hasInvalidPattern = rawRecord.pattern !== undefined && typeof rawRecord.pattern !== "string";
  const pattern = stringField(rawRecord, "pattern");
  const scope =
    rawPath === "." || (!rawPath && !pattern && !hasInvalidPattern)
      ? "工作区根目录"
      : normalizeScopeLabel(rawPath);
  const target = joinTarget([scope, pattern]);
  const detailText = raw === undefined ? outputPlaceholder(call) : raw === "" ? "无输出" : raw;

  return {
    icon: BUILTIN_TOOL_ICONS.find,
    action: pattern ? "查找" : "列出",
    target,
    runningLabel: withSubject(pattern ? "正在查找" : "正在列出", pattern ?? scope),
    detailSurface: "framed",
    detail: (
      <ToolDetailFrame headerLabel={target || "工作区目录"} copyText={raw || undefined}>
        <pre className="whitespace-pre-wrap wrap-anywhere px-3 py-2 font-mono text-code text-fg">
          {detailText}
        </pre>
      </ToolDetailFrame>
    ),
  };
}

export interface PresentToolOptions {
  workspaceRoot?: string | null | undefined;
  platform?: Platform | null | undefined;
  terminalShellSyntax?: TerminalShellSyntax | null | undefined;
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
  const prompt = buildTerminalPrompt(cwdPath, options?.platform, options?.terminalShellSyntax);

  const text = outputText(call);
  const parsed = text === undefined ? null : parseTerminalOutput(text);
  const statusLabel = parsed ? terminalStatusLabel(parsed.status) : undefined;
  const awaitingApproval = Boolean(options?.awaitingApproval);
  // 审批挂起期间命令尚未放行执行，不渲染呼吸光标，避免与顶部汇总条重复（T-051）。
  const running = call.status === "running" && !awaitingApproval;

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

  return {
    icon: BUILTIN_TOOL_ICONS.exec,
    action: "运行",
    target,
    runningLabel: withSubject("正在运行", head),
    detailSurface: "terminal",
    detail: (
      <InlineTerminalDetail
        command={command}
        promptDir={prompt.dir}
        commandSyntax={prompt.syntax}
        cwdTitle={prompt.title}
        running={running}
        liveOutput={liveOutput}
        displayAnsi={displayAnsi}
        stdout={parsed?.stdout}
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
  const raw = outputText(call);
  const detail =
    raw === undefined ? (
      <FramedTextDetail
        text={outputPlaceholder(call)}
        headerLabel={tid ? `终端 ${tid}` : "用户终端列表"}
      />
    ) : (
      <TerminalsDetailView parsed={parseTerminalsOutput(raw, Boolean(tid))} raw={raw} tid={tid} />
    );

  if (tid) {
    return {
      icon: BUILTIN_TOOL_ICONS.exec,
      action: "读取终端",
      target: tid,
      runningLabel: withSubject("正在读取终端", tid),
      detailSurface: "framed",
      detail,
    };
  }
  return {
    icon: BUILTIN_TOOL_ICONS.terminals,
    action: "查看终端",
    target: "",
    runningLabel: "正在查看终端",
    detailSurface: "framed",
    detail,
  };
}

function presentLoadSkill(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const skillName = readTrimmedField(args, "name");
  const isError = call.status === "error" || Boolean(call.output?.isError);
  const meta = isError ? null : parseSkillLoadDisplayMeta(call.output?.displayText);
  const target = meta?.displayName ?? meta?.skillId ?? skillName ?? "";
  return {
    icon: BUILTIN_TOOL_ICONS.load_skill,
    action: "加载技能",
    target,
    runningLabel: withSubject("正在加载技能", target || undefined),
    detailSurface: "framed",
    detail: (
      <SkillLoadDetailView
        skillName={skillName}
        meta={meta}
        raw={outputText(call)}
        placeholder={outputPlaceholder(call)}
        isError={isError}
      />
    ),
  };
}

function presentReadSkillResource(call: TimelineToolCall): ToolPresentation {
  const args = argRecord(call.arguments);
  const skillId = readTrimmedField(args, "skill");
  const resourcePath = readTrimmedField(args, "path");
  const isError = call.status === "error" || Boolean(call.output?.isError);
  const meta = isError ? null : parseSkillResourceDisplayMeta(call.output?.displayText);
  const target = joinTarget([skillId ?? meta?.skillId, meta?.relativePath ?? resourcePath]);
  return {
    icon: BUILTIN_TOOL_ICONS.read_skill_resource,
    action: "读取技能参考",
    target,
    runningLabel: withSubject("正在读取技能参考", target || undefined),
    detailSurface: "framed",
    detail: (
      <SkillResourceDetailView
        skillId={skillId}
        resourcePath={resourcePath}
        meta={meta}
        raw={outputText(call)}
        placeholder={outputPlaceholder(call)}
        isError={isError}
      />
    ),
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
    icon: getBuiltinToolIcon(call.toolName),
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

const BUILTIN_PRESENTERS: Readonly<Record<BuiltinToolName, BuiltinPresenter>> = {
  read: presentRead,
  write: presentWrite,
  edit: presentEdit,
  grep: presentGrep,
  find: presentFind,
  exec: presentExec,
  terminals: presentTerminals,
  load_skill: presentLoadSkill,
  read_skill_resource: presentReadSkillResource,
};

export function presentTool(
  call: TimelineToolCall,
  options?: PresentToolOptions,
): ToolPresentation {
  const presenter = isBuiltinToolName(call.toolName)
    ? BUILTIN_PRESENTERS[call.toolName]
    : undefined;
  return (presenter ?? presentGeneric)(call, options);
}
