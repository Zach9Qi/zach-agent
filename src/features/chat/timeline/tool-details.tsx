// 内置工具展开区的渲染组件；按工具解析入参与出参的逻辑在 tool-presenters.tsx。
// 普通工具展开区外层已是 bg-surface-subtle 等宽限高块（patterns.md 第 4 节）；
// terminal_exec 使用独立 bg-terminal-bg 内嵌只读终端面，直接对齐右侧真终端色板且零框套框（T-094）。

import { Fragment, useLayoutEffect, useRef, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import type { DiffLine } from "@/lib/line-diff";
import type { LiveOutput } from "@/types/ui-chat";

import { parseAnsiSegments } from "./ansi-render";

/** 内置工具展开区首行：原始工具名。 */
export function BuiltinDetail({
  toolName,
  children,
}: {
  toolName: string;
  children: ReactNode;
}) {
  return (
    <>
      <p className="text-meta text-fg-secondary">{toolName}</p>
      {children}
    </>
  );
}

export function TextBlock({ text }: { text: string }) {
  return <pre className="mt-2 break-words whitespace-pre-wrap">{text}</pre>;
}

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
                seg.bold && "font-semibold",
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
              seg.bold && "font-semibold",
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

const DIFF_PREFIX: Record<DiffLine["kind"], string> = { same: "  ", del: "- ", add: "+ " };

// 增删行采用克制语义信号色（翡翠绿 / 宝石红），上下文保持中性次级灰，统一 px-1 保持列首像素对齐。
const DIFF_TONE: Record<DiffLine["kind"], string | undefined> = {
  same: "px-1 text-fg-secondary",
  del: "rounded-xs bg-danger-soft px-1 text-danger",
  add: "rounded-xs bg-success-soft px-1 text-success",
};

export function DiffBlock({
  lines,
  className = "mt-2 whitespace-pre-wrap",
}: {
  lines: readonly DiffLine[];
  className?: string;
}) {
  return (
    <pre className={className}>
      {lines.map((line, index) => (
        <span key={index} data-diff-line={line.kind} className={cn("block", DIFF_TONE[line.kind])}>
          {DIFF_PREFIX[line.kind] + line.text}
        </span>
      ))}
    </pre>
  );
}

const LIVE_STICK_THRESHOLD_PX = 24;

/** 运行中或刚中止时的实时输出区：采用 useLayoutEffect 同步贴底跟随（用户手动上翻后暂不抢滚，滚回底部恢复）。 */
export function TerminalLiveOutput({
  liveOutput,
  running,
  variant = "default",
}: {
  liveOutput: LiveOutput;
  running: boolean;
  variant?: "default" | "terminal";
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

  const isTerminal = variant === "terminal";
  return (
    <>
      {liveOutput.truncated && (
        <p
          data-live-truncated
          className={cn("font-sans text-meta text-fg-secondary", isTerminal ? "mb-1.5" : "mt-2")}
        >
          仅显示最近 64 KiB 输出
        </p>
      )}
      <pre
        ref={preRef}
        data-live-output
        onScroll={handleScroll}
        className={
          isTerminal
            ? "m-0 max-h-60 overflow-auto font-mono text-code break-words whitespace-pre-wrap text-terminal-fg"
            : "mt-1.5 max-h-24 overflow-auto whitespace-pre-wrap"
        }
      >
        {isTerminal ? <AnsiText text={liveOutput.text} /> : liveOutput.text}
      </pre>
    </>
  );
}

export interface InlineTerminalDetailProps {
  command?: string | undefined;
  cwdLabel?: string | undefined;
  statusLabel?: string | undefined;
  running?: boolean;
  failed?: boolean;
  liveOutput?: LiveOutput | undefined;
  displayAnsi?: string | undefined;
  stdout?: string | undefined;
  stderr?: string | undefined;
  fallbackText?: string | undefined;
  placeholderText?: string | undefined;
  truncatedNotice?: string | undefined;
}

/**
 * 对话内嵌只读终端块（T-094 / ADR-0026 第 5 节）：
 * 与右侧 XtermViewport 共用 bg-terminal-bg / text-terminal-fg 与 13px/1.55 等宽字号，
 * 顶部以 Oh My Zsh 风格 `➜ <目录名> <command>` 与运行态/退出码收口，去 `terminal_exec`/`stdout:` 内部标签。
 */
export function InlineTerminalDetail({
  command,
  cwdLabel,
  statusLabel,
  running = false,
  failed = false,
  liveOutput,
  displayAnsi,
  stdout,
  stderr,
  fallbackText,
  placeholderText,
  truncatedNotice,
}: InlineTerminalDetailProps) {
  const hasDisplayAnsi = displayAnsi !== undefined && displayAnsi.length > 0;
  const hasParsedBody = stdout !== undefined || stderr !== undefined;
  const hasBody =
    liveOutput !== undefined ||
    hasDisplayAnsi ||
    hasParsedBody ||
    fallbackText !== undefined ||
    placeholderText !== undefined ||
    truncatedNotice !== undefined;

  return (
    <div className="flex min-w-0 flex-col">
      {(command !== undefined || running || statusLabel !== undefined) && (
        <div
          data-inline-terminal-header
          className={cn(
            "flex items-start justify-between gap-3 px-3 py-2",
            hasBody && "border-b border-hairline",
          )}
        >
          <div className="flex min-w-0 flex-1 items-baseline gap-1.5">
            <span
              aria-hidden
              className="inline-terminal-prompt-arrow shrink-0 font-semibold select-none"
            >
              ➜
            </span>
            {cwdLabel && (
              <span className="inline-terminal-prompt-cwd shrink-0 font-medium">{cwdLabel}</span>
            )}
            {command && (
              <code className="min-w-0 flex-1 break-all whitespace-pre-wrap text-terminal-fg">
                {command}
              </code>
            )}
          </div>
          {running ? (
            <span className="inline-flex shrink-0 items-center gap-1.5 pt-0.5 font-sans text-meta text-accent tabular-nums">
              <span
                aria-hidden
                className="size-1.5 shrink-0 rounded-full bg-accent dot-accent-halo animate-breathe"
              />
              <span>运行中</span>
            </span>
          ) : (
            statusLabel && (
              <span
                data-inline-terminal-status
                className={cn(
                  "shrink-0 pt-0.5 font-sans text-meta tabular-nums",
                  failed ? "font-medium text-danger" : "text-fg-secondary",
                )}
              >
                {statusLabel}
              </span>
            )
          )}
        </div>
      )}

      {hasBody && (
        <div className="px-3 py-2">
          {liveOutput ? (
            <TerminalLiveOutput liveOutput={liveOutput} running={running} variant="terminal" />
          ) : hasDisplayAnsi ? (
            <pre
              data-terminal-output
              className="m-0 max-h-60 overflow-auto font-mono text-code break-words whitespace-pre-wrap text-terminal-fg"
            >
              <AnsiText text={displayAnsi} />
            </pre>
          ) : hasParsedBody ? (
            <pre
              data-terminal-output
              className="m-0 max-h-60 overflow-auto font-mono text-code break-words whitespace-pre-wrap text-terminal-fg"
            >
              {stdout !== undefined && <AnsiText text={stdout} />}
              {stdout !== undefined && stderr !== undefined && "\n"}
              {stderr !== undefined && (
                <span className="text-danger">
                  <AnsiText text={stderr} />
                </span>
              )}
            </pre>
          ) : fallbackText !== undefined ? (
            <pre
              data-terminal-output
              className="m-0 max-h-60 overflow-auto font-mono text-code break-words whitespace-pre-wrap text-terminal-fg"
            >
              <AnsiText text={fallbackText} />
            </pre>
          ) : placeholderText !== undefined ? (
            <p className="m-0 font-sans text-meta text-fg-secondary">{placeholderText}</p>
          ) : null}
          {truncatedNotice && (
            <p className="mt-1.5 font-sans text-meta text-fg-secondary">{truncatedNotice}</p>
          )}
        </div>
      )}
    </div>
  );
}
