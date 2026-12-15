// 只读详情与结构化输出子视图（read / write / grep / terminals）：从 tool-presenters.tsx 拆分出保持单文件内聚（T-096）。
import ImageOff from "~icons/lucide/image-off";
import { Fragment, useState, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { attachmentUrl } from "@/services/chat";
import type { StructuredDiffHunk } from "@/shared/structured-diff";

import { useAttachmentUi } from "../attachments/use-composer-attachments";
import { CodeSurface, ToolDetailFrame } from "./code-surface";
import { ResponsiveDiffView } from "./responsive-diff-view";
import type {
  ParsedGrepOutput,
  ParsedReadImage,
  ParsedTerminalsOutput,
} from "./tool-output-parsers";
import { parseReadTextOutput } from "./tool-output-parsers";

const WRITE_PREVIEW_LINES = 40;

function ToolImageDetail({
  image,
  path,
}: {
  image: ParsedReadImage;
  path: string | undefined;
}) {
  const { openLightbox } = useAttachmentUi();
  const label = path ?? "读取的图片";
  const url = attachmentUrl(image.sha256, image.mediaType);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const showImage = url !== null && failedUrl !== url;

  return (
    <ToolDetailFrame headerLabel={label}>
      <div className="px-3 py-2">
        {showImage ? (
          <button
            type="button"
            aria-label={`查看${label}`}
            title={label}
            onClick={() =>
              openLightbox({
                url,
                title: label,
                alt: label,
                source: { kind: "blob_ref", sha256: image.sha256 },
                ...(path ? { suggestedName: path } : {}),
              })
            }
            className="block max-w-full overflow-hidden rounded-xs focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
          >
            <img
              src={url}
              alt={label}
              loading="lazy"
              onError={() => setFailedUrl(url)}
              className="max-h-60 w-auto max-w-full object-contain"
            />
          </button>
        ) : (
          <div className="flex items-center gap-2 text-ui text-fg-secondary">
            <ImageOff size={15} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-tertiary" />
            <span>图片不可用</span>
          </div>
        )}
      </div>
    </ToolDetailFrame>
  );
}

export function FramedTextDetail({
  text,
  headerLabel,
  headerMeta,
  copyText,
}: {
  text: string;
  headerLabel?: string | undefined;
  headerMeta?: string | undefined;
  copyText?: string | undefined;
}) {
  return (
    <ToolDetailFrame headerLabel={headerLabel} headerMeta={headerMeta} copyText={copyText}>
      <p className="whitespace-pre-wrap wrap-anywhere px-3 py-2 text-fg-secondary">{text}</p>
    </ToolDetailFrame>
  );
}

export function ReadDetailView({
  path,
  raw,
  placeholder,
  image,
}: {
  path: string | undefined;
  raw: string | undefined;
  placeholder: string;
  image: ParsedReadImage | null;
}) {
  if (image) {
    return <ToolImageDetail image={image} path={path} />;
  }
  if (raw === undefined) {
    return <FramedTextDetail text={placeholder} headerLabel={path} />;
  }
  const parsed = parseReadTextOutput(raw);
  if (parsed.kind === "empty") {
    return <FramedTextDetail text="空文件" headerLabel={path} />;
  }
  if (parsed.kind === "code") {
    return (
      <CodeSurface
        code={parsed.code}
        languageHint={path}
        lineNumbers={parsed.lineNumbers}
        headerLabel={path}
        headerMeta={`第 ${parsed.startLine}–${parsed.endLine} 行`}
        copyText={parsed.code}
        footerNotice={parsed.truncatedNotice}
      />
    );
  }
  return <FramedTextDetail text={parsed.text} headerLabel={path} copyText={parsed.text} />;
}

export function WriteDetailView({
  path,
  content,
  hunks,
  statusSummary,
}: {
  path: string | undefined;
  content: unknown;
  hunks: StructuredDiffHunk[] | null;
  statusSummary: string;
}) {
  if (hunks && hunks.length > 0) {
    return (
      <ResponsiveDiffView
        hunks={hunks}
        filePath={path}
        statusText={statusSummary}
        copyText={typeof content === "string" ? content : undefined}
      />
    );
  }
  if (typeof content === "string" && content.length > 0) {
    const lines = content.split(/\r?\n/);
    // 结尾换行不算一行剩余内容。
    if (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
    const rest = lines.length - WRITE_PREVIEW_LINES;
    return (
      <CodeSurface
        code={lines.slice(0, WRITE_PREVIEW_LINES).join("\n")}
        languageHint={path}
        headerLabel={path}
        headerMeta={statusSummary || "写入内容"}
        copyText={content}
        footerNotice={rest > 0 ? `… 另有 ${rest} 行` : undefined}
      />
    );
  }
  return <FramedTextDetail text={statusSummary || "无输出"} headerLabel={path} />;
}

function HighlightedMatchLine({
  text,
  pattern,
  literal,
  ignoreCase,
}: {
  text: string;
  pattern: string | undefined;
  literal: boolean;
  ignoreCase: boolean;
}) {
  if (!pattern) return <>{text}</>;
  let re: RegExp;
  try {
    const source = literal ? pattern.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") : pattern;
    re = new RegExp(source, ignoreCase ? "gi" : "g");
  } catch {
    return <>{text}</>;
  }

  const parts: ReactNode[] = [];
  let last = 0;
  let count = 0;
  for (const m of text.matchAll(re)) {
    if (m[0].length === 0 || count >= 20) break;
    const idx = m.index ?? 0;
    if (idx > last) {
      parts.push(<Fragment key={`t-${last}`}>{text.slice(last, idx)}</Fragment>);
    }
    parts.push(
      <span key={`m-${idx}`} className="rounded-xs bg-fill-selected px-0.5 font-medium text-fg">
        {m[0]}
      </span>,
    );
    last = idx + m[0].length;
    count += 1;
  }
  if (last === 0) return <>{text}</>;
  if (last < text.length) {
    parts.push(<Fragment key={`t-${last}`}>{text.slice(last)}</Fragment>);
  }
  return <>{parts}</>;
}

export function GrepDetailView({
  parsed,
  raw,
  headerLabel,
  pattern,
  literal,
  ignoreCase,
}: {
  parsed: ParsedGrepOutput;
  raw: string;
  headerLabel: string;
  pattern: string | undefined;
  literal: boolean;
  ignoreCase: boolean;
}) {
  if (parsed.kind === "empty") {
    return <FramedTextDetail text="未找到匹配项" headerLabel={headerLabel} />;
  }
  if (parsed.kind === "content") {
    const totalHits = parsed.groups.reduce(
      (sum, group) => sum + group.entries.filter((entry) => !entry.isContext).length,
      0,
    );
    return (
      <ToolDetailFrame
        headerLabel={headerLabel}
        headerMeta={`${parsed.groups.length} 个文件 · ${totalHits} 处匹配`}
        copyText={raw}
      >
        <div className="divide-y divide-hairline font-mono text-code">
          {parsed.groups.map((group) => (
            <div key={group.filePath} className="px-3 py-2">
              <p className="mb-1 truncate font-mono text-meta font-medium text-fg">
                {group.filePath}
              </p>
              <div className="space-y-0.5">
                {group.entries.map((entry, idx) => (
                  <div key={`${entry.lineNo}-${idx}`} className="flex min-w-0 items-start gap-2">
                    <span className="w-10 shrink-0 select-none text-right font-mono text-meta text-fg-secondary tabular-nums">
                      L{entry.lineNo}
                    </span>
                    <code
                      className={cn(
                        "min-w-0 flex-1 whitespace-pre-wrap wrap-anywhere",
                        entry.isContext ? "text-fg-secondary" : "text-fg",
                      )}
                    >
                      <HighlightedMatchLine
                        text={entry.text}
                        pattern={pattern}
                        literal={literal}
                        ignoreCase={ignoreCase}
                      />
                    </code>
                  </div>
                ))}
              </div>
            </div>
          ))}
          {parsed.truncatedNotice && (
            <p className="px-3 py-1.5 font-sans text-meta text-fg-secondary">
              {parsed.truncatedNotice}
            </p>
          )}
        </div>
      </ToolDetailFrame>
    );
  }
  if (parsed.kind === "count") {
    return (
      <ToolDetailFrame
        headerLabel={headerLabel}
        headerMeta={`${parsed.items.length} 个文件`}
        copyText={raw}
      >
        <div className="divide-y divide-hairline px-3 py-1 font-mono text-code">
          {parsed.items.map((item) => (
            <div key={item.filePath} className="flex items-center justify-between gap-3 py-1">
              <span className="min-w-0 truncate text-fg">{item.filePath}</span>
              <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
                {item.count} 处
              </span>
            </div>
          ))}
          {parsed.truncatedNotice && (
            <p className="py-1.5 font-sans text-meta text-fg-secondary">
              {parsed.truncatedNotice}
            </p>
          )}
        </div>
      </ToolDetailFrame>
    );
  }
  if (parsed.kind === "files") {
    return (
      <ToolDetailFrame
        headerLabel={headerLabel}
        headerMeta={`${parsed.files.length} 个文件`}
        copyText={raw}
      >
        <div className="px-3 py-2 font-mono text-code text-fg">
          {parsed.files.map((file) => (
            <div key={file} className="truncate py-0.5">
              {file}
            </div>
          ))}
          {parsed.truncatedNotice && (
            <p className="mt-1 font-sans text-meta text-fg-secondary">{parsed.truncatedNotice}</p>
          )}
        </div>
      </ToolDetailFrame>
    );
  }
  return <FramedTextDetail text={parsed.text} headerLabel={headerLabel} copyText={raw} />;
}

export function TerminalsDetailView({
  parsed,
  raw,
  tid,
}: {
  parsed: ParsedTerminalsOutput;
  raw: string;
  tid: string | undefined;
}) {
  if (parsed.kind === "empty") {
    return <FramedTextDetail text="暂无已打开终端" headerLabel="用户终端列表" />;
  }
  if (parsed.kind === "list") {
    return (
      <ToolDetailFrame
        headerLabel="用户终端列表"
        headerMeta={`${parsed.rows.length} 个会话`}
        copyText={raw}
      >
        <div className="divide-y divide-hairline px-3 py-1 font-mono text-code">
          {parsed.rows.map((row) => (
            <div
              key={row.terminalId}
              className="flex min-w-0 flex-wrap items-baseline justify-between gap-2 py-1.5"
            >
              <div className="flex min-w-0 items-baseline gap-2">
                <span className="shrink-0 font-medium text-fg">{row.terminalId}</span>
                <span className="shrink-0 text-meta text-fg-secondary">{row.shell}</span>
                <span className="shrink-0 text-meta text-fg-secondary">{row.state}</span>
                {row.flags && <span className="shrink-0 text-meta text-warning">{row.flags}</span>}
              </div>
              <span className="min-w-0 truncate text-meta text-fg-secondary">{row.cwd}</span>
            </div>
          ))}
          {parsed.truncatedNotice && (
            <p className="py-1.5 font-sans text-meta text-fg-secondary">
              {parsed.truncatedNotice}
            </p>
          )}
        </div>
      </ToolDetailFrame>
    );
  }
  if (parsed.kind === "detail") {
    return (
      <ToolDetailFrame
        headerLabel={tid ?? "终端输出"}
        headerMeta={parsed.header || undefined}
        copyText={parsed.body || undefined}
      >
        <div className="px-3 py-2">
          <pre className="whitespace-pre-wrap wrap-anywhere font-mono text-code text-fg">
            {parsed.body === "" ? "无输出" : parsed.body}
          </pre>
          {parsed.truncatedNotice && (
            <p className="mt-1.5 font-sans text-meta text-fg-secondary">
              {parsed.truncatedNotice}
            </p>
          )}
        </div>
      </ToolDetailFrame>
    );
  }
  return (
    <FramedTextDetail
      text={parsed.text}
      headerLabel={tid ? `终端 ${tid}` : "用户终端列表"}
      copyText={raw}
    />
  );
}
