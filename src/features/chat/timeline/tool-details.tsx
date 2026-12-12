// 内置工具展开区的渲染组件；按工具解析入参与出参的逻辑在 tool-presenters.tsx。
// 普通工具展开区通过 ToolDetailFrame / CodeSurface / ResponsiveDiffView 对齐 InlineTerminalDetail 的
// 「单层 bg-surface-subtle + border-b border-hairline 固定顶栏 + max-h-72 滚动视口」风格，
// 移除冗余原始工具名（BuiltinDetail）且绝不框套框（T-096）。

import { Check, Copy } from "lucide-react";
import { Fragment, useLayoutEffect, useRef, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { HighlightedCodeLines } from "@/lib/code-highlight/HighlightedCode";
import { diffLines } from "@/lib/line-diff";
import type { EditOp } from "@/shared/builtin-tools";
import { useCopyFeedback } from "@/lib/ui/use-copy-feedback";
import type { LiveOutput } from "@/types/ui-chat";

import { parseAnsiSegments } from "./ansi-render";
import {
  tokenizeShellCommand,
  type CommandHighlightSyntax,
  type CommandTokenKind,
} from "./command-highlight";
import { ToolDetailFrame } from "./code-surface";
import { ResponsiveDiffView, type DiffHunkInput } from "./responsive-diff-view";

export function Caption({ children }: { children: ReactNode }) {
  return <p className="mt-2 text-fg">{children}</p>;
}

/** 轻量只读 ANSI SGR 渲染组件：将安全 SGR 片段渲染为带语义变量的纯 React <span>（零 innerHTML）。 */
export function AnsiText({ text }: { text: string }) {
  const segments = parseAnsiSegments(text);
  if (segments.length === 0) return null;
  return (
    <>
      {segments.map((seg, index) => {
        const hasFg = seg.fg !== undefined;
        const hasBg = seg.bg !== undefined;
        const hasAttr = Boolean(seg.bold || seg.dim || seg.italic || seg.underline);
        if (!hasFg && !hasBg && !hasAttr) {
          return <Fragment key={index}>{seg.text}</Fragment>;
        }
        if (!hasFg && !hasBg) {
          return (
            <span
              key={index}
              data-ansi-styled=""
              className={cn(
                seg.bold && "font-bold",
                seg.dim && "opacity-70",
                seg.italic && "italic",
                seg.underline && "underline",
              )}
            >
              {seg.text}
            </span>
          );
        }
        return (
          <span
            key={index}
            data-ansi-styled=""
            className={cn(
              hasFg && "inline-terminal-ansi-fg",
              hasBg && "inline-terminal-ansi-bg",
              seg.bold && "font-bold",
              seg.dim && "opacity-70",
              seg.italic && "italic",
              seg.underline && "underline",
            )}
            style={{
              "--inline-ansi-fg": seg.fg,
              "--inline-ansi-bg": seg.bg,
            }}
          >
            {seg.text}
          </span>
        );
      })}
    </>
  );
}

/** 未知工具的通用展示：入参 JSON 与出参文本（或实时输出）两段。 */
export function GenericDetail({
  argumentsText,
  outputText,
  liveOutput,
  running = false,
}: {
  argumentsText: string;
  outputText: string;
  liveOutput?: LiveOutput | undefined;
  running?: boolean;
}) {
  return (
    <>
      <p className="text-fg">入参</p>
      <pre className="break-words whitespace-pre-wrap">{argumentsText}</pre>
      <Caption>出参</Caption>
      {liveOutput ? (
        <TerminalLiveOutput liveOutput={liveOutput} running={running} />
      ) : (
        <pre className="break-words whitespace-pre-wrap">{outputText}</pre>
      )}
    </>
  );
}

/** 共用多段 edit 变更渲染：全部段落在 400 行阈值内时聚合成响应式 Unified/Split Diff；超限单段无损降级高亮原文/新文对照。 */
export function EditOpsDiff({
  ops,
  filePath,
  headerLabel,
  statusText,
  framed = true,
  showHeader = true,
  maxHeightClassName,
  containerClassName,
  fallbackTextClassName = "code-syntax whitespace-pre-wrap wrap-anywhere",
}: {
  ops: readonly EditOp[];
  filePath?: string | undefined;
  headerLabel?: string | undefined;
  statusText?: string | undefined;
  framed?: boolean | undefined;
  showHeader?: boolean | undefined;
  maxHeightClassName?: string | undefined;
  containerClassName?: string | undefined;
  fallbackTextClassName?: string | undefined;
}) {
  const computed = ops.map((op, idx) => ({
    op,
    idx,
    lines: diffLines(op.old, op.new),
  }));
  const allDiffable = computed.every((item) => item.lines !== null);

  if (allDiffable && computed.length > 0) {
    const hunks: DiffHunkInput[] = computed.map(({ op, idx, lines }) => ({
      oldStart: 1,
      newStart: 1,
      lines: lines ?? [],
      hideLineNumbers: true,
      ...(ops.length > 1
        ? { label: `第 ${idx + 1} 处${op.all ? "（全部替换）" : ""}` }
        : {}),
    }));
    return (
      <ResponsiveDiffView
        hunks={hunks}
        filePath={filePath}
        headerLabel={headerLabel}
        statusText={statusText}
        framed={framed}
        showHeader={showHeader}
        maxHeightClassName={maxHeightClassName}
      />
    );
  }

  const body = (
    <div className={containerClassName}>
      {headerLabel && !framed && showHeader && (
        <div className="px-3 py-2 text-meta font-medium break-all text-fg">{headerLabel}</div>
      )}
      {computed.map(({ op, idx, lines }) => (
        <div
          key={idx}
          className={cn(
            idx > 0 ? "mt-2 border-t border-hairline pt-2" : undefined,
            framed ? "px-3 py-2" : undefined,
          )}
        >
          {ops.length > 1 && (
            <p className="font-sans text-meta text-fg-secondary">
              第 {idx + 1} 处{op.all ? "（全部替换）" : ""}
            </p>
          )}
          {lines ? (
            <ResponsiveDiffView
              hunks={[{ oldStart: 1, newStart: 1, lines, hideLineNumbers: true }]}
              filePath={filePath}
              framed={false}
              showHeader={false}
              maxHeightClassName=""
            />
          ) : (
            <div>
              <Caption>原文</Caption>
              <pre className={fallbackTextClassName}>
                <code>
                  <HighlightedCodeLines code={op.old} languageHint={filePath} />
                </code>
              </pre>
              <Caption>新文</Caption>
              <pre className={fallbackTextClassName}>
                <code>
                  <HighlightedCodeLines code={op.new} languageHint={filePath} />
                </code>
              </pre>
            </div>
          )}
        </div>
      ))}
      {statusText && (
        <p className="border-t border-hairline px-3 py-1.5 font-sans text-meta text-fg-secondary">
          {statusText}
        </p>
      )}
    </div>
  );

  if (framed) {
    return (
      <ToolDetailFrame
        headerLabel={showHeader ? headerLabel : undefined}
        maxHeightClassName={maxHeightClassName ?? "max-h-72"}
      >
        {body}
      </ToolDetailFrame>
    );
  }
  return body;
}

const LIVE_STICK_THRESHOLD_PX = 24;

/** 运行中或刚中止时的实时输出区（供通用工具使用）：采用 useLayoutEffect 同步贴底跟随（手动上翻暂不抢滚，滚回底部恢复）。 */
export function TerminalLiveOutput({
  liveOutput,
  running,
}: {
  liveOutput: LiveOutput;
  running: boolean;
}) {
  const preRef = useRef<HTMLPreElement | null>(null);
  const stickRef = useRef(true);

  useLayoutEffect(() => {
    if (!running || !stickRef.current) return;
    const pre = preRef.current;
    if (pre) {
      pre.scrollTop = pre.scrollHeight;
    }
  }, [liveOutput.text, running]);

  function handleScroll() {
    const pre = preRef.current;
    if (!pre) return;
    stickRef.current = pre.scrollHeight - pre.scrollTop - pre.clientHeight <= LIVE_STICK_THRESHOLD_PX;
  }

  return (
    <>
      {liveOutput.truncated && (
        <p data-live-truncated className="mt-2 font-sans text-meta text-fg-secondary">
          仅显示最近 64 KiB 输出
        </p>
      )}
      <pre
        ref={preRef}
        data-live-output
        onScroll={handleScroll}
        className="mt-1.5 max-h-24 overflow-auto whitespace-pre-wrap"
      >
        {liveOutput.text}
      </pre>
    </>
  );
}

const POWERSHELL_TOKEN_CLASS: Readonly<Record<CommandTokenKind, string | undefined>> = {
  plain: undefined,
  cmdlet: "inline-terminal-cmd-cmdlet",
  var: "inline-terminal-cmd-var",
  flag: "inline-terminal-cmd-flag",
  string: "inline-terminal-cmd-string",
  operator: "inline-terminal-cmd-operator",
  comment: "inline-terminal-cmd-comment italic",
};

const POSIX_TOKEN_CLASS: Readonly<Record<CommandTokenKind, string | undefined>> = {
  plain: undefined,
  cmdlet: "inline-terminal-posix-cmdlet",
  var: "inline-terminal-posix-var",
  flag: "inline-terminal-cmd-flag",
  string: "inline-terminal-cmd-string",
  operator: "inline-terminal-cmd-operator",
  comment: "inline-terminal-posix-comment italic",
};

function HighlightedCommand({
  command,
  syntax,
}: {
  command: string;
  syntax: CommandHighlightSyntax;
}) {
  const tokens = tokenizeShellCommand(command, syntax);
  if (tokens.length === 0) return null;
  const tokenClasses = syntax === "powerShell" ? POWERSHELL_TOKEN_CLASS : POSIX_TOKEN_CLASS;
  return (
    <>
      {tokens.map((token, index) => {
        const tone = tokenClasses[token.kind];
        if (!tone) {
          return <Fragment key={index}>{token.text}</Fragment>;
        }
        return (
          <span key={index} data-cmd-token={token.kind} className={tone}>
            {token.text}
          </span>
        );
      })}
    </>
  );
}

function TerminalPrompt({
  promptDir,
  promptText,
  syntax,
  cwdTitle,
}: {
  promptDir?: string | undefined;
  promptText?: string | undefined;
  syntax: CommandHighlightSyntax;
  cwdTitle?: string | undefined;
}) {
  if (promptText !== undefined) {
    if (promptText.length === 0) return null;
    return (
      <>
        <span
          data-inline-terminal-prompt
          data-prompt-syntax={syntax}
          title={cwdTitle}
          className="select-none text-terminal-fg"
        >
          {promptText}
        </span>
        {" "}
      </>
    );
  }
  const isPosix = syntax === "posix";
  return (
    <>
      <span
        data-inline-terminal-prompt
        data-prompt-syntax={syntax}
        title={cwdTitle}
        className="select-none text-terminal-fg"
      >
        <span className={isPosix ? "inline-terminal-prompt-arrow" : undefined}>➜</span>
        {promptDir ? (
          <>
            {" "}
            <span
              data-inline-terminal-prompt-dir
              className={cn("font-medium", isPosix && "inline-terminal-prompt-dir")}
            >
              {promptDir}
            </span>
          </>
        ) : null}
      </span>
      {" "}
    </>
  );
}

/** 折叠终端输出开头连续 2 行及以上的多余空白行，保留单行自然间距（如 PowerShell Format-Table 表头前空行）。 */
function normalizeTerminalLeadingBlankLines(text: string): string {
  return text.replace(/^(?:[ \t]*\r?\n){2,}/, "\n");
}

function TerminalBarCursor() {
  return (
    <span
      data-inline-terminal-cursor
      aria-label="运行中"
      className="inline-terminal-cursor ml-0.5 inline-block h-3.5 w-0.5 align-text-bottom animate-breathe"
    />
  );
}

export interface InlineTerminalDetailProps {
  command?: string | undefined;
  promptDir?: string | undefined;
  promptText?: string | undefined;
  commandSyntax?: CommandHighlightSyntax | undefined;
  cwdTitle?: string | undefined;
  running?: boolean;
  liveOutput?: LiveOutput | undefined;
  displayAnsi?: string | undefined;
  stdout?: string | undefined;
  fallbackText?: string | undefined;
  truncatedNotice?: string | undefined;
}

/**
 * 对话内嵌只读终端块：
 * 与右侧 XtermViewport 共用字体栈、13px/1.5 排版标尺、选区色与 --terminal-* 语义色板；
 * 上方固定呈现「统一 zsh 风格短目录提示符 + 按生效 shell 语法区分的轻量高亮命令 + 快捷复制按钮」（长命令自身限高防挤占），
 * 下方独立滚动视口承载着色流式输出与截断提示，运行期同步贴底跟随并在末尾展示终端呼吸光标；
 * 退出码与中止状态统一收敛在触发行单处呈现，终端视口内不再重复印状态行。
 */
export function InlineTerminalDetail({
  command,
  promptDir,
  promptText,
  commandSyntax = "posix",
  cwdTitle,
  running = false,
  liveOutput,
  displayAnsi,
  stdout,
  fallbackText,
  truncatedNotice,
}: InlineTerminalDetailProps) {
  const { copied, copy } = useCopyFeedback();
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const stickRef = useRef(true);

  useLayoutEffect(() => {
    if (!running || !stickRef.current) return;
    const viewport = viewportRef.current;
    if (viewport) {
      viewport.scrollTop = viewport.scrollHeight;
    }
  }, [liveOutput?.text, running]);

  function handleViewportScroll() {
    const viewport = viewportRef.current;
    if (!viewport) return;
    stickRef.current =
      viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight <= LIVE_STICK_THRESHOLD_PX;
  }

  const hasDisplayAnsi = displayAnsi !== undefined && displayAnsi.length > 0;
  const hasParsedBody = stdout !== undefined;
  const hasOutputBody =
    liveOutput !== undefined ||
    hasDisplayAnsi ||
    hasParsedBody ||
    fallbackText !== undefined ||
    running ||
    Boolean(truncatedNotice);

  return (
    <div
      data-inline-terminal-frame
      className="inline-terminal-viewport flex max-h-72 min-w-0 flex-col text-terminal-fg"
    >
      {command !== undefined && (
        <div
          data-inline-terminal-command
          className={cn(
            "flex min-w-0 shrink-0 items-start gap-2 px-3.5",
            hasOutputBody ? "border-b border-hairline py-2" : "py-2.5",
          )}
        >
          <div className="max-h-28 min-w-0 flex-1 overflow-auto break-words whitespace-pre-wrap">
            <TerminalPrompt
              promptDir={promptDir}
              promptText={promptText}
              syntax={commandSyntax}
              cwdTitle={cwdTitle}
            />
            <code
              data-inline-terminal-cmd
              data-cmd-syntax={commandSyntax}
              className="text-terminal-fg"
            >
              <HighlightedCommand command={command} syntax={commandSyntax} />
            </code>
          </div>
          <button
            type="button"
            data-inline-terminal-copy
            aria-label={copied ? "已复制命令" : "复制命令"}
            title={copied ? "已复制命令" : "复制命令"}
            onClick={() => void copy(command)}
            className={cn(
              "-my-0.5 inline-flex size-6 shrink-0 items-center justify-center rounded-xs transition-colors duration-140 ease-apple",
              "hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
              copied ? "text-accent" : "text-fg-secondary hover:text-fg",
            )}
          >
            {copied ? (
              <Check size={13} strokeWidth={1.6} aria-hidden />
            ) : (
              <Copy size={13} strokeWidth={1.6} aria-hidden />
            )}
          </button>
        </div>
      )}

      {hasOutputBody && (
        <div
          ref={viewportRef}
          data-inline-terminal-viewport
          onScroll={handleViewportScroll}
          className={cn(
            "min-h-0 min-w-0 flex-1 overflow-auto px-3.5",
            command !== undefined ? "pt-2 pb-2.5" : "py-2.5",
          )}
        >
          {liveOutput ? (
            <>
              {liveOutput.truncated && (
                <p data-live-truncated className="mb-1 font-sans text-meta text-fg-secondary">
                  仅显示最近 64 KiB 输出
                </p>
              )}
              <pre
                data-live-output
                className="m-0 font-mono break-words whitespace-pre-wrap text-terminal-fg"
              >
                <AnsiText text={normalizeTerminalLeadingBlankLines(liveOutput.text)} />
                {running && <TerminalBarCursor />}
              </pre>
            </>
          ) : hasDisplayAnsi ? (
            <pre
              data-terminal-output
              className="m-0 font-mono break-words whitespace-pre-wrap text-terminal-fg"
            >
              <AnsiText text={normalizeTerminalLeadingBlankLines(displayAnsi)} />
            </pre>
          ) : hasParsedBody ? (
            <pre
              data-terminal-output
              className="m-0 font-mono break-words whitespace-pre-wrap text-terminal-fg"
            >
              <AnsiText text={normalizeTerminalLeadingBlankLines(stdout)} />
            </pre>
          ) : fallbackText !== undefined ? (
            <pre
              data-terminal-output
              className="m-0 font-mono break-words whitespace-pre-wrap text-terminal-fg"
            >
              <AnsiText text={normalizeTerminalLeadingBlankLines(fallbackText)} />
            </pre>
          ) : running ? (
            <div data-inline-terminal-running className="mt-0.5 flex items-center">
              <TerminalBarCursor />
            </div>
          ) : null}

          {truncatedNotice && (
            <p className="mt-1.5 font-sans text-meta text-fg-secondary">{truncatedNotice}</p>
          )}
        </div>
      )}
    </div>
  );
}
