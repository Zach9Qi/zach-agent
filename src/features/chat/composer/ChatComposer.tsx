import AlertCircle from "~icons/lucide/alert-circle";
import ArrowUp from "~icons/lucide/arrow-up";
import Eye from "~icons/lucide/eye";
import ImagePlus from "~icons/lucide/image-plus";
import Square from "~icons/lucide/square";
import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import type { ImageAttachmentInput } from "@/types/ipc-chat";
import type { SettingsTabId } from "@/types/ui-navigation";

import { ComposerAttachmentStrip } from "../attachments/AttachmentViews";
import {
  MAX_IMAGES_PER_MESSAGE,
  resolvePendingAttachmentUrl,
} from "../attachments/image-attachments";
import { useAttachmentUi, useComposerAttachments } from "../attachments/use-composer-attachments";
import type {
  ChatApprovalModeSlice,
  ChatConversationSlice,
  ChatPresetSlice,
  ChatPromptAssetsSlice,
  ChatRuntimeSlice,
  ChatWorkspaceBindingSlice,
} from "../ChatWorkspace";
import { ModelSwitcher } from "../model-switcher/ModelSwitcher";
import { ApprovalModeSwitcher } from "./ApprovalModeSwitcher";
import { clampSelectionToSegments, type EditorSelection } from "./composer-editor-dom";
import { segmentsFromTextOrSegments, type ComposerSegment } from "./composer-segments";
import { ComposerCommandBar } from "./ComposerCommandBar";
import { ComposerEditor, type ComposerEditorHandle } from "./ComposerEditor";
import { ImageRefMenu } from "./ImageRefMenu";
import { PresetSwitcher } from "./PresetSwitcher";
import {
  applyComposerSegmentsChange,
  materializePlainSlashDraft,
  resolveComposerSubmission,
  updateDraftTemplateArg,
} from "./slash-commands";
import { SlashCommandMenu } from "./SlashCommandMenu";
import { useComposerMenus } from "./use-composer-menus";
import { WorkspacePicker } from "./WorkspacePicker";

export interface ChatComposerProps {
  sessionKey: string;
  isDesktop: boolean;
  active: boolean;
  runtime: ChatRuntimeSlice;
  conversation: ChatConversationSlice;
  workspace?: ChatWorkspaceBindingSlice;
  approvalMode?: ChatApprovalModeSlice & { onOpenChange?: (open: boolean) => void };
  preset?: ChatPresetSlice & { onOpenChange?: (open: boolean) => void };
  promptAssets?: ChatPromptAssetsSlice;
  rewindBusy: boolean;
  isManualCompacting: boolean;
  hasPendingApproval: boolean;
  onCancelCompaction: () => void;
  onOpenSettings: (tab?: SettingsTabId) => void;
  onOpenPromptSettings?: () => void;
}

const NOOP_ASYNC_FALSE = async () => false;
const NOOP_ASYNC_VOID = async () => undefined;
const NOOP = () => undefined;
const EMPTY_STRINGS: readonly string[] = [];

/**
 * 独立悬浮输入舱（T-121 / T-144）：
 * 承载顶部待发图片条、结构化命令胶囊、带原子图片胶囊的富文本输入器（保留 `textbox` 角色）、
 * `/` 斜杠命令菜单、`#` 待发图片菜单与底部工具栏。
 */
export function ChatComposer({
  sessionKey,
  isDesktop,
  active,
  runtime,
  conversation,
  workspace,
  approvalMode,
  preset,
  promptAssets,
  rewindBusy,
  isManualCompacting,
  hasPendingApproval,
  onCancelCompaction,
  onOpenSettings,
  onOpenPromptSettings,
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

  const presetSaving = preset?.saving ?? false;
  const presetError = preset?.error ?? null;
  const onClearPresetError = preset?.onClearError ?? NOOP;

  const anchorRef = useRef<HTMLDivElement>(null);
  const editorRef = useRef<ComposerEditorHandle | null>(null);
  const editorDomRef = useRef<HTMLDivElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const handledFocusSignalRef = useRef(focusComposerSignal);

  const [editorSelection, setEditorSelection] = useState<EditorSelection>({ start: 0, end: 0 });
  const [hoverState, setHoverState] = useState<{
    readonly attachmentId: string;
    readonly source: "chip" | "thumb";
  } | null>(null);

  const { openLightbox } = useAttachmentUi();

  const segments = useMemo(
    () => segmentsFromTextOrSegments(draft.text, draft.segments),
    [draft.segments, draft.text],
  );
  const clampedSelection = useMemo(
    () => clampSelectionToSegments(editorSelection, segments),
    [editorSelection, segments],
  );

  // 回退确认弹窗关闭并提交新消息列表后，由单调递增信号驱动聚焦输入框并将光标移至文末，
  // 晚于 Dialog 卸载清理阶段执行，避免 previousFocusRef 回焦抢占焦点（ADR-0023 第 5 节）；
  // 记录已处理信号值，避免切入设置页再返回重新挂载时无端抢焦。
  useEffect(() => {
    if (focusComposerSignal <= handledFocusSignalRef.current) return;
    handledFocusSignalRef.current = focusComposerSignal;
    editorRef.current?.focusEnd();
  }, [focusComposerSignal]);

  const isComposerBusy =
    isStreaming ||
    isManualCompacting ||
    sessionLoading ||
    workspaceSaving ||
    approvalModeSaving ||
    presetSaving ||
    rewindBusy;

  const baseComposerReady = isDesktop && !isComposerBusy;

  const img = useComposerAttachments({
    sessionKey,
    isDesktop,
    active,
    disabled: isComposerBusy,
    draft,
    runtimeStatus: runtime.status,
    editorRef,
    onDraftChange: conversation.onDraftChange,
  });
  const { visionBlocked } = img;

  const templates = promptAssets?.templates;
  const skills = promptAssets?.skills;

  const submission = resolveComposerSubmission(draft, {
    ...(templates ? { templates } : {}),
    ...(skills ? { skills } : {}),
  });
  const submitGuardRef = useRef<() => void>(NOOP);

  const menus = useComposerMenus({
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
    hasMessages: messages.length > 0,
    draft,
    segments,
    pendingAttachments: img.pendingAttachments,
    clampedSelection,
    editorRef,
    approvalMode,
    templates,
    skills,
    onDraftChange: conversation.onDraftChange,
    onStop: conversation.onStop,
    onCancelCompaction,
    onSubmitDraft: () => submitGuardRef.current(),
  });

  const { activeCommand, activeCommandAvailability } = menus;
  const canSend =
    activeCommandAvailability !== null
      ? baseComposerReady && activeCommandAvailability.enabled
      : baseComposerReady && !visionBlocked && submission.kind !== "blocked";

  function submitDraft() {
    if (!canSend) return;
    img.clearAttachmentError();
    const materialized = materializePlainSlashDraft(draft, {
      ...(templates ? { templates } : {}),
      ...(skills ? { skills } : {}),
    });
    if (materialized !== draft) {
      conversation.onSend(materialized);
    } else {
      conversation.onSend();
    }
  }

  useEffect(() => {
    submitGuardRef.current = submitDraft;
  });

  const activeHoveredAttachmentId = useMemo(() => {
    if (hoverState === null) return null;
    if (!img.pendingAttachments.some((item) => item.id === hoverState.attachmentId)) {
      return null;
    }
    if (
      hoverState.source === "chip" &&
      !segments.some(
        (seg) => seg.kind === "image_ref" && seg.attachmentId === hoverState.attachmentId,
      )
    ) {
      return null;
    }
    return hoverState.attachmentId;
  }, [hoverState, img.pendingAttachments, segments]);

  const highlightedAttachmentId =
    menus.imageMenu.highlightedAttachmentId ?? activeHoveredAttachmentId;

  function handleHoverFromThumb(attachmentId: string | null) {
    setHoverState(attachmentId !== null ? { attachmentId, source: "thumb" } : null);
  }

  function handleHoverFromChip(attachmentId: string | null) {
    setHoverState(attachmentId !== null ? { attachmentId, source: "chip" } : null);
  }

  function handleSegmentsChange(nextSegments: readonly ComposerSegment[]) {
    menus.clearDismissedMenus();
    conversation.onDraftChange(
      applyComposerSegmentsChange(draft, nextSegments, undefined, {
        ...(templates ? { templates } : {}),
        ...(skills ? { skills } : {}),
      }),
    );
  }

  function handleTemplateArgChange(argName: string, value: string) {
    conversation.onDraftChange(updateDraftTemplateArg(draft, argName, value));
  }

  function handleOpenPendingLightbox(attachmentId: string) {
    const idx = img.pendingAttachments.findIndex((item) => item.id === attachmentId);
    if (idx < 0) return;
    const item = img.pendingAttachments[idx];
    if (!item) return;
    const url = resolvePendingAttachmentUrl(item);
    if (url === null) return;
    const label = `图 ${idx + 1}`;
    const source: ImageAttachmentInput =
      item.source === "blob_ref"
        ? { kind: "blob_ref", sha256: item.sha256 }
        : { kind: "inline", mediaType: item.mediaType, base64Data: item.base64Data };
    openLightbox({ url, title: label, alt: label, source, suggestedName: label });
  }

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    submitDraft();
  }

  const placeholder = !isDesktop
    ? "桌面应用中可发送消息"
    : isManualCompacting
      ? "正在压缩上下文…"
      : hasPendingApproval
        ? "请先处理上方审批请求"
        : activeCommand !== null
          ? activeCommand.composerPlaceholder
          : draft.template
            ? "输入模板内容，Enter 发送"
            : draft.explicitSkills?.length
              ? "输入任务描述，Enter 发送"
              : "输入消息…";

  const submitLabel = activeCommand !== null ? activeCommand.submitLabel : "发送";

  return (
    <div ref={anchorRef} className="relative">
      <SlashCommandMenu
        open={menus.slashMenu.open}
        menuId={menus.slashMenu.menuId}
        anchorRef={anchorRef}
        dismissAnchorRef={editorDomRef}
        groups={menus.slashMenu.groups}
        items={menus.slashMenu.items}
        highlightedIndex={menus.slashMenu.highlightedIndex}
        onHighlight={menus.slashMenu.onHighlight}
        onSelect={menus.slashMenu.onSelect}
        onDismiss={menus.slashMenu.onDismiss}
      />

      <ImageRefMenu
        open={menus.imageMenu.open}
        menuId={menus.imageMenu.menuId}
        anchorRef={anchorRef}
        dismissAnchorRef={editorDomRef}
        items={menus.imageMenu.items}
        highlightedIndex={menus.imageMenu.highlightedIndex}
        onHighlight={menus.imageMenu.onHighlight}
        onSelect={menus.imageMenu.onSelect}
        onDismiss={menus.imageMenu.onDismiss}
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
          error={img.attachmentError}
          highlightedAttachmentId={highlightedAttachmentId}
          onInsertRef={(attachmentId) => {
            menus.clearDismissedMenus();
            img.handleInsertPendingRef(attachmentId);
          }}
          onHoverAttachment={handleHoverFromThumb}
          onRemove={img.handleRemovePending}
          onClearError={img.clearAttachmentError}
        />
        <ComposerCommandBar
          draft={draft}
          activeCommand={activeCommand}
          activeCommandAvailability={activeCommandAvailability}
          skills={skills ?? []}
          onExit={menus.exitCommandMode}
          onTemplateArgChange={handleTemplateArgChange}
          onSubmit={() => submitGuardRef.current()}
        />

        <ComposerEditor
          editorRef={editorRef}
          domRef={editorDomRef}
          sessionKey={sessionKey}
          segments={segments}
          attachments={img.pendingAttachments}
          placeholder={placeholder}
          ariaControls={menus.activeControlsId}
          ariaActiveDescendant={menus.activeDescendantId}
          highlightedAttachmentId={highlightedAttachmentId}
          onSegmentsChange={handleSegmentsChange}
          onSelectionChange={setEditorSelection}
          onKeyDown={menus.handleKeyDown}
          onPasteImage={img.handlePaste}
          onHoverAttachment={handleHoverFromChip}
          onOpenAttachmentLightbox={handleOpenPendingLightbox}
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
              disabled={
                isStreaming ||
                isManualCompacting ||
                sessionLoading ||
                approvalModeSaving ||
                presetSaving
              }
              saving={workspaceSaving}
              error={workspaceError}
              {...(workspace?.securityPolicy !== undefined
                ? { securityPolicy: workspace.securityPolicy }
                : {})}
              onPickDirectory={onPickWorkspace}
              onSelectWorkspace={onSelectWorkspace}
              onClearWorkspace={onClearWorkspace}
              onClearError={onClearWorkspaceError}
              {...(workspace?.onSetContentTrust
                ? { onSetContentTrust: workspace.onSetContentTrust }
                : {})}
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
                  workspaceSaving ||
                  presetSaving
                }
                saving={approvalModeSaving}
                error={approvalModeError}
                onSelectMode={approvalMode.onSelect ?? NOOP_ASYNC_FALSE}
                onClearError={onClearApprovalModeError}
                {...(approvalMode.onOpenChange ? { onOpenChange: approvalMode.onOpenChange } : {})}
              />
            )}
            {preset && (
              <PresetSwitcher
                key={`preset:${sessionKey}`}
                isDesktop={isDesktop}
                active={active}
                presetId={preset.presetId}
                presets={preset.presets}
                loading={preset.loading ?? false}
                presetsError={preset.presetsError ?? null}
                disabled={
                  isStreaming ||
                  isManualCompacting ||
                  sessionLoading ||
                  rewindBusy ||
                  workspaceSaving ||
                  approvalModeSaving
                }
                saving={presetSaving}
                error={presetError}
                onSelectPreset={preset.onSelect ?? NOOP_ASYNC_FALSE}
                onClearError={onClearPresetError}
                {...(preset.onRetryLoad ? { onRetryLoad: preset.onRetryLoad } : {})}
                {...(preset.onOpenChange ? { onOpenChange: preset.onOpenChange } : {})}
                {...(onOpenPromptSettings ? { onOpenPromptSettings } : {})}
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
