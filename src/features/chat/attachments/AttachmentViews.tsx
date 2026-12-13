import { Image as ImageIcon, ImageOff, X } from "lucide-react";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { useDismissibleLayer, type DismissReason } from "@/lib/ui/use-dismissible-layer";
import { getAttachmentData } from "@/services/chat";
import type { SessionAttachmentDto } from "@/types/ipc-chat";
import type { ChatMessage, PendingImageAttachment } from "@/types/ui-chat";

import {
  computeAvailablePopoverHeightAbove,
  computePopoverHorizontalBounds,
  observePopoverBounds,
} from "../composer/popover-bounds";
import {
  collectSessionAttachments,
  formatAttachmentBytes,
  observeElementInView,
  recordLruCacheHit,
  trimLruKeys,
  type AttachmentMentionCandidate,
} from "./image-attachments";
import {
  AttachmentUiContext,
  useAttachmentUi,
  type AttachmentUiContextValue,
} from "./use-composer-attachments";

const MAX_DATA_URL_CACHE = 64;

type UnavailableAttachmentStatus = "missing" | "error";

const EMPTY_ACTIVE_URLS: Readonly<Record<string, string>> = {};
const EMPTY_UNAVAILABLE: Readonly<Record<string, UnavailableAttachmentStatus>> = {};

function omitUnavailableEntry(
  entries: Record<string, UnavailableAttachmentStatus>,
  id: string,
): Record<string, UnavailableAttachmentStatus> {
  return Object.fromEntries(Object.entries(entries).filter(([key]) => key !== id));
}

function useEnsureAttachmentData(
  attachment: { id: string } | null | undefined,
  ensure: (att: { id: string }) => void,
) {
  useEffect(() => {
    if (attachment) ensure(attachment);
  }, [attachment, ensure]);
}

export function AttachmentProvider({
  sessionId,
  messages,
  onReferenceHistoryAttachment,
  children,
}: {
  sessionId: string | null;
  messages: readonly ChatMessage[];
  onReferenceHistoryAttachment?: (attachment: SessionAttachmentDto) => void;
  children: ReactNode;
}) {
  const [hoveredState, setHoveredState] = useState<{ sessionId: string | null; seqNo: number | null }>({
    sessionId,
    seqNo: null,
  });
  const [lightboxState, setLightboxState] = useState<{
    sessionId: string | null;
    att: SessionAttachmentDto | null;
  }>({ sessionId, att: null });
  const [activeCacheState, setActiveCacheState] = useState<{
    sessionId: string | null;
    entries: Record<string, string>;
  }>({ sessionId, entries: {} });
  const [unavailableState, setUnavailableState] = useState<{
    sessionId: string | null;
    entries: Record<string, UnavailableAttachmentStatus>;
  }>({ sessionId, entries: {} });

  const requestedRef = useRef<Set<string>>(new Set());
  const lruOrderRef = useRef<string[]>([]);
  const sessionIdRef = useRef<string | null>(sessionId);

  const activeEntries =
    activeCacheState.sessionId === sessionId ? activeCacheState.entries : EMPTY_ACTIVE_URLS;
  const unavailableEntries =
    unavailableState.sessionId === sessionId ? unavailableState.entries : EMPTY_UNAVAILABLE;
  const hoveredSeqNo = hoveredState.sessionId === sessionId ? hoveredState.seqNo : null;
  const lightboxAttachment = lightboxState.sessionId === sessionId ? lightboxState.att : null;

  useEffect(() => {
    sessionIdRef.current = sessionId;
    const prefix = sessionId ? `${sessionId}:` : null;
    for (const key of requestedRef.current) {
      if (!prefix || !key.startsWith(prefix)) requestedRef.current.delete(key);
    }
    lruOrderRef.current = [];
  }, [sessionId]);

  const sessionAttachments = useMemo(() => collectSessionAttachments(messages), [messages]);
  const attachmentsBySeqNo = useMemo(
    () => new Map(sessionAttachments.map((att) => [att.seqNo, att])),
    [sessionAttachments],
  );
  const knownSeqNos = useMemo(
    () => new Set(sessionAttachments.map((att) => att.seqNo)),
    [sessionAttachments],
  );

  const fetchAttachmentData = useCallback(
    (att: { id: string }, force = false) => {
      if (!sessionId) return;
      const reqKey = `${sessionId}:${att.id}`;
      if (!force && requestedRef.current.has(reqKey)) {
        if (lruOrderRef.current.includes(att.id)) recordLruCacheHit(lruOrderRef.current, att.id);
        return;
      }
      requestedRef.current.add(reqKey);
      if (force) {
        setUnavailableState((prev) => {
          if (prev.sessionId !== sessionId || !(att.id in prev.entries)) return prev;
          return { sessionId, entries: omitUnavailableEntry(prev.entries, att.id) };
        });
      }
      void getAttachmentData({ sessionId, attachmentId: att.id })
        .then((res) => {
          if (sessionIdRef.current !== sessionId) return;
          if (res.status === "active" && res.dataUrl) {
            const url = res.dataUrl;
            requestedRef.current.add(reqKey);
            recordLruCacheHit(lruOrderRef.current, att.id);
            const evictedIds = trimLruKeys(lruOrderRef.current, MAX_DATA_URL_CACHE);
            for (const id of evictedIds) requestedRef.current.delete(`${sessionId}:${id}`);
            const evictedSet = evictedIds.length > 0 ? new Set(evictedIds) : null;
            setUnavailableState((prev) =>
              prev.sessionId === sessionId && att.id in prev.entries
                ? { sessionId, entries: omitUnavailableEntry(prev.entries, att.id) }
                : prev,
            );
            setActiveCacheState((prev) => {
              if (sessionIdRef.current !== sessionId) return prev;
              const base = prev.sessionId === sessionId ? prev.entries : {};
              const trimmed = Object.fromEntries(
                Object.entries(base).filter(([key]) => key !== att.id && !evictedSet?.has(key)),
              );
              trimmed[att.id] = url;
              return { sessionId, entries: trimmed };
            });
            return;
          }
          requestedRef.current.add(reqKey);
          setUnavailableState((prev) => {
            if (sessionIdRef.current !== sessionId) return prev;
            const base = prev.sessionId === sessionId ? prev.entries : {};
            if (base[att.id] === "missing") return prev;
            return { sessionId, entries: { ...base, [att.id]: "missing" } };
          });
        })
        .catch(() => {
          if (sessionIdRef.current !== sessionId) return;
          requestedRef.current.delete(reqKey);
          setUnavailableState((prev) => {
            if (sessionIdRef.current !== sessionId) return prev;
            const base = prev.sessionId === sessionId ? prev.entries : {};
            if (base[att.id] === "error") return prev;
            return { sessionId, entries: { ...base, [att.id]: "error" } };
          });
        });
    },
    [sessionId],
  );

  const ensureAttachmentData = useCallback(
    (att: { id: string }) => {
      fetchAttachmentData(att, false);
    },
    [fetchAttachmentData],
  );

  const getCachedDataUrl = useCallback(
    (att: { id: string }) => {
      const dataUrl = activeEntries[att.id];
      if (dataUrl !== undefined) return { status: "active" as const, dataUrl };
      const unavailable = unavailableEntries[att.id];
      if (unavailable) return { status: unavailable, dataUrl: null };
      return { status: "loading" as const, dataUrl: null };
    },
    [activeEntries, unavailableEntries],
  );

  const setHoveredSeqNo = useCallback((seqNo: number | null) => {
    setHoveredState({ sessionId: sessionIdRef.current, seqNo });
  }, []);

  const openLightbox = useCallback(
    (att: SessionAttachmentDto) => {
      if (unavailableEntries[att.id] !== "missing") {
        setLightboxState({ sessionId: sessionIdRef.current, att });
      }
    },
    [unavailableEntries],
  );

  const closeLightbox = useCallback(() => {
    setLightboxState({ sessionId: sessionIdRef.current, att: null });
  }, []);

  const contextValue = useMemo<AttachmentUiContextValue>(
    () => ({
      attachmentsBySeqNo,
      knownSeqNos,
      hoveredSeqNo,
      setHoveredSeqNo,
      openLightbox,
      ensureAttachmentData,
      getCachedDataUrl,
    }),
    [
      attachmentsBySeqNo,
      ensureAttachmentData,
      getCachedDataUrl,
      hoveredSeqNo,
      knownSeqNos,
      openLightbox,
      setHoveredSeqNo,
    ],
  );

  const activeLightbox =
    lightboxAttachment && attachmentsBySeqNo.get(lightboxAttachment.seqNo)?.id === lightboxAttachment.id
      ? lightboxAttachment
      : null;
  useEnsureAttachmentData(activeLightbox, ensureAttachmentData);
  const lightboxData = activeLightbox ? getCachedDataUrl(activeLightbox) : null;

  return (
    <AttachmentUiContext.Provider value={contextValue}>
      {children}
      <Dialog
        open={activeLightbox !== null}
        title={activeLightbox ? `#${activeLightbox.seqNo} ${activeLightbox.filename}` : ""}
        {...(activeLightbox
          ? { description: `${activeLightbox.width} × ${activeLightbox.height} · ${formatAttachmentBytes(activeLightbox.byteSize)}` }
          : {})}
        size="lg"
        onClose={closeLightbox}
        footer={
          activeLightbox ? (
            <div className="flex items-center justify-end gap-2">
              {onReferenceHistoryAttachment && lightboxData?.status === "active" && (
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    onReferenceHistoryAttachment(activeLightbox);
                    closeLightbox();
                  }}
                >
                  引用 #{activeLightbox.seqNo}
                </Button>
              )}
              {lightboxData?.status === "error" && (
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => fetchAttachmentData(activeLightbox, true)}
                >
                  重试
                </Button>
              )}
              <Button variant="plain" size="sm" onClick={closeLightbox}>
                关闭
              </Button>
            </div>
          ) : undefined
        }
      >
        {activeLightbox && (
          <div className="flex min-h-[180px] items-center justify-center rounded-sm bg-surface-subtle p-3">
            {lightboxData?.dataUrl ? (
              <img
                src={lightboxData.dataUrl}
                alt={activeLightbox.filename}
                className="max-h-[60vh] max-w-full rounded-xs object-contain"
              />
            ) : (
              <p className="text-ui text-fg-secondary">
                {lightboxData?.status === "loading"
                  ? "正在加载图片…"
                  : lightboxData?.status === "error"
                    ? "本地图片加载失败，请重试"
                    : "本地图片已清理或缺失"}
              </p>
            )}
          </div>
        )}
      </Dialog>
    </AttachmentUiContext.Provider>
  );
}

export function ImageRefChip({ seqNo, container }: { seqNo: number; container: "user" | "assistant" }) {
  const {
    attachmentsBySeqNo,
    hoveredSeqNo,
    setHoveredSeqNo,
    openLightbox,
    ensureAttachmentData,
    getCachedDataUrl,
  } = useAttachmentUi();
  const att = attachmentsBySeqNo.get(seqNo);
  useEnsureAttachmentData(att, ensureAttachmentData);
  if (!att) return <>#{seqNo}</>;
  const missing = getCachedDataUrl(att).status === "missing";
  const highlighted = hoveredSeqNo === seqNo;
  const sharedProps = {
    type: "button" as const,
    "data-image-ref-chip": seqNo,
    "data-image-ref-container": container,
    "data-image-ref-active": highlighted ? "true" : undefined,
    "aria-label": missing
      ? `图片 #${seqNo} ${att.filename}（已清理或缺失）`
      : `查看图片 #${seqNo} ${att.filename}`,
    "aria-disabled": missing || undefined,
    title: missing ? `#${seqNo} ${att.filename} · 已清理或缺失` : `#${seqNo} ${att.filename}`,
    onMouseEnter: () => setHoveredSeqNo(seqNo),
    onMouseLeave: () => setHoveredSeqNo(null),
    onClick: () => {
      if (!missing) openLightbox(att);
    },
  };
  const baseClass =
    "mx-0.5 inline-flex items-baseline rounded-xs border px-1 font-mono text-meta transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none";

  if (container === "assistant" && highlighted) {
    return (
      <button
        {...sharedProps}
        className={cn(baseClass, missing && "cursor-default", "border-accent-border bg-accent-soft text-accent")}
      >
        #{seqNo}
      </button>
    );
  }

  return (
    <button
      {...sharedProps}
      className={cn(
        baseClass,
        missing && "cursor-default",
        container === "user"
          ? highlighted
            ? "border-accent bg-surface-raised text-accent"
            : "border-hairline bg-surface-raised text-fg hover:border-accent hover:text-accent"
          : "border-hairline bg-surface-subtle text-fg",
      )}
    >
      #{seqNo}
    </button>
  );
}

function MessageAttachmentTile({ attachment }: { attachment: SessionAttachmentDto }) {
  const { hoveredSeqNo, setHoveredSeqNo, openLightbox, ensureAttachmentData, getCachedDataUrl } = useAttachmentUi();
  const buttonRef = useRef<HTMLButtonElement>(null);
  const [inView, setInView] = useState(() => typeof IntersectionObserver === "undefined");
  const highlighted = hoveredSeqNo === attachment.seqNo;
  const { status, dataUrl } = getCachedDataUrl(attachment);
  const isMissing = status === "missing";

  useEffect(() => {
    const el = buttonRef.current;
    if (isMissing || !el || typeof IntersectionObserver === "undefined") return;
    return observeElementInView(el, (visible) => setInView((prev) => (prev === visible ? prev : visible)));
  }, [attachment.id, isMissing]);

  const statusRef = useRef(status);
  useEffect(() => { statusRef.current = status; });
  useEffect(() => {
    if (inView && statusRef.current === "loading") ensureAttachmentData(attachment);
  }, [attachment, ensureAttachmentData, inView]);

  if (isMissing) {
    return (
      <span
        data-attachment-seq={attachment.seqNo}
        data-attachment-missing="true"
        data-attachment-highlighted={highlighted ? "true" : undefined}
        onMouseEnter={() => setHoveredSeqNo(attachment.seqNo)}
        onMouseLeave={() => setHoveredSeqNo(null)}
        className={cn(
          "inline-flex items-center gap-1.5 rounded-sm border bg-surface-subtle px-2.5 py-1.5 text-meta transition-colors duration-140 ease-apple",
          highlighted ? "border-accent text-accent" : "border-hairline text-fg-secondary",
        )}
      >
        <ImageOff size={14} strokeWidth={1.6} aria-hidden className="shrink-0" />
        <span className="max-w-[220px] truncate font-mono">
          #{attachment.seqNo} {attachment.filename} · 已清理或缺失
        </span>
      </span>
    );
  }
  return (
    <button
      ref={buttonRef}
      type="button"
      data-attachment-seq={attachment.seqNo}
      data-attachment-highlighted={highlighted ? "true" : undefined}
      aria-label={`查看图片 #${attachment.seqNo} ${attachment.filename}`}
      onMouseEnter={() => { setHoveredSeqNo(attachment.seqNo); if (status === "loading") ensureAttachmentData(attachment); }}
      onMouseLeave={() => setHoveredSeqNo(null)}
      onFocus={() => { if (status === "loading") ensureAttachmentData(attachment); }}
      onClick={() => openLightbox(attachment)}
      className={cn(
        "inline-flex items-center gap-2 rounded-sm border bg-surface-raised p-1 pr-2.5 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
        highlighted ? "border-accent text-accent" : "border-hairline text-fg hover:border-border-strong",
      )}
    >
      <span className="flex size-12 shrink-0 items-center justify-center overflow-hidden rounded-xs bg-surface-subtle">
        {dataUrl ? (
          <img src={dataUrl} alt={attachment.filename} className="size-full object-cover" />
        ) : status === "error" ? (
          <ImageOff size={16} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        ) : (
          <ImageIcon size={16} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        )}
      </span>
      <span className="flex min-w-0 flex-col">
        <span className={cn("font-mono text-meta font-medium", highlighted ? "text-accent" : "text-fg")}>
          #{attachment.seqNo}
        </span>
        <span className="max-w-[120px] truncate text-meta text-fg-secondary">
          {status === "error" ? `${attachment.filename} · 加载失败` : attachment.filename}
        </span>
      </span>
    </button>
  );
}

export function MessageAttachments({ attachments }: { attachments: readonly SessionAttachmentDto[] }) {
  return (
    <div data-message-attachments className="flex flex-wrap items-center gap-2">
      {attachments.map((att) => (
        <MessageAttachmentTile key={att.id} attachment={att} />
      ))}
    </div>
  );
}

export function ComposerAttachmentStrip({
  items,
  startSeqNo,
  error,
  onInsertRef,
  onRemove,
  onClearError,
}: {
  items: readonly PendingImageAttachment[];
  startSeqNo: number;
  error: string | null;
  onInsertRef: (seqNo: number) => void;
  onRemove: (id: string) => void;
  onClearError: () => void;
}) {
  if (items.length === 0 && !error) return null;
  return (
    <>
      {items.length > 0 && (
        <div data-composer-attachments className="mb-2 flex flex-wrap items-center gap-2 border-b border-hairline pb-2">
          {items.map((item, idx) => {
            const seqNo = startSeqNo + idx;
            return (
              <div
                key={item.id}
                data-pending-attachment={seqNo}
                className="inline-flex items-center gap-1.5 rounded-sm border border-hairline bg-surface-subtle p-1 pr-1.5"
              >
                <button
                  type="button"
                  title={`插入引用 #${seqNo}`}
                  aria-label={`插入图片 #${seqNo} ${item.filename}`}
                  onClick={() => onInsertRef(seqNo)}
                  className="inline-flex items-center gap-1.5 rounded-xs text-left focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
                >
                  <img src={item.previewUrl} alt={item.filename} className="size-9 shrink-0 rounded-xs object-cover" />
                  <span className="flex min-w-0 flex-col">
                    <span className="font-mono text-meta font-medium text-fg">#{seqNo}</span>
                    <span className="max-w-[96px] truncate text-meta text-fg-secondary">{item.filename}</span>
                  </span>
                </button>
                <button
                  type="button"
                  aria-label={`移除图片 #${seqNo}`}
                  title="移除图片"
                  onClick={() => onRemove(item.id)}
                  className="inline-flex size-5 shrink-0 items-center justify-center rounded-xs text-fg-secondary transition-colors duration-140 ease-apple hover:bg-fill-hover hover:text-fg focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
                >
                  <X size={12} strokeWidth={1.8} aria-hidden />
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

function CandidateThumb({ item }: { item: AttachmentMentionCandidate }) {
  const { ensureAttachmentData, getCachedDataUrl } = useAttachmentUi();
  useEnsureAttachmentData(item.attachment, ensureAttachmentData);
  const missing = item.missing || (item.attachment ? getCachedDataUrl(item.attachment).status === "missing" : false);
  if (missing) {
    return (
      <span className="flex size-7 shrink-0 items-center justify-center rounded-xs bg-surface-subtle">
        <ImageOff size={13} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
      </span>
    );
  }
  const src = item.previewUrl ?? (item.attachment ? getCachedDataUrl(item.attachment).dataUrl : null);
  return (
    <span className="flex size-7 shrink-0 items-center justify-center overflow-hidden rounded-xs bg-surface-subtle">
      {src ? (
        <img src={src} alt={item.filename} className="size-full object-cover" />
      ) : (
        <ImageIcon size={13} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
      )}
    </span>
  );
}

export function ImageReferencePopover({
  open,
  menuId,
  anchorRef,
  dismissAnchorRef,
  candidates,
  highlightedIndex,
  onHighlight,
  onSelect,
  onDismiss,
}: {
  open: boolean;
  menuId: string;
  anchorRef: RefObject<HTMLDivElement | null>;
  dismissAnchorRef: RefObject<HTMLElement | null>;
  candidates: readonly AttachmentMentionCandidate[];
  highlightedIndex: number;
  onHighlight: (index: number) => void;
  onSelect: (candidate: AttachmentMentionCandidate) => void;
  onDismiss: (reason: DismissReason) => void;
}) {
  const menuRef = useRef<HTMLDivElement>(null);
  useDismissibleLayer({ open, refs: [dismissAnchorRef, menuRef], onDismiss });

  useLayoutEffect(() => {
    const menu = menuRef.current;
    const anchor = anchorRef.current;
    if (!open || !menu) return;
    const update = () => {
      const maxHeight = computeAvailablePopoverHeightAbove(anchor, 96, 260);
      menu.style.maxHeight = maxHeight !== null ? `${maxHeight}px` : "";
      const anchorW = anchor?.getBoundingClientRect().width ?? 0;
      const prefW = anchorW > 0 ? Math.min(380, Math.floor(anchorW)) : 380;
      const horiz = computePopoverHorizontalBounds(anchor, prefW, { minWidth: Math.min(220, prefW) });
      menu.style.width = horiz !== null ? `${horiz.width}px` : "";
      menu.style.left = horiz !== null ? `${horiz.left}px` : "";
    };
    const cleanup = observePopoverBounds(anchor, update);
    return () => {
      cleanup();
      menu.style.maxHeight = "";
      menu.style.width = "";
      menu.style.left = "";
    };
  }, [anchorRef, open]);

  if (!open) return null;

  return (
    <div
      ref={menuRef}
      id={menuId}
      data-image-ref-popover
      className="absolute bottom-full left-0 z-20 mb-2 w-[380px] max-w-[calc(100vw-3rem)] overflow-y-auto rounded-md border border-hairline bg-surface-raised p-1.5 shadow-popover"
    >
      {candidates.length === 0 ? (
        <p role="status" className="px-2.5 py-2 text-meta text-fg-secondary">
          未找到匹配的图片
        </p>
      ) : (
        <div role="listbox" aria-label="引用图片" className="space-y-0.5">
          {candidates.map((item, idx) => (
            <button
              key={item.key}
              type="button"
              role="option"
              aria-selected={idx === highlightedIndex}
              onMouseDown={(event) => event.preventDefault()}
              onMouseEnter={() => onHighlight(idx)}
              onClick={() => onSelect(item)}
              className={cn(
                "flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                idx === highlightedIndex ? "bg-fill-selected text-fg" : "text-fg hover:bg-fill-hover",
              )}
            >
              <CandidateThumb item={item} />
              <span className="font-mono text-ui font-medium text-fg">#{item.seqNo}</span>
              <span className="min-w-0 flex-1 truncate text-ui text-fg-secondary">{item.filename}</span>
              <span className="shrink-0 text-meta text-fg-secondary">
                {item.missing ? "已清理或缺失" : item.kind === "pending" ? "待发送" : "历史"}
              </span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
