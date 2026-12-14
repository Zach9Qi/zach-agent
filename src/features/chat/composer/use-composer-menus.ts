import { useId, useMemo, useState, type KeyboardEvent, type RefObject } from "react";

import { findEdgeEnabledIndex } from "@/lib/ui/option-navigation";
import type { PendingImageAttachment } from "@/types/ui-chat";

import type { ChatApprovalModeSlice } from "../ChatWorkspace";
import {
  hasVisibleOpenDialog,
  isApprovalModeCycleShortcut,
  nextApprovalMode,
} from "./approval-mode-options";
import type { EditorSelection } from "./composer-editor-dom";
import {
  extractImageRefQuery,
  filterPendingImageCandidates,
  insertImageRefSegment,
  resolveImageMenuNavigation,
  type ComposerSegment,
} from "./composer-segments";
import type { ComposerEditorHandle } from "./ComposerEditor";
import {
  applyComposerSegmentsChange,
  extractSlashQuery,
  filterSlashCommands,
  findExactSlashCommand,
  getSlashCommand,
  plainDraft,
  resolveSlashMenuNavigation,
  slashCommandOptionId,
  type ComposerDraft,
  type SlashCommandContext,
  type SlashCommandId,
} from "./slash-commands";

export interface UseComposerMenusOptions {
  sessionKey: string;
  isDesktop: boolean;
  active: boolean;
  isComposerBusy: boolean;
  isStreaming: boolean;
  isManualCompacting: boolean;
  sessionLoading: boolean;
  workspaceSaving: boolean;
  approvalModeSaving: boolean;
  rewindBusy: boolean;
  hasMessages: boolean;
  draft: ComposerDraft;
  segments: readonly ComposerSegment[];
  pendingAttachments: readonly PendingImageAttachment[];
  clampedSelection: EditorSelection;
  editorRef: RefObject<ComposerEditorHandle | null>;
  approvalMode?: ChatApprovalModeSlice | undefined;
  onDraftChange: (next: ComposerDraft) => void;
  onStop: () => void;
  onCancelCompaction: () => void;
  onSubmitDraft: () => void;
}

/**
 * 协调输入舱的 `/` 斜杠命令菜单、`#` 待发图片选择菜单与全局键盘路由（T-121 / T-144）。
 */
export function useComposerMenus({
  sessionKey,
  isDesktop,
  active,
  isComposerBusy,
  isStreaming,
  isManualCompacting,
  sessionLoading,
  workspaceSaving,
  approvalModeSaving,
  rewindBusy,
  hasMessages,
  draft,
  segments,
  pendingAttachments,
  clampedSelection,
  editorRef,
  approvalMode,
  onDraftChange,
  onStop,
  onCancelCompaction,
  onSubmitDraft,
}: UseComposerMenusOptions) {
  const menuId = useId();
  const imageMenuId = useId();

  const [dismissedMenuKey, setDismissedMenuKey] = useState<string | null>(null);
  const [highlightedId, setHighlightedId] = useState<SlashCommandId | null>(null);
  const [dismissedImageMenuKey, setDismissedImageMenuKey] = useState<string | null>(null);
  const [highlightedImageId, setHighlightedImageId] = useState<string | null>(null);

  const commandContext = useMemo<SlashCommandContext>(
    () => ({
      isDesktop,
      hasMessages,
      isStreaming,
      isManualCompacting,
      sessionLoading,
      workspaceSaving,
      approvalModeSaving,
      rewindBusy,
    }),
    [
      approvalModeSaving,
      hasMessages,
      isDesktop,
      isManualCompacting,
      isStreaming,
      rewindBusy,
      sessionLoading,
      workspaceSaving,
    ],
  );

  const activeCommand = draft.commandId !== null ? getSlashCommand(draft.commandId) : null;
  const activeCommandAvailability = activeCommand
    ? activeCommand.evaluateAvailability(commandContext)
    : null;

  const slashQuery = extractSlashQuery(draft);
  const currentMenuKey = slashQuery !== null ? `${sessionKey}:${draft.text}` : null;
  const menuSuppressed = !active || isComposerBusy;

  // 切离对话页或进入运行/压缩/保存/回退态时立即收敛菜单，并在恢复前台后保持关闭，避免意外弹回。
  if (menuSuppressed && currentMenuKey !== null && dismissedMenuKey !== currentMenuKey) {
    setDismissedMenuKey(currentMenuKey);
  }

  const menuOpen =
    !menuSuppressed && currentMenuKey !== null && dismissedMenuKey !== currentMenuKey;

  const menuItems = useMemo(
    () => (slashQuery !== null ? filterSlashCommands(slashQuery, commandContext) : []),
    [commandContext, slashQuery],
  );

  const highlightedIndex = useMemo(() => {
    if (!menuOpen || menuItems.length === 0) return -1;
    if (highlightedId !== null) {
      const idx = menuItems.findIndex(
        (item) => item.definition.id === highlightedId && !item.disabled,
      );
      if (idx >= 0) return idx;
    }
    return findEdgeEnabledIndex(menuItems, true);
  }, [highlightedId, menuItems, menuOpen]);

  const highlightedItem = highlightedIndex >= 0 ? (menuItems[highlightedIndex] ?? null) : null;

  const imageQuery = useMemo(() => {
    if (draft.commandId !== null || pendingAttachments.length === 0 || menuOpen) {
      return null;
    }
    return extractImageRefQuery(segments, clampedSelection.start, clampedSelection.end);
  }, [
    clampedSelection.end,
    clampedSelection.start,
    draft.commandId,
    menuOpen,
    pendingAttachments.length,
    segments,
  ]);

  const imageCandidates = useMemo(
    () =>
      imageQuery !== null ? filterPendingImageCandidates(pendingAttachments, imageQuery.query) : [],
    [imageQuery, pendingAttachments],
  );

  const currentImageMenuKey =
    imageQuery !== null && imageCandidates.length > 0
      ? `${sessionKey}:${imageQuery.replaceStart}:${imageQuery.replaceEnd}:${imageQuery.query}`
      : null;

  if (
    menuSuppressed &&
    currentImageMenuKey !== null &&
    dismissedImageMenuKey !== currentImageMenuKey
  ) {
    setDismissedImageMenuKey(currentImageMenuKey);
  }

  const imageMenuOpen =
    !menuSuppressed &&
    currentImageMenuKey !== null &&
    dismissedImageMenuKey !== currentImageMenuKey &&
    imageCandidates.length > 0;

  const highlightedImageIndex = useMemo(() => {
    if (!imageMenuOpen || imageCandidates.length === 0) return -1;
    if (highlightedImageId !== null) {
      const idx = imageCandidates.findIndex((item) => item.attachment.id === highlightedImageId);
      if (idx >= 0) return idx;
    }
    return 0;
  }, [highlightedImageId, imageCandidates, imageMenuOpen]);

  const highlightedImageCandidate =
    highlightedImageIndex >= 0 ? (imageCandidates[highlightedImageIndex] ?? null) : null;

  const activeControlsId = menuOpen ? menuId : imageMenuOpen ? imageMenuId : undefined;
  const activeDescendantId =
    menuOpen && highlightedItem
      ? slashCommandOptionId(menuId, highlightedItem.definition.id)
      : imageMenuOpen && highlightedImageCandidate
        ? `${imageMenuId}-option-${highlightedImageCandidate.attachment.id}`
        : undefined;

  const baseComposerReady = isDesktop && !isComposerBusy;

  function clearDismissedMenus() {
    setDismissedMenuKey(null);
    setDismissedImageMenuKey(null);
  }

  function activateSlashCommand(commandId: SlashCommandId) {
    setDismissedMenuKey(null);
    setHighlightedId(null);
    setDismissedImageMenuKey(null);
    setHighlightedImageId(null);
    onDraftChange({
      commandId,
      text: "",
      ...(draft.attachments?.length ? { attachments: draft.attachments } : {}),
    });
    editorRef.current?.focus(0);
  }

  function exitCommandMode() {
    setDismissedMenuKey(draft.text !== "" ? `${sessionKey}:${draft.text}` : null);
    setHighlightedId(null);
    onDraftChange({
      ...plainDraft(draft.text),
      ...(draft.segments?.length ? { segments: draft.segments } : {}),
      ...(draft.attachments?.length ? { attachments: draft.attachments } : {}),
    });
    editorRef.current?.focus();
  }

  function selectImageRefCandidate(attachmentId: string) {
    if (imageQuery === null) return;
    const { segments: nextSegments, cursor } = insertImageRefSegment(
      segments,
      imageQuery.replaceStart,
      imageQuery.replaceEnd,
      attachmentId,
    );
    setDismissedImageMenuKey(null);
    setHighlightedImageId(null);
    onDraftChange(applyComposerSegmentsChange(draft, nextSegments));
    editorRef.current?.focus(cursor);
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (isApprovalModeCycleShortcut(event)) {
      if (menuOpen || imageMenuOpen) {
        event.preventDefault();
        return;
      }
      if (active && baseComposerReady && approvalMode?.onSelect && !hasVisibleOpenDialog()) {
        event.preventDefault();
        void approvalMode.onSelect(nextApprovalMode(approvalMode.mode));
      }
      return;
    }

    if (
      imageMenuOpen &&
      event.key === "Tab" &&
      !event.shiftKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.nativeEvent.isComposing
    ) {
      if (highlightedImageCandidate) {
        event.preventDefault();
        selectImageRefCandidate(highlightedImageCandidate.attachment.id);
      }
      return;
    }

    if (
      imageMenuOpen &&
      imageCandidates.length > 0 &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.nativeEvent.isComposing
    ) {
      const nav = resolveImageMenuNavigation(
        event.key,
        imageCandidates.length,
        highlightedImageIndex,
      );
      if (nav.handled) {
        event.preventDefault();
        const target = imageCandidates[nav.targetIndex];
        if (target) setHighlightedImageId(target.attachment.id);
        return;
      }
    }

    if (
      menuOpen &&
      event.key === "Tab" &&
      !event.shiftKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.nativeEvent.isComposing
    ) {
      if (highlightedItem && !highlightedItem.disabled) {
        event.preventDefault();
        activateSlashCommand(highlightedItem.definition.id);
      }
      return;
    }

    if (
      menuOpen &&
      menuItems.length > 0 &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.nativeEvent.isComposing
    ) {
      const nav = resolveSlashMenuNavigation(event.key, menuItems, highlightedIndex);
      if (nav.handled) {
        event.preventDefault();
        if (nav.targetIndex >= 0) {
          setHighlightedId(menuItems[nav.targetIndex]?.definition.id ?? null);
        }
        return;
      }
    }

    if (
      activeCommand !== null &&
      event.key === "Backspace" &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.nativeEvent.isComposing
    ) {
      const sel = editorRef.current?.getSelection();
      if (sel && sel.start === 0 && sel.end === 0) {
        event.preventDefault();
        exitCommandMode();
        return;
      }
    }

    if (event.key === "Escape" && (isStreaming || isManualCompacting)) {
      event.preventDefault();
      event.stopPropagation();
      if (isStreaming) {
        onStop();
      } else {
        onCancelCompaction();
      }
      return;
    }

    if (
      event.key === "Escape" &&
      !event.nativeEvent.isComposing &&
      activeCommand !== null &&
      !menuOpen &&
      !imageMenuOpen
    ) {
      event.preventDefault();
      event.stopPropagation();
      exitCommandMode();
      return;
    }

    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      if (imageMenuOpen) {
        if (highlightedImageCandidate) {
          selectImageRefCandidate(highlightedImageCandidate.attachment.id);
        }
        return;
      }
      if (menuOpen) {
        const exactCommand = findExactSlashCommand(draft.text);
        const isExactCommandHighlighted =
          exactCommand !== null &&
          (highlightedItem === null || highlightedItem.definition.id === exactCommand.id);
        if (isExactCommandHighlighted) {
          onSubmitDraft();
          return;
        }
        if (highlightedItem && !highlightedItem.disabled) {
          activateSlashCommand(highlightedItem.definition.id);
        }
        return;
      }
      onSubmitDraft();
    }
  }

  return {
    activeCommand,
    activeCommandAvailability,
    activeControlsId,
    activeDescendantId,
    slashMenu: {
      open: menuOpen,
      menuId,
      items: menuItems,
      highlightedIndex,
      onHighlight: (index: number) => {
        const item = menuItems[index];
        if (item && !item.disabled) {
          setHighlightedId(item.definition.id);
        }
      },
      onSelect: activateSlashCommand,
      onDismiss: () => {
        if (currentMenuKey !== null) {
          setDismissedMenuKey(currentMenuKey);
        }
      },
    },
    imageMenu: {
      open: imageMenuOpen,
      menuId: imageMenuId,
      items: imageCandidates,
      highlightedIndex: highlightedImageIndex,
      highlightedAttachmentId: imageMenuOpen
        ? (highlightedImageCandidate?.attachment.id ?? null)
        : null,
      onHighlight: (index: number) => {
        const candidate = imageCandidates[index];
        if (candidate) {
          setHighlightedImageId(candidate.attachment.id);
        }
      },
      onSelect: selectImageRefCandidate,
      onDismiss: () => {
        if (currentImageMenuKey !== null) {
          setDismissedImageMenuKey(currentImageMenuKey);
        }
      },
    },
    exitCommandMode,
    clearDismissedMenus,
    handleKeyDown,
  };
}
