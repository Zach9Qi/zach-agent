// 只读详情与结构化输出子视图（read / write / grep / terminals）：从 tool-presenters.tsx 拆分出保持单文件内聚（T-096）。
import { Image as ImageIcon, ImageOff } from "lucide-react";
import { Fragment, useEffect, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import type { StructuredDiffHunk } from "@/shared/structured-diff";

import { formatAttachmentBytes } from "../attachments/image-attachments";
import { useAttachmentUi } from "../attachments/use-composer-attachments";
import { CodeSurface, ToolDetailFrame } from "./code-surface";
import { useDetailOpen } from "./detail-open-context";
import { ResponsiveDiffView } from "./responsive-diff-view";
import type {
  ParsedGrepOutput,
  ParsedReadImage,
  ParsedTerminalsOutput,
} from "./tool-output-parsers";
import { parseReadTextOutput } from "./tool-output-parsers";

const WRITE_PREVIEW_LINES = 40;
const SAFE_RASTER_DATA_URL_RE = /^data:image\/(?:png|jpeg|webp|gif);base64,/i;

function formatReadImageMeta(image: ParsedReadImage): string {
  return `${image.mediaType} · ${image.width} × ${image.height} · ${formatAttachmentBytes(image.byteSize)}`;
}

function ToolAttachmentPreview({
  image,
  path,
}: {
  image: Extract<ParsedReadImage, { kind: "attachment" }>;
  path: string | undefined;
}) {
  const { ensureAttachmentData, getCachedDataUrl } = useAttachmentUi();
  const detailOpen = useDetailOpen();
  useEffect(() => {
    // 收折状态不预拉取：会话打开时整条时间轴的工具图不应各自触发 get_attachment_data。
    if (detailOpen) ensureAttachmentData({ id: image.attachmentId });
  }, [detailOpen, ensureAttachmentData, image.attachmentId]);

  const cached = getCachedDataUrl({ id: image.attachmentId });
  const safeDataUrl =
    cached.status === "active" && cached.dataUrl && SAFE_RASTER_DATA_URL_RE.test(cached.dataUrl)
      ? cached.dataUrl
      : null;
  const label = path ?? image.sourceLabel ?? "读取的图片";

  return (
    <ToolDetailFrame headerLabel={label} headerMeta={formatReadImageMeta(image)}>
      <div className="px-3 py-2">
        {safeDataUrl ? (
          <img
            src={safeDataUrl}
            alt={label}
            className="max-h-60 w-auto max-w-full rounded-xs object-contain"
          />
        ) : (
          <div className="flex items-center gap-2 text-ui text-fg-secondary">
            {cached.status === "loading" ? (
              <>
                <ImageIcon size={15} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-tertiary" />
                <span>正在加载图片…</span>
              </>
            ) : cached.status === "error" ? (
              <>
                <ImageOff size={15} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-tertiary" />
                <span>本地图片加载失败</span>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => ensureAttachmentData({ id: image.attachmentId })}
                >
                  重试
                </Button>
              </>
            ) : (
              <>
                <ImageOff size={15} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-tertiary" />
                <span>本地图片已清理或缺失</span>
              </>
            )}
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
  if (image?.kind === "attachment") {
    return <ToolAttachmentPreview image={image} path={path} />;
  }
  if (image?.kind === "local_file") {
    return (
      <ToolDetailFrame
        headerLabel={path ?? image.displayPath}
        headerMeta={formatReadImageMeta(image)}
      >
        <div className="flex items-center gap-2.5 px-3 py-2">
          <ImageIcon size={16} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-tertiary" />
          <div className="min-w-0">
            <p className="truncate font-mono text-ui text-fg">{image.displayPath}</p>
            <p className="text-meta text-fg-secondary">工作区本地原图（运行期直读送模，不复制入库）</p>
          </div>
        </div>
      </ToolDetailFrame>
    );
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
