// 响应式 Diff 视图（@container <640px 单栏 Unified ↔ >=640px 双栏 Side-by-Side Split，T-096）。
import Columns2 from "~icons/lucide/columns-2";
import Rows2 from "~icons/lucide/rows-2";
import { Fragment, useMemo, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import {
  highlightCodeToLineRuns,
  mergeLineTokensWithDiff,
  type HighlightToken,
} from "@/lib/code-highlight/highlight-lines";
import {
  annotateUnifiedDiffRows,
  pairDiffLinesToSplitRows,
  type DiffLine,
  type InlineDiffSegment,
  type SplitDiffRow,
  type UnifiedDiffRow,
} from "@/lib/line-diff";

import { CopyActionButton } from "./code-surface";

export interface DiffHunkInput {
  oldStart: number;
  newStart: number;
  lines: readonly DiffLine[];
  label?: string | undefined;
  hideLineNumbers?: boolean | undefined;
}

export type DiffViewMode = "auto" | "split" | "unified";

interface HighlightedUnifiedHunk {
  label?: string | undefined;
  hideLineNumbers?: boolean | undefined;
  rows: (UnifiedDiffRow & { tokens: readonly HighlightToken[] })[];
}

interface HighlightedSplitHunk {
  label?: string | undefined;
  hideLineNumbers?: boolean | undefined;
  rows: {
    left: (NonNullable<SplitDiffRow["left"]> & { tokens: readonly HighlightToken[] }) | null;
    right: (NonNullable<SplitDiffRow["right"]> & { tokens: readonly HighlightToken[] }) | null;
  }[];
}

function buildHighlightedHunks(
  hunks: readonly DiffHunkInput[],
  languageHint?: string | null,
): { unified: HighlightedUnifiedHunk[]; split: HighlightedSplitHunk[]; added: number; removed: number } {
  const oldStream: string[] = [];
  const newStream: string[] = [];
  let added = 0;
  let removed = 0;

  for (const hunk of hunks) {
    for (const line of hunk.lines) {
      if (line.kind === "same") {
        oldStream.push(line.text);
        newStream.push(line.text);
      } else if (line.kind === "del") {
        oldStream.push(line.text);
        removed += 1;
      } else {
        newStream.push(line.text);
        added += 1;
      }
    }
  }

  const oldTokenLines = oldStream.length > 0 ? highlightCodeToLineRuns(oldStream.join("\n"), languageHint) : [];
  const newTokenLines = newStream.length > 0 ? highlightCodeToLineRuns(newStream.join("\n"), languageHint) : [];

  let oldCursor = 0;
  let newCursor = 0;
  const unified: HighlightedUnifiedHunk[] = [];
  const split: HighlightedSplitHunk[] = [];

  for (const hunk of hunks) {
    const unifiedRaw = annotateUnifiedDiffRows(hunk.lines, hunk.oldStart, hunk.newStart);
    const splitRaw = pairDiffLinesToSplitRows(hunk.lines, hunk.oldStart, hunk.newStart);

    // 按出现顺序把流式高亮行映射回同 Hunk 的旧/新行（Unified 与 Split 共用同一份消费计数）。
    const hunkOldTokens: (readonly HighlightToken[])[] = [];
    const hunkNewTokens: (readonly HighlightToken[])[] = [];
    for (const line of hunk.lines) {
      if (line.kind === "same") {
        hunkOldTokens.push(oldTokenLines[oldCursor++] ?? []);
        hunkNewTokens.push(newTokenLines[newCursor++] ?? []);
      } else if (line.kind === "del") {
        hunkOldTokens.push(oldTokenLines[oldCursor++] ?? []);
      } else {
        hunkNewTokens.push(newTokenLines[newCursor++] ?? []);
      }
    }

    let uOldIdx = 0;
    let uNewIdx = 0;
    const unifiedRows = unifiedRaw.map((row) => {
      if (row.kind === "same") {
        const tokens = hunkNewTokens[uNewIdx] ?? [];
        uOldIdx += 1;
        uNewIdx += 1;
        return { ...row, tokens };
      }
      if (row.kind === "del") {
        const tokens = hunkOldTokens[uOldIdx] ?? [];
        uOldIdx += 1;
        return { ...row, tokens };
      }
      const tokens = hunkNewTokens[uNewIdx] ?? [];
      uNewIdx += 1;
      return { ...row, tokens };
    });

    let sOldIdx = 0;
    let sNewIdx = 0;
    const splitRows = splitRaw.map((row) => {
      const left = row.left
        ? { ...row.left, tokens: hunkOldTokens[sOldIdx++] ?? [] }
        : null;
      const right = row.right
        ? { ...row.right, tokens: hunkNewTokens[sNewIdx++] ?? [] }
        : null;
      return { left, right };
    });

    unified.push({
      ...(hunk.label ? { label: hunk.label } : {}),
      ...(hunk.hideLineNumbers ? { hideLineNumbers: true } : {}),
      rows: unifiedRows,
    });
    split.push({
      ...(hunk.label ? { label: hunk.label } : {}),
      ...(hunk.hideLineNumbers ? { hideLineNumbers: true } : {}),
      rows: splitRows,
    });
  }

  return { unified, split, added, removed };
}

function MergedDiffCode({
  text,
  tokens,
  inlineSegments,
  kind,
}: {
  text: string;
  tokens: readonly HighlightToken[];
  inlineSegments?: readonly InlineDiffSegment[] | undefined;
  kind: "same" | "del" | "add";
}) {
  const merged = useMemo(
    () => mergeLineTokensWithDiff(text, tokens, inlineSegments),
    [text, tokens, inlineSegments],
  );
  if (merged.length === 0) {
    return <>{"\n"}</>;
  }
  const inlineClass = kind === "del" ? "diff-inline-del" : "diff-inline-add";
  return (
    <>
      {merged.map((seg, idx) =>
        seg.classes?.length || seg.changed ? (
          <span key={idx} className={cn(seg.classes, seg.changed && inlineClass)}>
            {seg.text}
          </span>
        ) : (
          <Fragment key={idx}>{seg.text}</Fragment>
        ),
      )}
    </>
  );
}

const DIFF_ROW_BG: Record<"same" | "del" | "add", string> = {
  same: "text-fg",
  del: "bg-danger-soft text-fg",
  add: "bg-success-soft text-fg",
};

const DIFF_MARKER_CLASS: Record<"same" | "del" | "add", string> = {
  same: "text-fg-secondary",
  del: "text-danger",
  add: "text-success",
};

const DIFF_MARKER_TEXT: Record<"same" | "del" | "add", string> = {
  same: "  ",
  del: "- ",
  add: "+ ",
};

function UnifiedHunks({ hunks }: { hunks: readonly HighlightedUnifiedHunk[] }) {
  return (
    <div className="min-w-0 py-1 font-mono text-code">
      {hunks.map((hunk, hunkIdx) => (
        <div key={hunkIdx} className={hunkIdx > 0 ? "mt-1.5 border-t border-hairline pt-1.5" : undefined}>
          {hunk.label && (
            <p className="px-2.5 pb-1 font-sans text-meta text-fg-secondary">{hunk.label}</p>
          )}
          {hunk.rows.map((row, rowIdx) => (
            <div
              key={rowIdx}
              data-diff-line={row.kind}
              className={cn("flex min-w-0 items-start gap-1.5 px-2.5 py-0.5", DIFF_ROW_BG[row.kind])}
            >
              {!hunk.hideLineNumbers && (
                <>
                  <span className="w-8 shrink-0 select-none text-right font-mono text-meta text-fg-secondary tabular-nums">
                    {row.oldLineNo ?? ""}
                  </span>
                  <span className="w-8 shrink-0 select-none text-right font-mono text-meta text-fg-secondary tabular-nums">
                    {row.newLineNo ?? ""}
                  </span>
                </>
              )}
              <span className={cn("w-4 shrink-0 select-none whitespace-pre", DIFF_MARKER_CLASS[row.kind])}>
                {DIFF_MARKER_TEXT[row.kind]}
              </span>
              <code className="min-w-0 flex-1 whitespace-pre-wrap wrap-anywhere">
                <MergedDiffCode
                  text={row.text}
                  tokens={row.tokens}
                  inlineSegments={row.inlineSegments}
                  kind={row.kind}
                />
              </code>
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}

function SplitDiffCellView({
  cell,
  side,
  hideLineNumbers,
}: {
  cell: HighlightedSplitHunk["rows"][number]["left"];
  side: "left" | "right";
  hideLineNumbers?: boolean | undefined;
}) {
  const borderClass = side === "left" ? "border-r border-hairline" : "";
  if (!cell) {
    return <div data-diff-empty-slot className={cn("bg-fill-hover", borderClass)} aria-hidden />;
  }
  return (
    <div
      data-diff-line={cell.kind}
      className={cn("flex min-w-0 items-start gap-1.5 px-2 py-0.5", borderClass, DIFF_ROW_BG[cell.kind])}
    >
      {!hideLineNumbers && (
        <span className="w-8 shrink-0 select-none text-right font-mono text-meta text-fg-secondary tabular-nums">
          {cell.lineNo}
        </span>
      )}
      <span className={cn("w-4 shrink-0 select-none whitespace-pre", DIFF_MARKER_CLASS[cell.kind])}>
        {DIFF_MARKER_TEXT[cell.kind]}
      </span>
      <code className="min-w-0 flex-1 whitespace-pre-wrap wrap-anywhere">
        <MergedDiffCode
          text={cell.text}
          tokens={cell.tokens}
          inlineSegments={cell.inlineSegments}
          kind={cell.kind}
        />
      </code>
    </div>
  );
}

function SplitHunks({ hunks }: { hunks: readonly HighlightedSplitHunk[] }) {
  return (
    <div className="min-w-0 py-1 font-mono text-code">
      {hunks.map((hunk, hunkIdx) => (
        <div key={hunkIdx} className={hunkIdx > 0 ? "mt-1.5 border-t border-hairline pt-1.5" : undefined}>
          {hunk.label && (
            <p className="px-2.5 pb-1 font-sans text-meta text-fg-secondary">{hunk.label}</p>
          )}
          {hunk.rows.map((row, rowIdx) => (
            <div key={rowIdx} className="grid min-w-0 grid-cols-2">
              <SplitDiffCellView cell={row.left} side="left" hideLineNumbers={hunk.hideLineNumbers} />
              <SplitDiffCellView cell={row.right} side="right" hideLineNumbers={hunk.hideLineNumbers} />
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}

function DiffToggleButton({
  viewMode,
  onToggle,
}: {
  viewMode: DiffViewMode;
  onToggle: () => void;
}) {
  const iconBtnClass = cn(
    "-my-0.5 inline-flex size-6 shrink-0 items-center justify-center rounded-xs transition-colors duration-140 ease-apple",
    "text-fg-secondary hover:bg-fill-hover hover:text-fg focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
  );
  if (viewMode === "unified") {
    return (
      <button
        type="button"
        data-diff-layout-toggle
        aria-label="切换为双栏对比"
        title="切换为双栏对比"
        onClick={onToggle}
        className={iconBtnClass}
      >
        <Columns2 size={13} strokeWidth={1.6} aria-hidden />
      </button>
    );
  }
  if (viewMode === "split") {
    return (
      <button
        type="button"
        data-diff-layout-toggle
        aria-label="切换为单栏对比"
        title="切换为单栏对比"
        onClick={onToggle}
        className={iconBtnClass}
      >
        <Rows2 size={13} strokeWidth={1.6} aria-hidden />
      </button>
    );
  }
  return (
    <button
      type="button"
      data-diff-layout-toggle
      aria-label="切换单双栏对比"
      title="切换单双栏对比"
      onClick={onToggle}
      className={iconBtnClass}
    >
      <Columns2 size={13} strokeWidth={1.6} aria-hidden className="@[640px]:hidden" />
      <Rows2 size={13} strokeWidth={1.6} aria-hidden className="hidden @[640px]:block" />
    </button>
  );
}

/**
 * 响应式 Diff 视图：外层挂独立 @container，宽容器（>=640px）展示双栏 Side-by-Side Split，
 * 窄容器（<640px）自动切换为双行号单栏 Unified，并保留顶栏手动切换锁定开关。
 */
export function ResponsiveDiffView({
  hunks,
  filePath,
  headerLabel,
  statusText,
  copyText,
  showHeader = true,
  framed = true,
  maxHeightClassName = "max-h-72",
  defaultViewMode = "auto",
}: {
  hunks: readonly DiffHunkInput[];
  filePath?: string | undefined;
  headerLabel?: string | undefined;
  statusText?: string | undefined;
  copyText?: string | undefined;
  showHeader?: boolean | undefined;
  framed?: boolean | undefined;
  maxHeightClassName?: string | undefined;
  defaultViewMode?: DiffViewMode | undefined;
}) {
  const [viewMode, setViewMode] = useState<DiffViewMode>(defaultViewMode);
  const rootRef = useRef<HTMLDivElement | null>(null);

  const { unified, split, added, removed } = useMemo(
    () => buildHighlightedHunks(hunks, filePath),
    [hunks, filePath],
  );

  function handleToggle() {
    if (viewMode === "unified") {
      setViewMode("split");
      return;
    }
    if (viewMode === "split") {
      setViewMode("unified");
      return;
    }
    const width = rootRef.current?.clientWidth ?? 0;
    setViewMode(width > 0 && width < 640 ? "split" : "unified");
  }

  const label = headerLabel ?? filePath;

  return (
    <div
      ref={rootRef}
      data-responsive-diff
      data-diff-mode={viewMode}
      className={cn("@container min-w-0 font-mono text-code text-fg", framed && "flex max-h-72 flex-col")}
    >
      {showHeader && (
        <div
          data-tool-detail-header
          className="flex min-w-0 shrink-0 items-center justify-between gap-2 border-b border-hairline px-3 py-1.5"
        >
          <div className="flex min-w-0 flex-1 items-baseline gap-2">
            {label && <span className="truncate font-mono text-meta font-medium text-fg">{label}</span>}
            {(added > 0 || removed > 0) && (
              <span className="shrink-0 font-mono text-meta font-medium tabular-nums">
                {added > 0 && <span className="text-success">+{added}</span>}
                {added > 0 && removed > 0 && " "}
                {removed > 0 && <span className="text-danger">-{removed}</span>}
              </span>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <DiffToggleButton viewMode={viewMode} onToggle={handleToggle} />
            {copyText !== undefined && (
              <CopyActionButton text={copyText} label="复制变更" copiedLabel="已复制" />
            )}
          </div>
        </div>
      )}
      <div
        data-diff-viewport
        className={cn(
          "code-syntax min-w-0",
          maxHeightClassName === ""
            ? "overflow-visible"
            : cn("min-h-0 flex-1 overflow-y-auto overflow-x-hidden", maxHeightClassName),
        )}
      >
        {(viewMode === "auto" || viewMode === "unified") && (
          <div data-diff-layout="unified" className={viewMode === "auto" ? "block @[640px]:hidden" : undefined}>
            <UnifiedHunks hunks={unified} />
          </div>
        )}
        {(viewMode === "auto" || viewMode === "split") && (
          <div data-diff-layout="split" className={viewMode === "auto" ? "hidden @[640px]:block" : undefined}>
            <SplitHunks hunks={split} />
          </div>
        )}
        {statusText && (
          <p className="border-t border-hairline px-3 py-1.5 font-sans text-meta text-fg-secondary">
            {statusText}
          </p>
        )}
      </div>
    </div>
  );
}
