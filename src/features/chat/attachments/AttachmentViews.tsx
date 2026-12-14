import ImageOff from "~icons/lucide/image-off";
import X from "~icons/lucide/x";
import { useCallback, useMemo, useState, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { attachmentUrl } from "@/services/chat";
import type { SessionAttachmentDto } from "@/types/ipc-chat";
import type { PendingImageAttachment } from "@/types/ui-chat";

import { resolvePendingAttachmentUrl } from "./image-attachments";
import {
  AttachmentUiContext,
  useAttachmentUi,
  type AttachmentUiContextValue,
  type LightboxImage,
} from "./use-composer-attachments";

function AttachmentLightbox({
  lightboxImage,
  onClose,
}: {
  lightboxImage: LightboxImage | null;
  onClose: () => void;
}) {
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const hasFailed = lightboxImage !== null && failedUrl === lightboxImage.url;

  return (
    <Dialog
      open={lightboxImage !== null}
      title={lightboxImage?.title ?? ""}
      size="lg"
      onClose={onClose}
    >
      {lightboxImage && (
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
              onError={() => setFailedUrl(lightboxImage.url)}
              className="max-h-[60vh] max-w-full rounded-xs object-contain"
            />
          )}
        </div>
      )}
    </Dialog>
  );
}

export function AttachmentProvider({
  sessionId,
  children,
}: {
  sessionId: string | null;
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
        key={lightboxImage ? `${sessionId ?? ""}:${lightboxImage.url}` : "closed"}
        lightboxImage={lightboxImage}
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
      onClick={() => openLightbox({ url, title: label, alt: label })}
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
