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
  type RefObject,
} from "react";

import { normalizeIpcError, pickImageFiles, watchImageDrops } from "@/services/chat";
import type { PickedImageFileDto, SessionAttachmentDto } from "@/types/ipc-chat";
import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { PendingImageAttachment } from "@/types/ui-chat";

import type { ComposerDraft } from "../composer/slash-commands";
import {
  insertPendingImageRef,
  isActiveModelVisionBlocked,
  MAX_IMAGES_PER_MESSAGE,
  mergePendingAttachments,
  normalizeBrowserFile,
  normalizePickedImage,
} from "./image-attachments";

export interface AttachmentUiContextValue {
  openLightbox: (attachment: SessionAttachmentDto, index?: number) => void;
  ensureAttachmentData: (attachment: { id: string }) => void;
  getCachedDataUrl: (attachment: { id: string }) => {
    status: "loading" | "active" | "missing" | "error";
    dataUrl: string | null;
  };
}

const DEFAULT_ATTACHMENT_UI: AttachmentUiContextValue = {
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
  draft: ComposerDraft;
  runtimeStatus: RuntimeStatusDto | null;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  onDraftChange: (next: ComposerDraft) => void;
}

export function useComposerAttachments({
  sessionKey,
  isDesktop,
  active,
  disabled,
  draft,
  runtimeStatus,
  textareaRef,
  onDraftChange,
}: UseComposerAttachmentsOptions) {
  const [isDraggingOver, setIsDraggingOver] = useState(false);
  const [attachmentErrorState, setAttachmentErrorState] = useState<{
    sessionKey: string;
    message: string;
  } | null>(null);

  const attachmentError =
    attachmentErrorState?.sessionKey === sessionKey ? attachmentErrorState.message : null;
  const setSessionAttachmentError = useCallback((targetSessionKey: string, message: string | null) => {
    setAttachmentErrorState(message ? { sessionKey: targetSessionKey, message } : null);
  }, []);

  const stateRef = useRef({ draft, sessionKey, onDraftChange, disabled });
  useEffect(() => {
    stateRef.current = { draft, sessionKey, onDraftChange, disabled };
  });

  const pendingAttachments = useMemo(() => draft.attachments ?? [], [draft.attachments]);
  const visionBlocked = useMemo(
    () => isActiveModelVisionBlocked(runtimeStatus, pendingAttachments.length),
    [pendingAttachments.length, runtimeStatus],
  );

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

  const focusWithCursor = useCallback(
    (cursor: number) => {
      requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        el.setSelectionRange(cursor, cursor);
      });
    },
    [textareaRef],
  );

  const handleInsertPendingRef = useCallback(
    (index: number) => {
      const el = textareaRef.current;
      const start = el?.selectionStart ?? draft.text.length;
      const end = el?.selectionEnd ?? start;
      const { text, cursor } = insertPendingImageRef(draft.text, start, end, index);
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
      });
    },
    [draft.commandId, draft.text, onDraftChange, pendingAttachments, setSessionAttachmentError],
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

  return {
    pendingAttachments,
    visionBlocked,
    isDraggingOver,
    attachmentError,
    clearAttachmentError: () => setAttachmentErrorState(null),
    handleInsertPendingRef,
    handleRemovePending,
    handlePickDesktopImages,
    ingestBrowserFiles,
    handlePaste,
    handleDragOver,
    handleDragLeave,
    handleDrop,
  };
}
