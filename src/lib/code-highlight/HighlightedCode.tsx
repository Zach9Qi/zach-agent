// 纯 React AST 语法高亮行渲染组件（零 innerHTML、零内联 style，T-096）。
import { Fragment, useMemo } from "react";

import { cn } from "@/lib/cn";

import { highlightCodeToLineRuns, type HighlightToken } from "./highlight-lines";

export function HighlightedTokenSpans({
  tokens,
  emptyFallback,
}: {
  tokens: readonly HighlightToken[];
  emptyFallback?: string;
}) {
  if (tokens.length === 0) {
    return emptyFallback ? <>{emptyFallback}</> : null;
  }
  return (
    <>
      {tokens.map((tok, idx) =>
        tok.classes && tok.classes.length > 0 ? (
          <span key={idx} className={cn(...tok.classes)}>
            {tok.text}
          </span>
        ) : (
          <Fragment key={idx}>{tok.text}</Fragment>
        ),
      )}
    </>
  );
}

/**
 * 将一段完整源码按行拆分为严格对齐的 React 行片段，供 Markdown 代码块等逐行无行号块复用。
 */
export function HighlightedCodeLines({
  code,
  languageHint,
}: {
  code: string;
  languageHint?: string | null | undefined;
}) {
  const lineRuns = useMemo(
    () => highlightCodeToLineRuns(code, languageHint),
    [code, languageHint],
  );

  return (
    <>
      {lineRuns.map((tokens, idx) => (
        <Fragment key={idx}>
          {idx > 0 && "\n"}
          <HighlightedTokenSpans tokens={tokens} />
        </Fragment>
      ))}
    </>
  );
}
