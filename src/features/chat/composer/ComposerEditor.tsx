import Image from "~icons/lucide/image";
import {
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ClipboardEvent,
  type KeyboardEvent,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";

import { cn } from "@/lib/cn";
import type { PendingImageAttachment } from "@/types/ui-chat";

import {
  clampSelectionToSegments,
  createChipHostStore,
  getEditorSelection,
  parseEditorDom,
  reconcileEditorDom,
  setEditorSelection,
  type EditorSelection,
} from "./composer-editor-dom";
import {
  areComposerSegmentsEqual,
  hasImageRefSegments,
  replaceComposerRange,
  segmentAtOffset,
  segmentsLength,
  serializeComposerSegments,
  sliceComposerSegments,
  type ComposerSegment,
} from "./composer-segments";

export interface ComposerEditorHandle {
  focus: (cursor?: number) => void;
  focusEnd: () => void;
  getSelection: () => EditorSelection;
  setSelection: (start: number, end?: number) => void;
}

export interface ComposerEditorProps {
  editorRef: RefObject<ComposerEditorHandle | null>;
  domRef: RefObject<HTMLDivElement | null>;
  sessionKey: string;
  segments: readonly ComposerSegment[];
  attachments: readonly PendingImageAttachment[];
  placeholder: string;
  ariaControls?: string | undefined;
  ariaActiveDescendant?: string | undefined;
  highlightedAttachmentId: string | null;
  onSegmentsChange: (next: readonly ComposerSegment[]) => void;
  onSelectionChange: (selection: EditorSelection) => void;
  onKeyDown: (event: KeyboardEvent<HTMLDivElement>) => void;
  onPasteImage: (event: ClipboardEvent<HTMLDivElement>) => boolean;
  onHoverAttachment: (attachmentId: string | null) => void;
  onOpenAttachmentLightbox: (attachmentId: string) => void;
}

function ComposerImageChip({
  attachmentId,
  index,
  highlighted,
  onHover,
  onOpenLightbox,
}: {
  attachmentId: string;
  index: number;
  highlighted: boolean;
  onHover: (attachmentId: string | null) => void;
  onOpenLightbox: (attachmentId: string) => void;
}) {
  const hoveredRef = useRef(false);
  const onHoverRef = useRef(onHover);
  useEffect(() => {
    onHoverRef.current = onHover;
  });
  useEffect(() => {
    return () => {
      if (hoveredRef.current) {
        hoveredRef.current = false;
        onHoverRef.current(null);
      }
    };
  }, []);

  const label = `图 ${index}`;
  return (
    <button
      type="button"
      tabIndex={-1}
      data-composer-image-chip={attachmentId}
      data-active={highlighted ? "true" : undefined}
      aria-label={`查看${label}`}
      title={`点击查看${label}`}
      onMouseDown={(event) => event.preventDefault()}
      onMouseEnter={() => {
        hoveredRef.current = true;
        onHover(attachmentId);
      }}
      onMouseLeave={() => {
        hoveredRef.current = false;
        onHover(null);
      }}
      onClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onOpenLightbox(attachmentId);
      }}
      className={cn(
        "inline-flex items-center gap-1 rounded-xs border px-1.5 py-0.5 text-meta font-medium tabular-nums transition-colors duration-140 ease-apple",
        highlighted
          ? "border-accent bg-accent-soft text-accent ring-1 ring-accent"
          : "border-accent-border bg-accent-tint text-accent hover:border-accent hover:bg-accent-soft",
      )}
    >
      <Image size={12} strokeWidth={1.7} aria-hidden className="shrink-0" />
      <span>{label}</span>
    </button>
  );
}

/**
 * 输入舱富文本编辑器（T-144）：
 * - DOM 子树由受控协调器维护（不交给 React 直接协调文本子节点），避免中文 IME 与换行冲突；
 * - 每个已选图片的 `image_ref` 节点托管在 `contentEditable="false"` 的 `<span>` 中并通过 Portal 渲染原子胶囊；
 * - 保留原生 `role="textbox"` 与 `aria-label="输入消息"`，支持纯文本粘贴、Shift+Enter 换行与整块删胶囊。
 */
export function ComposerEditor({
  editorRef,
  domRef,
  sessionKey,
  segments,
  attachments,
  placeholder,
  ariaControls,
  ariaActiveDescendant,
  highlightedAttachmentId,
  onSegmentsChange,
  onSelectionChange,
  onKeyDown,
  onPasteImage,
  onHoverAttachment,
  onOpenAttachmentLightbox,
}: ComposerEditorProps) {
  const [chipStore] = useState(createChipHostStore);
  const [isComposing, setIsComposing] = useState(false);
  const chipHosts = useSyncExternalStore(
    chipStore.subscribe,
    chipStore.getSnapshot,
    chipStore.getSnapshot,
  );

  const isComposingRef = useRef(false);
  const lastSelectionRef = useRef<EditorSelection>({ start: 0, end: 0 });
  const pendingCursorRef = useRef<number | null>(null);
  const latestRef = useRef({ segments, attachments, onSelectionChange });

  const attachmentIndexById = useMemo(() => {
    const map = new Map<string, number>();
    for (let i = 0; i < attachments.length; i += 1) {
      const item = attachments[i];
      if (item) map.set(item.id, i + 1);
    }
    return map;
  }, [attachments]);

  const validAttachmentIds = useMemo(
    () => new Set(attachments.map((item) => item.id)),
    [attachments],
  );

  useEffect(() => {
    latestRef.current = { segments, attachments, onSelectionChange };
  });

  function syncLiveSelection(): EditorSelection {
    const el = domRef.current;
    if (el) {
      const live = getEditorSelection(el);
      if (live) {
        const clamped = clampSelectionToSegments(live, latestRef.current.segments);
        const prev = lastSelectionRef.current;
        lastSelectionRef.current = clamped;
        if (clamped.start !== prev.start || clamped.end !== prev.end) {
          latestRef.current.onSelectionChange(clamped);
        }
        return clamped;
      }
    }
    return clampSelectionToSegments(lastSelectionRef.current, latestRef.current.segments);
  }

  function applyDomCursor(start: number, end: number = start) {
    const el = domRef.current;
    if (!el) return;
    const clamped = clampSelectionToSegments({ start, end }, latestRef.current.segments);
    setEditorSelection(el, clamped.start, clamped.end);
    lastSelectionRef.current = clamped;
    latestRef.current.onSelectionChange(clamped);
  }

  useImperativeHandle(
    editorRef,
    () => ({
      focus(cursor?: number) {
        const el = domRef.current;
        if (!el) return;
        if (cursor !== undefined) {
          pendingCursorRef.current = cursor;
        }
        el.focus();
        if (cursor !== undefined && cursor <= segmentsLength(latestRef.current.segments)) {
          setEditorSelection(el, cursor, cursor);
        }
      },
      focusEnd() {
        const el = domRef.current;
        if (!el) return;
        const end = segmentsLength(latestRef.current.segments);
        pendingCursorRef.current = end;
        el.focus();
        applyDomCursor(end);
      },
      getSelection: syncLiveSelection,
      setSelection(start: number, end?: number) {
        applyDomCursor(start, end ?? start);
      },
    }),
    // eslint-disable-next-line react-hooks/exhaustive-deps -- 经 latestRef 与稳定 ref 读取最新状态，保证 handle 引用稳定
    [domRef],
  );

  useLayoutEffect(() => {
    const el = domRef.current;
    if (!el || isComposingRef.current) return;

    const parsed = parseEditorDom(el, validAttachmentIds);
    const prevHosts = chipStore.getSnapshot();
    const hostsInSync =
      parsed.chipHosts.length === prevHosts.length &&
      parsed.chipHosts.every((host, i) => host.element === prevHosts[i]?.element);
    const segmentsInSync = areComposerSegmentsEqual(parsed.segments, segments);

    if (!segmentsInSync || !hostsInSync || parsed.hasNonCanonicalDom) {
      const wasFocused = document.activeElement === el;
      const fallbackSelection = getEditorSelection(el) ?? lastSelectionRef.current;
      const nextHosts = reconcileEditorDom(el, segments, prevHosts);
      chipStore.setEntries(nextHosts);

      const requestedCursor = pendingCursorRef.current;
      pendingCursorRef.current = null;
      if (requestedCursor !== null) {
        const clamped = clampSelectionToSegments(
          { start: requestedCursor, end: requestedCursor },
          segments,
        );
        lastSelectionRef.current = clamped;
        if (wasFocused) {
          setEditorSelection(el, clamped.start, clamped.end);
        }
        latestRef.current.onSelectionChange(clamped);
      } else {
        const clamped = clampSelectionToSegments(fallbackSelection, segments);
        lastSelectionRef.current = clamped;
        if (wasFocused) {
          setEditorSelection(el, clamped.start, clamped.end);
        }
      }
      return;
    }

    if (pendingCursorRef.current !== null) {
      const requestedCursor = pendingCursorRef.current;
      pendingCursorRef.current = null;
      const clamped = clampSelectionToSegments(
        { start: requestedCursor, end: requestedCursor },
        segments,
      );
      lastSelectionRef.current = clamped;
      if (document.activeElement === el) {
        setEditorSelection(el, clamped.start, clamped.end);
      }
      latestRef.current.onSelectionChange(clamped);
    }
  }, [chipStore, domRef, segments, sessionKey, validAttachmentIds]);

  useEffect(() => {
    const syncSelectionFromDocument = () => {
      const el = domRef.current;
      if (!el || isComposingRef.current) return;
      const live = getEditorSelection(el);
      if (!live) return;
      const prev = lastSelectionRef.current;
      if (live.start !== prev.start || live.end !== prev.end) {
        lastSelectionRef.current = live;
        latestRef.current.onSelectionChange(live);
      }
    };
    document.addEventListener("selectionchange", syncSelectionFromDocument);
    return () => {
      document.removeEventListener("selectionchange", syncSelectionFromDocument);
    };
  }, [domRef]);

  function commitDomSnapshot() {
    const el = domRef.current;
    if (!el) return;
    const parsed = parseEditorDom(el, validAttachmentIds);
    const liveBeforeReconcile = getEditorSelection(el);
    const clampedSelection = liveBeforeReconcile
      ? clampSelectionToSegments(liveBeforeReconcile, parsed.segments)
      : {
          start: segmentsLength(parsed.segments),
          end: segmentsLength(parsed.segments),
        };

    if (parsed.hasNonCanonicalDom) {
      const wasFocused = document.activeElement === el;
      const nextHosts = reconcileEditorDom(el, parsed.segments, chipStore.getSnapshot());
      chipStore.setEntries(nextHosts);
      if (wasFocused) {
        setEditorSelection(el, clampedSelection.start, clampedSelection.end);
      }
    } else {
      chipStore.setEntries(parsed.chipHosts);
    }

    lastSelectionRef.current = clampedSelection;
    onSelectionChange(clampedSelection);
    onSegmentsChange(parsed.segments);
  }

  function handleInput() {
    if (isComposingRef.current) return;
    commitDomSnapshot();
  }

  function handleCompositionStart() {
    isComposingRef.current = true;
    setIsComposing(true);
  }

  function handleCompositionEnd() {
    isComposingRef.current = false;
    setIsComposing(false);
    commitDomSnapshot();
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    onKeyDown(event);
    if (event.defaultPrevented || event.nativeEvent.isComposing || isComposingRef.current) {
      return;
    }

    if (
      event.key === "Enter" &&
      event.shiftKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey
    ) {
      event.preventDefault();
      const sel = syncLiveSelection();
      const { segments: next, cursor } = replaceComposerRange(segments, sel.start, sel.end, [
        { kind: "text", text: "\n" },
      ]);
      pendingCursorRef.current = cursor;
      onSegmentsChange(next);
      return;
    }

    if (
      event.key === "Backspace" &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey
    ) {
      const sel = syncLiveSelection();
      if (sel.start === sel.end && sel.start > 0) {
        if (segmentAtOffset(segments, sel.start - 1)?.kind === "image_ref") {
          event.preventDefault();
          const { segments: next, cursor } = replaceComposerRange(
            segments,
            sel.start - 1,
            sel.start,
            [],
          );
          pendingCursorRef.current = cursor;
          onSegmentsChange(next);
          return;
        }
      } else if (
        sel.start !== sel.end &&
        hasImageRefSegments(sliceComposerSegments(segments, sel.start, sel.end))
      ) {
        event.preventDefault();
        const { segments: next, cursor } = replaceComposerRange(segments, sel.start, sel.end, []);
        pendingCursorRef.current = cursor;
        onSegmentsChange(next);
        return;
      }
    }

    if (
      event.key === "Delete" &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey
    ) {
      const sel = syncLiveSelection();
      if (sel.start === sel.end) {
        if (segmentAtOffset(segments, sel.start)?.kind === "image_ref") {
          event.preventDefault();
          const { segments: next, cursor } = replaceComposerRange(
            segments,
            sel.start,
            sel.start + 1,
            [],
          );
          pendingCursorRef.current = cursor;
          onSegmentsChange(next);
          return;
        }
      } else if (hasImageRefSegments(sliceComposerSegments(segments, sel.start, sel.end))) {
        event.preventDefault();
        const { segments: next, cursor } = replaceComposerRange(segments, sel.start, sel.end, []);
        pendingCursorRef.current = cursor;
        onSegmentsChange(next);
      }
    }
  }

  function handlePaste(event: ClipboardEvent<HTMLDivElement>) {
    if (onPasteImage(event)) {
      return;
    }
    const plain = event.clipboardData?.getData("text/plain");
    if (plain === undefined || plain === null) return;
    event.preventDefault();
    const normalizedText = plain.replace(/\r\n?/g, "\n");
    const sel = syncLiveSelection();
    const { segments: next, cursor } = replaceComposerRange(
      segments,
      sel.start,
      sel.end,
      normalizedText === "" ? [] : [{ kind: "text", text: normalizedText }],
    );
    pendingCursorRef.current = cursor;
    onSegmentsChange(next);
  }

  function handleCopyOrCut(event: ClipboardEvent<HTMLDivElement>, cut: boolean) {
    const sel = syncLiveSelection();
    if (sel.start === sel.end) return;
    const sliced = sliceComposerSegments(segments, sel.start, sel.end);
    if (!hasImageRefSegments(sliced)) return;
    event.preventDefault();
    event.clipboardData?.setData("text/plain", serializeComposerSegments(sliced, attachments));
    if (cut) {
      const { segments: next, cursor } = replaceComposerRange(segments, sel.start, sel.end, []);
      pendingCursorRef.current = cursor;
      onSegmentsChange(next);
    }
  }

  const isEmpty = !isComposing && segments.length === 0;

  return (
    <div className="relative">
      {isEmpty && (
        <span
          aria-hidden
          className="pointer-events-none absolute inset-x-0 top-0 truncate text-body text-fg-tertiary select-none"
        >
          {placeholder}
        </span>
      )}
      <div
        ref={domRef}
        role="textbox"
        aria-multiline="true"
        aria-label="输入消息"
        aria-placeholder={placeholder}
        aria-controls={ariaControls}
        aria-activedescendant={ariaActiveDescendant}
        data-composer-editor
        contentEditable
        suppressContentEditableWarning
        spellCheck={false}
        onInput={handleInput}
        onCompositionStart={handleCompositionStart}
        onCompositionEnd={handleCompositionEnd}
        onKeyDown={handleKeyDown}
        onKeyUp={() => {
          if (!isComposingRef.current) syncLiveSelection();
        }}
        onMouseUp={() => {
          if (!isComposingRef.current) syncLiveSelection();
        }}
        onFocus={() => {
          if (!isComposingRef.current) syncLiveSelection();
        }}
        onPaste={handlePaste}
        onCopy={(event) => handleCopyOrCut(event, false)}
        onCut={(event) => handleCopyOrCut(event, true)}
        className="block max-h-[min(140px,22vh)] min-h-11 w-full overflow-y-auto bg-transparent text-body break-words whitespace-pre-wrap text-fg outline-none"
      />
      {chipHosts.map((host) => {
        const index = attachmentIndexById.get(host.attachmentId);
        if (index === undefined) return null;
        return createPortal(
          <ComposerImageChip
            attachmentId={host.attachmentId}
            index={index}
            highlighted={highlightedAttachmentId === host.attachmentId}
            onHover={onHoverAttachment}
            onOpenLightbox={onOpenAttachmentLightbox}
          />,
          host.element,
          host.key,
        );
      })}
    </div>
  );
}
