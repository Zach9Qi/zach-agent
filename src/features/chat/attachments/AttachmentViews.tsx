import { Image as ImageIcon, ImageOff, X } from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { getAttachmentData } from "@/services/chat";
import type { SessionAttachmentDto } from "@/types/ipc-chat";
import type { ChatMessage, PendingImageAttachment } from "@/types/ui-chat";

import {
  observeElementInView,
  recordLruCacheHit,
  trimLruKeys,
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

function AttachmentLightbox({
  activeLightbox,
  lightboxData,
  onRetry,
  onClose,
}: {
  activeLightbox: { att: SessionAttachmentDto; index: number } | null;
  lightboxData: ReturnType<AttachmentUiContextValue["getCachedDataUrl"]> | null;
  onRetry: (att: SessionAttachmentDto) => void;
  onClose: () => void;
}) {
  return (
    <Dialog
      open={activeLightbox !== null}
      title={activeLightbox ? `图 ${activeLightbox.index}` : ""}
      size="lg"
      onClose={onClose}
      footer={
        activeLightbox ? (
          <div className="flex items-center justify-end gap-2">
            {lightboxData?.status === "error" && (
              <Button variant="outline" size="sm" onClick={() => onRetry(activeLightbox.att)}>
                重试
              </Button>
            )}
            <Button variant="plain" size="sm" onClick={onClose}>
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
              alt={`图 ${activeLightbox.index}`}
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
  );
}

export function AttachmentProvider({
  sessionId,
  messages,
  children,
}: {
  sessionId: string | null;
  messages: readonly ChatMessage[];
  children: ReactNode;
}) {
  const [lightboxState, setLightboxState] = useState<{
    sessionId: string | null;
    att: SessionAttachmentDto | null;
    index: number;
  }>({ sessionId, att: null, index: 1 });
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

  useEffect(() => {
    sessionIdRef.current = sessionId;
    const prefix = sessionId ? `${sessionId}:` : null;
    for (const key of requestedRef.current) {
      if (!prefix || !key.startsWith(prefix)) requestedRef.current.delete(key);
    }
    lruOrderRef.current = [];
  }, [sessionId]);

  const activeAttachmentIds = useMemo(() => {
    const ids = new Set<string>();
    for (const msg of messages) {
      for (const att of msg.attachments ?? []) ids.add(att.id);
    }
    return ids;
  }, [messages]);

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

  const openLightbox = useCallback(
    (att: SessionAttachmentDto, index = 1) => {
      if (unavailableEntries[att.id] !== "missing") {
        setLightboxState({ sessionId: sessionIdRef.current, att, index });
      }
    },
    [unavailableEntries],
  );

  const closeLightbox = useCallback(() => {
    setLightboxState({ sessionId: sessionIdRef.current, att: null, index: 1 });
  }, []);

  const contextValue = useMemo<AttachmentUiContextValue>(
    () => ({
      openLightbox,
      ensureAttachmentData,
      getCachedDataUrl,
    }),
    [ensureAttachmentData, getCachedDataUrl, openLightbox],
  );

  const activeLightbox =
    lightboxState.sessionId === sessionId &&
    lightboxState.att !== null &&
    activeAttachmentIds.has(lightboxState.att.id)
      ? { att: lightboxState.att, index: lightboxState.index }
      : null;
  useEnsureAttachmentData(activeLightbox?.att, ensureAttachmentData);
  const lightboxData = activeLightbox ? getCachedDataUrl(activeLightbox.att) : null;

  return (
    <AttachmentUiContext.Provider value={contextValue}>
      {children}
      <AttachmentLightbox
        activeLightbox={activeLightbox}
        lightboxData={lightboxData}
        onRetry={(att) => fetchAttachmentData(att, true)}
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
  const { openLightbox, ensureAttachmentData, getCachedDataUrl } = useAttachmentUi();
  const buttonRef = useRef<HTMLButtonElement>(null);
  const [inView, setInView] = useState(() => typeof IntersectionObserver === "undefined");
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

  const label = `图 ${index}`;

  if (isMissing) {
    return (
      <span
        role="img"
        aria-label={`${label}（已清理或缺失）`}
        title={`${label} · 已清理或缺失`}
        className="relative inline-flex size-16 shrink-0 items-center justify-center overflow-hidden rounded-sm border border-hairline bg-surface-subtle"
      >
        <ImageOff size={18} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        {showIndexBadge && <AttachmentIndexBadge index={index} />}
      </span>
    );
  }
  return (
    <button
      ref={buttonRef}
      type="button"
      aria-label={`查看${label}`}
      title={status === "error" ? `${label} · 加载失败` : label}
      onMouseEnter={() => { if (status === "loading") ensureAttachmentData(attachment); }}
      onFocus={() => { if (status === "loading") ensureAttachmentData(attachment); }}
      onClick={() => openLightbox(attachment, index)}
      className="relative inline-flex size-16 shrink-0 items-center justify-center overflow-hidden rounded-sm border border-hairline bg-surface-subtle transition-colors duration-140 ease-apple hover:border-border-strong focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
    >
      {dataUrl ? (
        <img src={dataUrl} alt={label} className="size-full object-cover" />
      ) : status === "error" ? (
        <ImageOff size={18} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
      ) : (
        <ImageIcon size={18} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
      )}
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
          key={att.id}
          attachment={att}
          index={idx + 1}
          showIndexBadge={showIndexBadge}
        />
      ))}
    </div>
  );
}

export function ComposerAttachmentStrip({
  items,
  error,
  onInsertRef,
  onRemove,
  onClearError,
}: {
  items: readonly PendingImageAttachment[];
  error: string | null;
  onInsertRef: (index: number) => void;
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
            return (
              <div key={item.id} className="relative size-14 shrink-0">
                <button
                  type="button"
                  title={`插入${label}`}
                  aria-label={`插入${label}`}
                  onClick={() => onInsertRef(index)}
                  className="relative flex size-full items-center justify-center overflow-hidden rounded-sm border border-hairline bg-surface-subtle transition-colors duration-140 ease-apple hover:border-border-strong focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
                >
                  <img src={item.previewUrl} alt={label} className="size-full object-cover" />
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
