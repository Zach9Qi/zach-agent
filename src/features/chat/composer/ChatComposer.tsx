import { AlertCircle, ArrowUp, Eye, ImagePlus, Square, X } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { findEdgeEnabledIndex } from "@/lib/ui/option-navigation";
import { useAutoResizeTextarea } from "@/lib/ui/use-auto-resize-textarea";
import type { SettingsTabId } from "@/types/ui-navigation";

import {
  ComposerAttachmentStrip,
  ImageReferencePopover,
} from "../attachments/AttachmentViews";
import {
  collectSessionAttachments,
  isActiveModelVisionBlocked,
  MAX_IMAGES_PER_MESSAGE,
  pruneRemovedReferencedIds,
} from "../attachments/image-attachments";
import { useComposerAttachments } from "../attachments/use-composer-attachments";
import type {
  ChatApprovalModeSlice,
  ChatConversationSlice,
  ChatRuntimeSlice,
  ChatWorkspaceBindingSlice,
} from "../ChatWorkspace";
import { ModelSwitcher } from "../model-switcher/ModelSwitcher";
import {
  hasVisibleOpenDialog,
  isApprovalModeCycleShortcut,
  nextApprovalMode,
} from "./approval-mode-options";
import { ApprovalModeSwitcher } from "./ApprovalModeSwitcher";
import {
  applyComposerTextChange,
  extractSlashQuery,
  filterSlashCommands,
  findExactSlashCommand,
  getSlashCommand,
  plainDraft,
  resolveComposerSubmission,
  resolveSlashMenuNavigation,
  slashCommandOptionId,
  type SlashCommandContext,
  type SlashCommandId,
} from "./slash-commands";
import { SlashCommandMenu } from "./SlashCommandMenu";
import { WorkspacePicker } from "./WorkspacePicker";

export interface ChatComposerProps {
  sessionKey: string;
  isDesktop: boolean;
  active: boolean;
  runtime: ChatRuntimeSlice;
  conversation: ChatConversationSlice;
  workspace?: ChatWorkspaceBindingSlice;
  approvalMode?: ChatApprovalModeSlice;
  rewindBusy: boolean;
  isManualCompacting: boolean;
  hasPendingApproval: boolean;
  onCancelCompaction: () => void;
  onApprovalModePopoverOpenChange: (open: boolean) => void;
  onOpenSettings: (tab?: SettingsTabId) => void;
}

const NOOP_ASYNC_FALSE = async () => false;
const NOOP_ASYNC_VOID = async () => undefined;
const NOOP = () => undefined;
const EMPTY_STRINGS: readonly string[] = [];

/**
 * 独立悬浮输入舱（T-121）：
 * 承载顶部结构化命令胶囊、自适应 `<textarea>`（保留原生 `textbox` 角色）、`/` 命令说明菜单与底部工具栏。
 */
export function ChatComposer({
  sessionKey,
  isDesktop,
  active,
  runtime,
  conversation,
  workspace,
  approvalMode,
  rewindBusy,
  isManualCompacting,
  hasPendingApproval,
  onCancelCompaction,
  onApprovalModePopoverOpenChange,
  onOpenSettings,
}: ChatComposerProps) {
  const sessionLoading = conversation.loading ?? false;
  const { messages, draft, isStreaming } = conversation;
  const focusComposerSignal = conversation.focusComposerSignal ?? 0;

  const workspaceRoot = workspace?.root ?? null;
  const recentWorkspaces = workspace?.recent ?? EMPTY_STRINGS;
  const workspaceSaving = workspace?.saving ?? false;
  const workspaceError = workspace?.error ?? null;
  const onPickWorkspace = workspace?.onPick ?? NOOP_ASYNC_FALSE;
  const onSelectWorkspace = workspace?.onSelect ?? NOOP_ASYNC_FALSE;
  const onClearWorkspace = workspace?.onClear ?? NOOP_ASYNC_FALSE;
  const onClearWorkspaceError = workspace?.onClearError ?? NOOP;

  const approvalModeSaving = approvalMode?.saving ?? false;
  const approvalModeError = approvalMode?.error ?? null;
  const onClearApprovalModeError = approvalMode?.onClearError ?? NOOP;

  const anchorRef = useRef<HTMLDivElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const handledFocusSignalRef = useRef(focusComposerSignal);
  const menuId = useId();
  const mentionMenuId = useId();

  const [dismissedMenuKey, setDismissedMenuKey] = useState<string | null>(null);
  const [highlightedId, setHighlightedId] = useState<SlashCommandId | null>(null);

  useAutoResizeTextarea(textareaRef, draft.text);

  // 回退确认弹窗关闭并提交新消息列表后，由单调递增信号驱动聚焦输入框并将光标移至文末，
  // 晚于 Dialog 卸载清理阶段执行，避免 previousFocusRef 回焦抢占焦点（ADR-0023 第 5 节）；
  // 记录已处理信号值，避免切入设置页再返回重新挂载时无端抢焦。
  useEffect(() => {
    if (focusComposerSignal <= handledFocusSignalRef.current) return;
    handledFocusSignalRef.current = focusComposerSignal;
    const textarea = textareaRef.current;
    if (!textarea) return;
    textarea.focus();
    const length = textarea.value.length;
    textarea.setSelectionRange(length, length);
  }, [focusComposerSignal]);

  const commandContext = useMemo<SlashCommandContext>(
    () => ({
      isDesktop,
      hasMessages: messages.length > 0,
      isStreaming,
      isManualCompacting,
      sessionLoading,
      workspaceSaving,
      approvalModeSaving,
      rewindBusy,
    }),
    [
      approvalModeSaving,
      isDesktop,
      isManualCompacting,
      isStreaming,
      messages.length,
      rewindBusy,
      sessionLoading,
      workspaceSaving,
    ],
  );

  const activeCommand = draft.commandId !== null ? getSlashCommand(draft.commandId) : null;
  const activeCommandAvailability = activeCommand
    ? activeCommand.evaluateAvailability(commandContext)
    : null;

  const isComposerBusy =
    isStreaming ||
    isManualCompacting ||
    sessionLoading ||
    workspaceSaving ||
    approvalModeSaving ||
    rewindBusy;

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
  const activeDescendantId =
    menuOpen && highlightedItem
      ? slashCommandOptionId(menuId, highlightedItem.definition.id)
      : undefined;

  const baseComposerReady = isDesktop && !isComposerBusy;

  const sessionAttachments = useMemo(() => collectSessionAttachments(messages), [messages]);
  const img = useComposerAttachments({
    sessionKey,
    isDesktop,
    active,
    disabled: isComposerBusy,
    slashMenuOpen: menuOpen,
    draft,
    sessionAttachments,
    textareaRef,
    onDraftChange: conversation.onDraftChange,
  });
  const visionBlocked = useMemo(
    () =>
      isActiveModelVisionBlocked(
        runtime.status,
        img.pendingAttachments.length,
        draft.referencedAttachmentIds ?? [],
        sessionAttachments,
      ),
    [draft.referencedAttachmentIds, img.pendingAttachments.length, runtime.status, sessionAttachments],
  );

  const submission = resolveComposerSubmission(draft);
  const canSend =
    activeCommandAvailability !== null
      ? baseComposerReady && activeCommandAvailability.enabled
      : baseComposerReady && !visionBlocked && submission.kind !== "blocked";

  function activateSlashCommand(commandId: SlashCommandId) {
    setDismissedMenuKey(null);
    setHighlightedId(null);
    conversation.onDraftChange({
      commandId,
      text: "",
      ...(draft.attachments?.length ? { attachments: draft.attachments } : {}),
      ...(draft.referencedAttachmentIds?.length
        ? { referencedAttachmentIds: draft.referencedAttachmentIds }
        : {}),
    });
    textareaRef.current?.focus();
  }

  function exitCommandMode() {
    setDismissedMenuKey(draft.text !== "" ? `${sessionKey}:${draft.text}` : null);
    setHighlightedId(null);
    conversation.onDraftChange({
      ...plainDraft(draft.text),
      ...(draft.attachments?.length ? { attachments: draft.attachments } : {}),
      ...(draft.referencedAttachmentIds?.length
        ? { referencedAttachmentIds: draft.referencedAttachmentIds }
        : {}),
    });
    textareaRef.current?.focus();
  }

  function handleTextChange(nextText: string) {
    setDismissedMenuKey(null);
    const prunedRefs = pruneRemovedReferencedIds(
      nextText,
      draft.referencedAttachmentIds,
      sessionAttachments,
    );
    const baseDraft =
      prunedRefs === draft.referencedAttachmentIds
        ? draft
        : {
            commandId: draft.commandId,
            text: draft.text,
            ...(draft.attachments?.length ? { attachments: draft.attachments } : {}),
            ...(prunedRefs ? { referencedAttachmentIds: prunedRefs } : {}),
          };
    conversation.onDraftChange(applyComposerTextChange(baseDraft, nextText));
  }

  function submitDraft() {
    if (!canSend) return;
    img.clearAttachmentError();
    conversation.onSend();
  }

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    submitDraft();
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (img.handleMentionKeyDown(event)) return;
    if (isApprovalModeCycleShortcut(event)) {
      if (menuOpen) {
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
      const target = event.currentTarget;
      if (target.selectionStart === 0 && target.selectionEnd === 0) {
        event.preventDefault();
        exitCommandMode();
        return;
      }
    }

    if (event.key === "Escape" && (isStreaming || isManualCompacting)) {
      event.preventDefault();
      event.stopPropagation();
      if (isStreaming) {
        conversation.onStop();
      } else {
        onCancelCompaction();
      }
      return;
    }

    if (
      event.key === "Escape" &&
      !event.nativeEvent.isComposing &&
      activeCommand !== null &&
      !menuOpen
    ) {
      event.preventDefault();
      event.stopPropagation();
      exitCommandMode();
      return;
    }

    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      if (menuOpen) {
        const exactCommand = findExactSlashCommand(draft.text);
        const isExactCommandHighlighted =
          exactCommand !== null &&
          (highlightedItem === null || highlightedItem.definition.id === exactCommand.id);
        if (isExactCommandHighlighted) {
          submitDraft();
          return;
        }
        if (highlightedItem && !highlightedItem.disabled) {
          activateSlashCommand(highlightedItem.definition.id);
        }
        return;
      }
      submitDraft();
    }
  }

  const placeholder = !isDesktop
    ? "桌面应用中可发送消息"
    : isManualCompacting
      ? "正在压缩上下文…"
      : hasPendingApproval
        ? "请先处理上方审批请求"
        : activeCommand !== null
          ? activeCommand.composerPlaceholder
          : "输入消息…";

  const submitLabel = activeCommand !== null ? activeCommand.submitLabel : "发送";

  return (
    <div ref={anchorRef} className="relative">
      <SlashCommandMenu
        open={menuOpen}
        menuId={menuId}
        anchorRef={anchorRef}
        dismissAnchorRef={textareaRef}
        items={menuItems}
        highlightedIndex={highlightedIndex}
        onHighlight={(index) => {
          const item = menuItems[index];
          if (item && !item.disabled) {
            setHighlightedId(item.definition.id);
          }
        }}
        onSelect={activateSlashCommand}
        onDismiss={() => {
          if (currentMenuKey !== null) {
            setDismissedMenuKey(currentMenuKey);
          }
        }}
      />

      <ImageReferencePopover
        open={img.mentionOpen}
        menuId={mentionMenuId}
        anchorRef={anchorRef}
        dismissAnchorRef={textareaRef}
        candidates={img.mentionCandidates}
        highlightedIndex={img.mentionHighlightIdx}
        onHighlight={img.setMentionHighlightIdx}
        onSelect={img.selectMentionCandidate}
        onDismiss={img.dismissMention}
      />

      <form
        onSubmit={handleSubmit}
        onDragOver={img.handleDragOver}
        onDragLeave={img.handleDragLeave}
        onDrop={img.handleDrop}
        className={cn(
          "rounded-lg bg-surface-raised px-3 pt-3 pb-2.5 shadow-composer focus-within:ring-1 focus-within:ring-accent @lg:px-4",
          img.isDraggingOver && "ring-1 ring-accent",
        )}
      >
        <ComposerAttachmentStrip
          items={img.pendingAttachments}
          startSeqNo={img.nextSeqNo}
          error={img.attachmentError}
          onInsertRef={img.handleInsertPendingRef}
          onRemove={img.handleRemovePending}
          onClearError={img.clearAttachmentError}
        />
        {activeCommand !== null && (
          <div
            data-composer-command-bar
            className="mb-2 flex min-w-0 items-center gap-2 border-b border-hairline pb-2"
          >
            <span
              data-composer-command-chip={activeCommand.id}
              className="inline-flex shrink-0 items-center gap-1 rounded-xs border border-accent-border bg-accent-tint px-1.5 py-0.5 font-mono text-meta font-medium text-accent"
            >
              <span>{activeCommand.command}</span>
              <button
                type="button"
                aria-label="退出命令"
                title="退出命令（Backspace / Esc）"
                onClick={exitCommandMode}
                className="inline-flex size-4 items-center justify-center rounded-xs text-accent transition-colors duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
              >
                <X size={11} strokeWidth={1.8} aria-hidden />
              </button>
            </span>
            <span className="min-w-0 flex-1 truncate text-meta text-fg-secondary">
              {activeCommand.description}
            </span>
            {activeCommandAvailability &&
              !activeCommandAvailability.enabled &&
              activeCommandAvailability.disabledReason && (
                <span className="shrink-0 text-meta text-fg-secondary">
                  {activeCommandAvailability.disabledReason}
                </span>
              )}
          </div>
        )}

        <textarea
          ref={textareaRef}
          aria-label="输入消息"
          aria-controls={menuOpen ? menuId : img.mentionOpen ? mentionMenuId : undefined}
          aria-activedescendant={activeDescendantId}
          rows={1}
          value={draft.text}
          onChange={(event) => {
            handleTextChange(event.target.value);
            img.applyTextCursorUpdate(event.currentTarget);
          }}
          onClick={(event) => img.syncCursorPosition(event.currentTarget)}
          onKeyUp={img.handleCursorKeyUp}
          onPaste={img.handlePaste}
          onKeyDown={handleKeyDown}
          placeholder={placeholder}
          className="block max-h-[min(140px,22vh)] min-h-11 w-full resize-none overflow-y-auto bg-transparent text-body text-fg outline-none placeholder:text-fg-tertiary"
        />

        {visionBlocked && (
          <p
            data-vision-blocked-hint
            role="status"
            className="mt-1.5 flex items-center gap-1.5 rounded-sm bg-warning-soft px-2.5 py-1 text-meta text-warning"
          >
            <AlertCircle size={13} strokeWidth={1.6} aria-hidden className="shrink-0" />
            <span>当前模型不支持图片输入，请切换支持视觉的模型后发送。</span>
          </p>
        )}

        {approvalMode?.mode === "read_only" && (
          <p
            data-read-only-hint
            title="仅查看模式：允许只读检查，禁止修改文件与执行命令"
            className="mt-1.5 flex items-center gap-1.5 truncate text-meta text-fg-secondary"
          >
            <Eye size={12} strokeWidth={1.6} aria-hidden className="shrink-0" />
            <span className="truncate">仅查看模式：禁止修改文件与执行命令</span>
          </p>
        )}

        <div className="mt-2 flex min-w-0 items-center gap-1.5 border-t border-hairline pt-2">
          <div className="flex min-w-0 flex-1 items-center gap-1.5">
            {!isDesktop && (
              <input
                ref={fileInputRef}
                type="file"
                accept="image/png,image/jpeg,image/webp,image/gif"
                multiple
                className="hidden"
                onChange={(event) => {
                  const files = Array.from(event.target.files ?? []);
                  event.target.value = "";
                  void img.ingestBrowserFiles(files);
                }}
              />
            )}
            <Button
              variant="plain"
              size="icon-sm"
              aria-label="添加图片"
              title="添加图片"
              disabled={isComposerBusy || img.pendingAttachments.length >= MAX_IMAGES_PER_MESSAGE}
              onClick={() => {
                if (isDesktop) {
                  void img.handlePickDesktopImages();
                } else {
                  fileInputRef.current?.click();
                }
              }}
            >
              <ImagePlus size={15} strokeWidth={1.6} aria-hidden />
            </Button>
            <ModelSwitcher
              isDesktop={isDesktop}
              active={active}
              runtimeStatus={runtime.status}
              runtimeLoading={runtime.loading}
              onSelectModel={runtime.onSelectModel ?? NOOP_ASYNC_VOID}
              onSetReasoningEffort={runtime.onSetReasoningEffort ?? NOOP_ASYNC_VOID}
              onSetModelFavorite={runtime.onSetModelFavorite ?? NOOP_ASYNC_VOID}
              onOpenSettings={() => onOpenSettings("providers")}
            />
            <WorkspacePicker
              key={sessionKey}
              isDesktop={isDesktop}
              active={active}
              workspaceRoot={workspaceRoot}
              recentWorkspaces={recentWorkspaces}
              disabled={isStreaming || isManualCompacting || sessionLoading || approvalModeSaving}
              saving={workspaceSaving}
              error={workspaceError}
              onPickDirectory={onPickWorkspace}
              onSelectWorkspace={onSelectWorkspace}
              onClearWorkspace={onClearWorkspace}
              onClearError={onClearWorkspaceError}
            />
            {approvalMode && (
              <ApprovalModeSwitcher
                key={`approval-mode:${sessionKey}`}
                isDesktop={isDesktop}
                active={active}
                mode={approvalMode.mode}
                disabled={
                  isStreaming ||
                  isManualCompacting ||
                  sessionLoading ||
                  rewindBusy ||
                  workspaceSaving
                }
                saving={approvalModeSaving}
                error={approvalModeError}
                onSelectMode={approvalMode.onSelect ?? NOOP_ASYNC_FALSE}
                onClearError={onClearApprovalModeError}
                onOpenChange={onApprovalModePopoverOpenChange}
              />
            )}
          </div>
          {isStreaming ? (
            <Button
              variant={hasPendingApproval ? "outline" : "ink"}
              aria-label="停止生成"
              className="size-8 shrink-0 rounded-full"
              onClick={conversation.onStop}
            >
              <Square size={12} strokeWidth={1.6} aria-hidden className="fill-current" />
            </Button>
          ) : isManualCompacting ? (
            <Button
              variant="ink"
              aria-label="停止压缩"
              className="size-8 shrink-0 rounded-full"
              onClick={onCancelCompaction}
            >
              <Square size={12} strokeWidth={1.6} aria-hidden className="fill-current" />
            </Button>
          ) : (
            <Button
              type="submit"
              variant="ink"
              aria-label={submitLabel}
              title={submitLabel}
              disabled={!canSend}
              className="size-8 shrink-0 rounded-full"
            >
              <ArrowUp size={16} strokeWidth={1.8} aria-hidden />
            </Button>
          )}
        </div>
      </form>
    </div>
  );
}
