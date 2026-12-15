import Check from "~icons/lucide/check";
import Copy from "~icons/lucide/copy";
import Download from "~icons/lucide/download";
import ImageOff from "~icons/lucide/image-off";
import X from "~icons/lucide/x";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { attachmentUrl, copyImage, normalizeIpcError, saveImage } from "@/services/chat";
import { isTauriDesktop } from "@/services/window";
import type { SessionAttachmentDto } from "@/types/ipc-chat";
import type { PendingImageAttachment } from "@/types/ui-chat";

import { resolvePendingAttachmentUrl } from "./image-attachments";
import {
  AttachmentUiContext,
  useAttachmentUi,
  type AttachmentUiContextValue,
  type LightboxImage,
} from "./use-composer-attachments";

const IMAGE_COPY_RESET_MS = 1500;

function AttachmentLightbox({
  lightboxImage,
  isDesktop,
  onClose,
}: {
  lightboxImage: LightboxImage | null;
  isDesktop: boolean;
  onClose: () => void;
}) {
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const [pendingAction, setPendingAction] = useState<"copy" | "save" | null>(null);
  const [copied, setCopied] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const inFlightRef = useRef(false);
  const mountedRef = useRef(true);
  const copyTimerRef = useRef<number | null>(null);

  const clearCopyTimer = useCallback(() => {
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = null;
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      clearCopyTimer();
    };
  }, [clearCopyTimer]);

  const hasFailed = lightboxImage !== null && failedUrl === lightboxImage.url;
  const source = lightboxImage?.source;
  const unavailable = !isDesktop || source === undefined || hasFailed;
  const actionsDisabled = unavailable || pendingAction !== null;

  async function handleCopy() {
    if (unavailable || !source || inFlightRef.current) return;
    inFlightRef.current = true;
    setPendingAction("copy");
    setActionError(null);
    try {
      await copyImage({ source });
      if (!mountedRef.current) return;
      setCopied(true);
      clearCopyTimer();
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null;
        if (mountedRef.current) {
          setCopied(false);
        }
      }, IMAGE_COPY_RESET_MS);
    } catch (error) {
      if (!mountedRef.current) return;
      clearCopyTimer();
      setCopied(false);
      setActionError(normalizeIpcError(error).message);
    } finally {
      inFlightRef.current = false;
      if (mountedRef.current) {
        setPendingAction(null);
      }
    }
  }

  async function handleSave() {
    if (unavailable || !source || inFlightRef.current) return;
    inFlightRef.current = true;
    setPendingAction("save");
    setActionError(null);
    try {
      const suggestedName = lightboxImage?.suggestedName?.trim();
      await saveImage({
        source,
        ...(suggestedName ? { suggestedName } : {}),
      });
    } catch (error) {
      if (!mountedRef.current) return;
      setActionError(normalizeIpcError(error).message);
    } finally {
      inFlightRef.current = false;
      if (mountedRef.current) {
        setPendingAction(null);
      }
    }
  }

  const copyTitle = !isDesktop
    ? "仅桌面应用支持复制图片"
    : hasFailed || source === undefined
      ? "图片不可用"
      : pendingAction === "copy"
        ? "正在复制图片"
        : copied
          ? "已复制"
          : "复制图片";
  const saveTitle = !isDesktop
    ? "仅桌面应用支持下载图片"
    : hasFailed || source === undefined
      ? "图片不可用"
      : pendingAction === "save"
        ? "正在保存图片"
        : "下载图片";

  const headerActions = lightboxImage ? (
    <>
      <Button
        variant="plain"
        size="icon-md"
        aria-label={copied ? "已复制图片" : "复制图片"}
        aria-busy={pendingAction === "copy" ? true : undefined}
        title={copyTitle}
        disabled={actionsDisabled}
        onClick={() => void handleCopy()}
      >
        {copied ? (
          <Check size={16} strokeWidth={1.6} aria-hidden className="text-accent" />
        ) : (
          <Copy size={16} strokeWidth={1.6} aria-hidden />
        )}
      </Button>
      <Button
        variant="plain"
        size="icon-md"
        aria-label="下载图片"
        aria-busy={pendingAction === "save" ? true : undefined}
        title={saveTitle}
        disabled={actionsDisabled}
        onClick={() => void handleSave()}
      >
        <Download size={16} strokeWidth={1.6} aria-hidden />
      </Button>
    </>
  ) : undefined;

  return (
    <Dialog
      open={lightboxImage !== null}
      title={lightboxImage?.title ?? ""}
      size="lg"
      headerActions={headerActions}
      onClose={onClose}
    >
      {lightboxImage && (
        <div className="space-y-3">
          {actionError && (
            <div
              role="alert"
              className="flex items-center justify-between gap-2 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger"
            >
              <span className="min-w-0 flex-1 break-words">{actionError}</span>
              <Button
                variant="plain"
                size="icon-sm"
                aria-label="关闭操作错误提示"
                className="shrink-0"
                onClick={() => setActionError(null)}
              >
                <X size={12} strokeWidth={1.6} aria-hidden />
              </Button>
            </div>
          )}
          <div className="flex min-h-[180px] items-center justify-center rounded-sm bg-surface-subtle p-3">
            {hasFailed ? (
              <div className="flex items-center gap-2 text-ui text-fg-secondary">
                <ImageOff size={16} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-tertiary" />
                <span>图片不可用</span>
              </div>
            ) : (
              <img
                src={lightboxImage.url}
                alt={lightboxImage.alt ?? lightboxImage.title}
                loading="lazy"
                onError={() => {
                  setFailedUrl(lightboxImage.url);
                  setActionError(null);
                }}
                className="max-h-[60vh] max-w-full rounded-xs object-contain"
              />
            )}
          </div>
        </div>
      )}
    </Dialog>
  );
}

export function AttachmentProvider({
  sessionId,
  isDesktop,
  children,
}: {
  sessionId: string | null;
  isDesktop?: boolean;
  children: ReactNode;
}) {
  const [lightboxState, setLightboxState] = useState<{
    sessionId: string | null;
    image: LightboxImage | null;
  }>({ sessionId, image: null });

  const openLightbox = useCallback(
    (image: LightboxImage) => {
      setLightboxState({ sessionId, image });
    },
    [sessionId],
  );

  const closeLightbox = useCallback(() => {
    setLightboxState((prev) => ({ ...prev, image: null }));
  }, []);

  const lightboxImage = lightboxState.sessionId === sessionId ? lightboxState.image : null;
  const resolvedIsDesktop = isDesktop ?? isTauriDesktop();

  const contextValue = useMemo<AttachmentUiContextValue>(
    () => ({
      lightboxImage,
      openLightbox,
    }),
    [lightboxImage, openLightbox],
  );

  return (
    <AttachmentUiContext.Provider value={contextValue}>
      {children}
      <AttachmentLightbox
        key={lightboxImage ? `${sessionId ?? ""}:${lightboxImage.url}:${lightboxImage.title}` : "closed"}
        lightboxImage={lightboxImage}
        isDesktop={resolvedIsDesktop}
        onClose={closeLightbox}
      />
    </AttachmentUiContext.Provider>
  );
}

function AttachmentIndexBadge({ index }: { index: number }) {
  return (
    <span
      aria-hidden
      className="pointer-events-none absolute bottom-1 left-1 inline-flex h-4 min-w-4 items-center justify-center rounded-xs border border-hairline bg-surface-raised px-1 font-mono text-meta font-medium text-fg tabular-nums"
    >
      {index}
    </span>
  );
}

function MessageAttachmentTile({
  attachment,
  index,
  showIndexBadge,
}: {
  attachment: SessionAttachmentDto;
  index: number;
  showIndexBadge: boolean;
}) {
  const { openLightbox } = useAttachmentUi();
  const url = attachmentUrl(attachment.sha256, attachment.mediaType);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const isUnavailable = url === null || failedUrl === url;
  const label = `图 ${index}`;

  if (isUnavailable) {
    return (
      <span
        role="img"
        aria-label={`${label}（图片不可用）`}
        title={`${label} · 图片不可用`}
        className="inline-flex h-16 shrink-0 items-center gap-1.5 rounded-sm border border-hairline bg-surface-subtle px-2.5 text-meta text-fg-secondary"
      >
        {showIndexBadge && (
          <span
            aria-hidden
            className="inline-flex h-4 min-w-4 items-center justify-center rounded-xs border border-hairline bg-surface-raised px-1 font-mono text-meta font-medium text-fg tabular-nums"
          >
            {index}
          </span>
        )}
        <ImageOff size={15} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-tertiary" />
        <span>图片不可用</span>
      </span>
    );
  }

  return (
    <button
      type="button"
      aria-label={`查看${label}`}
      title={label}
      onClick={() =>
        openLightbox({
          url,
          title: label,
          alt: label,
          source: { kind: "blob_ref", sha256: attachment.sha256 },
          suggestedName: label,
        })
      }
      className="relative inline-flex size-16 shrink-0 items-center justify-center overflow-hidden rounded-sm border border-hairline bg-surface-subtle transition-colors duration-140 ease-apple hover:border-border-strong focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
    >
      <img
        src={url}
        alt={label}
        loading="lazy"
        onError={() => setFailedUrl(url)}
        className="size-full object-cover"
      />
      {showIndexBadge && <AttachmentIndexBadge index={index} />}
    </button>
  );
}

export function MessageAttachments({ attachments }: { attachments: readonly SessionAttachmentDto[] }) {
  const showIndexBadge = attachments.length >= 2;
  return (
    <div data-message-attachments className="flex flex-wrap items-center gap-2">
      {attachments.map((att, idx) => (
        <MessageAttachmentTile
          key={`${att.sha256}:${idx}`}
          attachment={att}
          index={idx + 1}
          showIndexBadge={showIndexBadge}
        />
      ))}
    </div>
  );
}

function ComposerPendingThumb({ item, label }: { item: PendingImageAttachment; label: string }) {
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const src = resolvePendingAttachmentUrl(item);
  if (src === null || failedUrl === src) {
    return (
      <span role="img" aria-label={`${label}（图片不可用）`} className="flex size-full items-center justify-center text-fg-secondary">
        <ImageOff size={16} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
      </span>
    );
  }
  return <img src={src} alt={label} onError={() => setFailedUrl(src)} className="size-full object-cover" />;
}

export function ComposerAttachmentStrip({
  items,
  error,
  highlightedAttachmentId = null,
  onInsertRef,
  onHoverAttachment,
  onRemove,
  onClearError,
}: {
  items: readonly PendingImageAttachment[];
  error: string | null;
  highlightedAttachmentId?: string | null;
  onInsertRef: (attachmentId: string) => void;
  onHoverAttachment?: (attachmentId: string | null) => void;
  onRemove: (id: string) => void;
  onClearError: () => void;
}) {
  if (items.length === 0 && !error) return null;
  return (
    <>
      {items.length > 0 && (
        <div data-composer-attachments className="mb-2 flex flex-wrap items-center gap-2 border-b border-hairline pb-2">
          {items.map((item, idx) => {
            const index = idx + 1;
            const label = `图 ${index}`;
            const isHighlighted = highlightedAttachmentId === item.id;
            return (
              <div key={item.id} className="relative size-14 shrink-0">
                <button
                  type="button"
                  title={`插入${label}`}
                  aria-label={`插入${label}`}
                  data-active={isHighlighted ? "true" : undefined}
                  onMouseDown={(event) => event.preventDefault()}
                  onMouseEnter={() => onHoverAttachment?.(item.id)}
                  onMouseLeave={() => onHoverAttachment?.(null)}
                  onClick={() => onInsertRef(item.id)}
                  className={cn(
                    "relative flex size-full items-center justify-center overflow-hidden rounded-sm border bg-surface-subtle transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                    isHighlighted
                      ? "border-accent ring-1 ring-accent"
                      : "border-hairline hover:border-border-strong",
                  )}
                >
                  <ComposerPendingThumb item={item} label={label} />
                  <AttachmentIndexBadge index={index} />
                </button>
                <button
                  type="button"
                  aria-label={`移除${label}`}
                  title={`移除${label}`}
                  onClick={(event) => {
                    event.stopPropagation();
                    onRemove(item.id);
                  }}
                  className="absolute top-1 right-1 inline-flex size-5 items-center justify-center rounded-full border border-hairline bg-surface-raised text-fg-secondary transition-colors duration-140 ease-apple hover:border-border-strong hover:bg-surface-subtle hover:text-danger focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
                >
                  <X size={11} strokeWidth={2} aria-hidden />
                </button>
              </div>
            );
          })}
        </div>
      )}
      {error && (
        <div
          data-attachment-error
          role="alert"
          className="mb-2 flex items-center justify-between gap-2 rounded-sm bg-danger-soft px-2.5 py-1.5 text-meta text-danger"
        >
          <span className="min-w-0 flex-1 break-words">{error}</span>
          <Button variant="plain" size="icon-sm" aria-label="关闭图片提示" className="shrink-0" onClick={onClearError}>
            <X size={12} strokeWidth={1.6} aria-hidden />
          </Button>
        </div>
      )}
    </>
  );
}
