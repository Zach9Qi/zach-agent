// 对齐 InlineTerminalDetail 风格的非终端详情壳与语法高亮代码视图组件（T-096）。
import Check from "~icons/lucide/check";
import Copy from "~icons/lucide/copy";
import { useMemo, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { HighlightedTokenSpans } from "@/lib/code-highlight/HighlightedCode";
import { highlightCodeToLineRuns } from "@/lib/code-highlight/highlight-lines";
import { useCopyFeedback } from "@/lib/ui/use-copy-feedback";

export function CopyActionButton({
  text,
  label = "复制",
  copiedLabel = "已复制",
}: {
  text: string;
  label?: string;
  copiedLabel?: string;
}) {
  const { copied, copy } = useCopyFeedback();
  return (
    <button
      type="button"
      aria-label={copied ? copiedLabel : label}
      title={copied ? copiedLabel : label}
      onClick={() => void copy(text)}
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
  );
}

/**
 * 统一顶栏 + 滚动视口详情框：与 InlineTerminalDetail 对齐的单层语义容器 + 发丝分隔顶栏，零框套框。
 */
export function ToolDetailFrame({
  headerLabel,
  headerMeta,
  headerActions,
  copyText,
  copyLabel = "复制内容",
  maxHeightClassName = "max-h-72",
  framed = true,
  children,
}: {
  headerLabel?: string | undefined;
  headerMeta?: string | undefined;
  headerActions?: ReactNode | undefined;
  copyText?: string | undefined;
  copyLabel?: string | undefined;
  maxHeightClassName?: string | undefined;
  framed?: boolean | undefined;
  children: ReactNode;
}) {
  const hasHeader = Boolean(headerLabel || headerMeta || headerActions || copyText !== undefined);
  return (
    <div
      data-tool-detail-frame
      className={cn("min-w-0 font-mono text-code text-fg", framed && "flex flex-col")}
    >
      {hasHeader && (
        <div
          data-tool-detail-header
          className="flex min-w-0 shrink-0 items-center justify-between gap-2 border-b border-hairline px-3 py-1.5"
        >
          <div className="flex min-w-0 flex-1 items-baseline gap-2">
            {headerLabel && (
              <span className="truncate font-mono text-meta font-medium text-fg">
                {headerLabel}
              </span>
            )}
            {headerMeta && (
              <span className="truncate font-sans text-meta text-fg-secondary">
                {headerMeta}
              </span>
            )}
          </div>
          {(headerActions || copyText !== undefined) && (
            <div className="flex shrink-0 items-center gap-1">
              {headerActions}
              {copyText !== undefined && (
                <CopyActionButton text={copyText} label={copyLabel} copiedLabel="已复制" />
              )}
            </div>
          )}
        </div>
      )}
      <div
        data-tool-detail-viewport
        className={cn("min-h-0 min-w-0 flex-1 overflow-y-auto overflow-x-hidden", maxHeightClassName)}
      >
        {children}
      </div>
    </div>
  );
}

/**
 * 语法高亮等宽代码块（支持可选右侧对齐行号槽、软折行零溢出、大文件自动熔断与顶部复制）。
 */
export function CodeSurface({
  code,
  languageHint,
  lineNumbers,
  startLineNo = 1,
  showLineNumbers = true,
  headerLabel,
  headerMeta,
  copyText,
  copyLabel = "复制代码",
  footerNotice,
  maxHeightClassName = "max-h-72",
  framed = true,
}: {
  code: string;
  languageHint?: string | null | undefined;
  lineNumbers?: readonly number[] | undefined;
  startLineNo?: number | undefined;
  showLineNumbers?: boolean | undefined;
  headerLabel?: string | undefined;
  headerMeta?: string | undefined;
  copyText?: string | undefined;
  copyLabel?: string | undefined;
  footerNotice?: string | undefined;
  maxHeightClassName?: string | undefined;
  framed?: boolean | undefined;
}) {
  const lineRuns = useMemo(
    () => highlightCodeToLineRuns(code, languageHint),
    [code, languageHint],
  );

  return (
    <ToolDetailFrame
      headerLabel={headerLabel}
      headerMeta={headerMeta}
      copyText={copyText ?? (framed ? code : undefined)}
      copyLabel={copyLabel}
      maxHeightClassName={maxHeightClassName}
      framed={framed}
    >
      <div className="code-syntax min-w-0 px-3 py-2 font-mono text-code text-fg">
        {lineRuns.map((tokens, idx) => {
          const lineNo = lineNumbers?.[idx] ?? startLineNo + idx;
          return (
            <div key={idx} className="flex min-w-0 items-start gap-2.5 text-code">
              {showLineNumbers && (
                <span
                  data-code-line-no
                  className="w-9 shrink-0 select-none text-right font-mono text-meta text-fg-secondary tabular-nums"
                >
                  {lineNo}
                </span>
              )}
              <code className="min-w-0 flex-1 whitespace-pre-wrap wrap-anywhere">
                <HighlightedTokenSpans tokens={tokens} />
                {tokens.length === 0 && "\n"}
              </code>
            </div>
          );
        })}
        {footerNotice && (
          <p className="mt-1.5 font-sans text-meta text-fg-secondary">{footerNotice}</p>
        )}
      </div>
    </ToolDetailFrame>
  );
}
