import { Fragment, type ReactNode } from "react";

const INLINE_CODE_RE = /`([^`]+)`/g;

/** 渲染包含反引号行内代码的说明文案（用于审批原因与记住规则标签）。 */
export function InlineCodeText({ text }: { text: string }) {
  const parts: ReactNode[] = [];
  let lastIndex = 0;
  for (const match of text.matchAll(INLINE_CODE_RE)) {
    const start = match.index ?? 0;
    if (start > lastIndex) {
      parts.push(<Fragment key={`t-${lastIndex}`}>{text.slice(lastIndex, start)}</Fragment>);
    }
    parts.push(
      <code key={`c-${start}`} className="rounded-xs bg-surface-subtle px-1 font-mono text-fg">
        {match[1]}
      </code>,
    );
    lastIndex = start + match[0].length;
  }
  if (lastIndex === 0) return <>{text}</>;
  if (lastIndex < text.length) {
    parts.push(<Fragment key={`t-${lastIndex}`}>{text.slice(lastIndex)}</Fragment>);
  }
  return <>{parts}</>;
}
