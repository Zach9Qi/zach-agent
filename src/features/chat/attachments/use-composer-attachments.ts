import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent,
  type DragEvent,
  type KeyboardEvent,
  type RefObject,
} from "react";

import { normalizeIpcError, pickImageFiles, watchImageDrops } from "@/services/chat";
import type { PickedImageFileDto, SessionAttachmentDto } from "@/types/ipc-chat";
import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { PendingImageAttachment } from "@/types/ui-chat";

import type { ComposerDraft } from "../composer/slash-commands";
import {
  buildAttachmentCandidates,
  extractAttachmentMention,
  insertAttachmentRef,
  isActiveModelVisionBlocked,
  MAX_IMAGES_PER_MESSAGE,
  mergePendingAttachments,
  nextAttachmentSeqNo,
  normalizeBrowserFile,
  normalizePickedImage,
  type AttachmentMentionCandidate,
} from "./image-attachments";

export interface AttachmentUiContextValue {
  attachmentsBySeqNo: ReadonlyMap<number, SessionAttachmentDto>;
  knownSeqNos: ReadonlySet<number>;
  hoveredSeqNo: number | null;
  setHoveredSeqNo: (seqNo: number | null) => void;
  openLightbox: (attachment: SessionAttachmentDto) => void;
  ensureAttachmentData: (attachment: SessionAttachmentDto) => void;
  getCachedDataUrl: (attachment: SessionAttachmentDto) => {
    status: "loading" | "active" | "missing" | "error";
    dataUrl: string | null;
  };
}

const DEFAULT_ATTACHMENT_UI: AttachmentUiContextValue = {
  attachmentsBySeqNo: new Map(),
  knownSeqNos: new Set(),
  hoveredSeqNo: null,
  setHoveredSeqNo: () => undefined,
  openLightbox: () => undefined,
  ensureAttachmentData: () => undefined,
  getCachedDataUrl: () => ({ status: "missing", dataUrl: null }),
};

export const AttachmentUiContext = createContext<AttachmentUiContextValue>(DEFAULT_ATTACHMENT_UI);

export function useAttachmentUi(): AttachmentUiContextValue {
  return useContext(AttachmentUiContext);
}

export interface UseComposerAttachmentsOptions {
  sessionKey: string;
  isDesktop: boolean;
  active: boolean;
  disabled: boolean;
  slashMenuOpen: boolean;
  draft: ComposerDraft;
  runtimeStatus: RuntimeStatusDto | null;
  sessionAttachments: readonly SessionAttachmentDto[];
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  onDraftChange: (next: ComposerDraft) => void;
}

const IGNORED_CURSOR_KEYUP_KEYS = new Set([
  "ArrowDown",
  "ArrowUp",
  "Escape",
  "Enter",
  "Tab",
  "Shift",
  "Control",
  "Meta",
  "Alt",
]);

export function useComposerAttachments({
  sessionKey,
  isDesktop,
  active,
  disabled,
  slashMenuOpen,
  draft,
  runtimeStatus,
  sessionAttachments,
  textareaRef,
  onDraftChange,
}: UseComposerAttachmentsOptions) {
  const [isDraggingOver, setIsDraggingOver] = useState(false);
  const [attachmentErrorState, setAttachmentErrorState] = useState<{
    sessionKey: string;
    message: string;
  } | null>(null);
  const [mentionCursor, setMentionCursor] = useState(0);
  const [dismissedMentionKey, setDismissedMentionKey] = useState<string | null>(null);
  const [mentionHighlightIdx, setMentionHighlightIdx] = useState(0);

  const attachmentError =
    attachmentErrorState?.sessionKey === sessionKey ? attachmentErrorState.message : null;
  const setSessionAttachmentError = useCallback((targetSessionKey: string, message: string | null) => {
    setAttachmentErrorState(message ? { sessionKey: targetSessionKey, message } : null);
  }, []);

  const stateRef = useRef({ draft, sessionKey, onDraftChange, disabled });
  useEffect(() => {
    stateRef.current = { draft, sessionKey, onDraftChange, disabled };
  });

  const { getCachedDataUrl } = useAttachmentUi();
  const missingAttachmentIds = useMemo(
    () =>
      new Set(
        sessionAttachments
          .filter((att) => getCachedDataUrl(att).status === "missing")
          .map((att) => att.id),
      ),
    [getCachedDataUrl, sessionAttachments],
  );
  const pendingAttachments = useMemo(() => draft.attachments ?? [], [draft.attachments]);
  const visionBlocked = useMemo(
    () =>
      isActiveModelVisionBlocked(
        runtimeStatus,
        pendingAttachments.length,
        draft.referencedAttachmentIds ?? [],
        sessionAttachments,
        missingAttachmentIds,
      ),
    [
      draft.referencedAttachmentIds,
      missingAttachmentIds,
      pendingAttachments.length,
      runtimeStatus,
      sessionAttachments,
    ],
  );
  const nextSeqNo = useMemo(() => nextAttachmentSeqNo(sessionAttachments), [sessionAttachments]);
  const totalAttachments = sessionAttachments.length + pendingAttachments.length;

  const commitNormalized = useCallback(
    (
      originSession: string,
      results: readonly ({ ok: true; attachment: PendingImageAttachment } | { ok: false; error: string })[],
      rejectedCount: number,
      extraErrors: readonly string[],
    ) => {
      if (stateRef.current.sessionKey !== originSession) return;
      const normalized: PendingImageAttachment[] = [];
      const errors = [...extraErrors];
      for (const res of results) {
        if (res.ok) normalized.push(res.attachment);
        else errors.push(res.error);
      }
      const latest = stateRef.current.draft;
      const merged = mergePendingAttachments(latest.attachments ?? [], normalized, rejectedCount, errors);
      setSessionAttachmentError(originSession, merged.error);
      if (normalized.length > 0) {
        stateRef.current.onDraftChange({ ...latest, attachments: merged.next });
      }
    },
    [setSessionAttachmentError],
  );

  const ingestPickedFiles = useCallback(
    async (files: readonly PickedImageFileDto[], rejectedCount = 0, errors: readonly string[] = []) => {
      if (stateRef.current.disabled) return;
      const origin = stateRef.current.sessionKey;
      const results = await Promise.all(files.map((file) => normalizePickedImage(file)));
      commitNormalized(origin, results, rejectedCount, errors);
    },
    [commitNormalized],
  );

  const ingestBrowserFiles = useCallback(
    async (files: readonly File[]) => {
      if (stateRef.current.disabled || files.length === 0) return;
      const origin = stateRef.current.sessionKey;
      const results = await Promise.all(files.map((file) => normalizeBrowserFile(file)));
      commitNormalized(origin, results, 0, []);
    },
    [commitNormalized],
  );

  useEffect(() => {
    if (!isDesktop || !active) return;
    const controller = new AbortController();
    void watchImageDrops({
      signal: controller.signal,
      onEvent: (event) => {
        if (event.kind === "enter") setIsDraggingOver(true);
        else if (event.kind === "leave") setIsDraggingOver(false);
        else {
          setIsDraggingOver(false);
          void ingestPickedFiles(event.files, event.rejectedCount, event.errors ?? []);
        }
      },
    }).catch(() => undefined);
    return () => {
      controller.abort();
      setIsDraggingOver(false);
    };
  }, [active, ingestPickedFiles, isDesktop]);

  const trigger = useMemo(
    () => (totalAttachments > 0 && !slashMenuOpen ? extractAttachmentMention(draft, mentionCursor) : null),
    [draft, mentionCursor, slashMenuOpen, totalAttachments],
  );
  const currentMentionKey = trigger ? `${sessionKey}:${trigger.start}:${trigger.query}` : null;
  const mentionOpen =
    active && !disabled && currentMentionKey !== null && dismissedMentionKey !== currentMentionKey;
  const mentionCandidates = useMemo(
    () =>
      trigger
        ? buildAttachmentCandidates(
            sessionAttachments,
            pendingAttachments,
            trigger.query,
            missingAttachmentIds,
          )
        : [],
    [missingAttachmentIds, pendingAttachments, sessionAttachments, trigger],
  );
  const effectiveHighlightIdx =
    mentionCandidates.length === 0 ? -1 : Math.min(mentionHighlightIdx, mentionCandidates.length - 1);

  const applyTextCursorUpdate = useCallback((el: HTMLTextAreaElement) => {
    setMentionCursor(el.selectionStart ?? el.value.length);
    setDismissedMentionKey(null);
    setMentionHighlightIdx(0);
  }, []);

  const syncCursorPosition = useCallback((el: HTMLTextAreaElement) => {
    const nextPos = el.selectionStart ?? el.value.length;
    setMentionCursor((prev) => (prev === nextPos ? prev : nextPos));
  }, []);

  const handleCursorKeyUp = useCallback(
    (event: KeyboardEvent<HTMLTextAreaElement>) => {
      if (IGNORED_CURSOR_KEYUP_KEYS.has(event.key)) return;
      syncCursorPosition(event.currentTarget);
    },
    [syncCursorPosition],
  );

  const focusWithCursor = useCallback(
    (cursor: number) => {
      requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        el.setSelectionRange(cursor, cursor);
        setMentionCursor(cursor);
      });
    },
    [textareaRef],
  );

  const selectMentionCandidate = useCallback(
    (candidate: AttachmentMentionCandidate) => {
      if (!trigger) return;
      const { text, cursor } = insertAttachmentRef(draft.text, trigger.start, trigger.end, candidate.seqNo);
      const prevRefs = draft.referencedAttachmentIds ?? [];
      const nextRefs =
        candidate.kind === "history" && candidate.attachment && !prevRefs.includes(candidate.attachment.id)
          ? [...prevRefs, candidate.attachment.id]
          : prevRefs;
      setDismissedMentionKey(null);
      setMentionCursor(cursor);
      onDraftChange({ ...draft, text, ...(nextRefs.length > 0 ? { referencedAttachmentIds: nextRefs } : {}) });
      focusWithCursor(cursor);
    },
    [draft, focusWithCursor, onDraftChange, trigger],
  );

  const handleInsertPendingRef = useCallback(
    (seqNo: number) => {
      const el = textareaRef.current;
      const start = el?.selectionStart ?? draft.text.length;
      const end = el?.selectionEnd ?? start;
      const { text, cursor } = insertAttachmentRef(draft.text, start, end, seqNo);
      setMentionCursor(cursor);
      onDraftChange({ ...draft, text });
      focusWithCursor(cursor);
    },
    [draft, focusWithCursor, onDraftChange, textareaRef],
  );

  const handleRemovePending = useCallback(
    (id: string) => {
      const next = pendingAttachments.filter((item) => item.id !== id);
      setSessionAttachmentError(stateRef.current.sessionKey, null);
      onDraftChange({
        commandId: draft.commandId,
        text: draft.text,
        ...(next.length > 0 ? { attachments: next } : {}),
        ...(draft.referencedAttachmentIds?.length ? { referencedAttachmentIds: draft.referencedAttachmentIds } : {}),
      });
    },
    [draft.commandId, draft.referencedAttachmentIds, draft.text, onDraftChange, pendingAttachments, setSessionAttachmentError],
  );

  const handlePickDesktopImages = useCallback(async () => {
    if (disabled) return;
    const remaining = MAX_IMAGES_PER_MESSAGE - pendingAttachments.length;
    if (remaining <= 0) {
      setSessionAttachmentError(stateRef.current.sessionKey, `单条消息最多附加 ${MAX_IMAGES_PER_MESSAGE} 张图片`);
      return;
    }
    try {
      const picked = await pickImageFiles({ maxCount: remaining });
      if (picked.files.length > 0 || picked.rejectedCount > 0 || (picked.errors?.length ?? 0) > 0) {
        await ingestPickedFiles(picked.files, picked.rejectedCount, picked.errors ?? []);
      }
    } catch (error) {
      setSessionAttachmentError(stateRef.current.sessionKey, normalizeIpcError(error).message);
    }
  }, [disabled, ingestPickedFiles, pendingAttachments.length, setSessionAttachmentError]);

  const handlePaste = useCallback(
    (event: ClipboardEvent<HTMLTextAreaElement>) => {
      const files: File[] = [];
      for (const item of Array.from(event.clipboardData?.items ?? [])) {
        if (item.kind === "file" && item.type.startsWith("image/")) {
          const file = item.getAsFile();
          if (file) files.push(file);
        }
      }
      if (files.length === 0) return;
      event.preventDefault();
      void ingestBrowserFiles(files);
    },
    [ingestBrowserFiles],
  );

  const handleDragOver = useCallback(
    (event: DragEvent<HTMLFormElement>) => {
      if (!event.dataTransfer.types.includes("Files")) return;
      event.preventDefault();
      if (!isDesktop) setIsDraggingOver(true);
    },
    [isDesktop],
  );

  const handleDragLeave = useCallback(
    (event: DragEvent<HTMLFormElement>) => {
      if (!isDesktop && !event.currentTarget.contains(event.relatedTarget as Node | null)) {
        setIsDraggingOver(false);
      }
    },
    [isDesktop],
  );

  const handleDrop = useCallback(
    (event: DragEvent<HTMLFormElement>) => {
      event.preventDefault();
      if (isDesktop) return;
      setIsDraggingOver(false);
      const files = Array.from(event.dataTransfer.files).filter((f) => f.type.startsWith("image/"));
      if (files.length > 0) void ingestBrowserFiles(files);
    },
    [ingestBrowserFiles, isDesktop],
  );

  const handleMentionKeyDown = useCallback(
    (event: KeyboardEvent<HTMLTextAreaElement>): boolean => {
      if (!mentionOpen || event.nativeEvent.isComposing) return false;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        if (currentMentionKey) setDismissedMentionKey(currentMentionKey);
        return true;
      }
      if (mentionCandidates.length === 0) return false;
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        const delta = event.key === "ArrowDown" ? 1 : -1;
        setMentionHighlightIdx((effectiveHighlightIdx + delta + mentionCandidates.length) % mentionCandidates.length);
        return true;
      }
      if (event.key === "Enter" || event.key === "Tab") {
        const picked = mentionCandidates[effectiveHighlightIdx];
        if (picked) {
          event.preventDefault();
          selectMentionCandidate(picked);
          return true;
        }
      }
      return false;
    },
    [currentMentionKey, effectiveHighlightIdx, mentionCandidates, mentionOpen, selectMentionCandidate],
  );

  return {
    pendingAttachments,
    visionBlocked,
    nextSeqNo,
    isDraggingOver,
    attachmentError,
    clearAttachmentError: () => setAttachmentErrorState(null),
    mentionOpen,
    mentionCandidates,
    mentionHighlightIdx: effectiveHighlightIdx,
    setMentionHighlightIdx,
    dismissMention: () => {
      if (currentMentionKey) setDismissedMentionKey(currentMentionKey);
    },
    applyTextCursorUpdate,
    syncCursorPosition,
    handleCursorKeyUp,
    selectMentionCandidate,
    handleInsertPendingRef,
    handleRemovePending,
    handlePickDesktopImages,
    ingestBrowserFiles,
    handlePaste,
    handleDragOver,
    handleDragLeave,
    handleDrop,
    handleMentionKeyDown,
  };
}
