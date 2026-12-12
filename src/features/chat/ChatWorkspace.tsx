import { ArrowDown, ArrowUp, ChevronsDown, Eye, Square, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";

import { Button } from "@/lib/ui/button";
import { useAutoResizeTextarea } from "@/lib/ui/use-auto-resize-textarea";
import type {
  CompactionTriggerKind,
  ContextStatusDto,
  SessionCompactionDto,
} from "@/types/ipc-chat";
import type { ApprovalDecision, ApprovalMode, IpcError } from "@/types/ipc-common";
import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";
import type { TerminalShellSyntax } from "@/types/ipc-terminal";
import type {
  ApprovalCardItem,
  ChatMessage,
  CompactionNotice,
} from "@/types/ui-chat";
import type { SettingsTabId } from "@/types/ui-navigation";

import {
  hasVisibleOpenDialog,
  isApprovalModeCycleShortcut,
  nextApprovalMode,
} from "./composer/approval-mode-options";
import { ApprovalModeSwitcher } from "./composer/ApprovalModeSwitcher";
import { ChatEmptyState } from "./composer/ChatEmptyState";
import { WorkspacePicker } from "./composer/WorkspacePicker";
import { ChatMessageList } from "./message/ChatMessageList";
import { computeSessionMetrics } from "./metrics/session-metrics";
import { SessionMetricsBar } from "./metrics/SessionMetricsBar";
import { ModelSwitcher } from "./model-switcher/ModelSwitcher";
import {
  approvalCardKey,
  hasTimelineCarryingChatError,
  isPendingApproval,
  isVisibleFallbackApproval,
} from "./timeline/step-projection";

export interface ChatRuntimeSlice {
  status: RuntimeStatusDto | null;
  loading: boolean;
  error: IpcError | null;
  terminalShellSyntax?: TerminalShellSyntax | null | undefined;
  onSelectModel?: (profileId: string, model: string) => Promise<void>;
  onSetReasoningEffort?: (effort: ReasoningEffort | null) => Promise<void>;
  onSetModelFavorite?: (profileId: string, model: string, favorite: boolean) => Promise<void>;
}

export interface ChatConversationSlice {
  loading?: boolean;
  messages: ChatMessage[];
  draft: string;
  isStreaming: boolean;
  error: IpcError | null;
  onDraftChange: (value: string) => void;
  onSend: () => void;
  onStop: () => void;
  focusComposerSignal?: number;
}

export interface ChatWorkspaceBindingSlice {
  root?: string | null;
  recent?: readonly string[];
  saving?: boolean;
  error?: IpcError | null;
  onPick?: () => Promise<boolean>;
  onSelect?: (path: string) => Promise<boolean>;
  onClear?: () => Promise<boolean>;
  onClearError?: () => void;
}

export interface ChatApprovalSlice {
  items?: readonly ApprovalCardItem[];
  onResolve?: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

export interface ChatApprovalModeSlice {
  mode: ApprovalMode;
  saving?: boolean;
  error?: IpcError | null;
  onSelect?: (mode: ApprovalMode) => Promise<boolean>;
  onClearError?: () => void;
}

export interface ChatRewindSlice {
  busy?: boolean;
  onRequest?: (message: ChatMessage) => void;
}

export interface ChatCompactionSlice {
  items?: readonly SessionCompactionDto[];
  contextStatus?: ContextStatusDto | null;
  isManualCompacting?: boolean;
  streamCompactingTrigger?: CompactionTriggerKind | null;
  notice?: CompactionNotice | null;
  onCompact?: (focus?: string) => void;
  onCancel?: () => void;
  onDismissNotice?: () => void;
}

export interface ChatScrollSlice {
  showToBottom?: boolean;
  onScrollToBottom?: () => void;
}

export interface ChatWorkspaceProps {
  sessionKey?: string;
  isDesktop: boolean;
  /** 工作区是否处于前台可见态（切入设置页保活隐藏时为 false，主动收敛已展开轻浮层）。 */
  active?: boolean;
  runtime: ChatRuntimeSlice;
  conversation: ChatConversationSlice;
  workspace?: ChatWorkspaceBindingSlice;
  approvalMode?: ChatApprovalModeSlice;
  approvals?: ChatApprovalSlice;
  rewind?: ChatRewindSlice;
  compaction?: ChatCompactionSlice;
  scroll?: ChatScrollSlice;
  onOpenSettings: (tab?: SettingsTabId) => void;
}

function formatErrorHint(error: IpcError): string {
  switch (error.code) {
    case "MISSING_API_KEY":
      return `尚未配置 API 密钥：${error.message}。请先前往设置保存密钥。`;
    case "INVALID_WORKSPACE":
      return `工作区路径不可用：${error.message}。请重新选择有效目录或解除工作区绑定。`;
    case "RUN_ALREADY_ACTIVE":
      return `当前会话仍在生成中：${error.message}。请等待完成或先停止生成。`;
    case "PROVIDER_ERROR":
      return error.retryable
        ? `模型服务请求失败（可重试）：${error.message}`
        : `模型服务请求失败：${error.message}`;
    case "CREDENTIAL_ERROR":
      return `系统钥匙串访问失败：${error.message}。请检查系统钥匙串权限后重试。`;
    default:
      return error.message;
  }
}

const COMPACTION_NOTICE_CLASS: Record<CompactionNotice["tone"], string> = {
  info: "bg-surface-subtle text-fg-secondary",
  warning: "bg-warning-soft text-warning",
  error: "bg-danger-soft text-danger",
};

const NOOP_ASYNC_FALSE = async () => false;
const NOOP_ASYNC_VOID = async () => undefined;
const NOOP = () => undefined;
const EMPTY_STRINGS: readonly string[] = [];
const EMPTY_APPROVALS: readonly ApprovalCardItem[] = [];
const EMPTY_COMPACTIONS: readonly SessionCompactionDto[] = [];

// 主画布对话流与悬浮输入舱（patterns.md 第 3、5、6、8 节）。
export function ChatWorkspace({
  sessionKey = "default",
  isDesktop,
  active = true,
  runtime,
  conversation,
  workspace,
  approvalMode,
  approvals,
  rewind,
  compaction,
  scroll,
  onOpenSettings,
}: ChatWorkspaceProps) {
  const sessionLoading = conversation.loading ?? false;
  const { messages, draft, isStreaming, error: chatError } = conversation;
  const focusComposerSignal = conversation.focusComposerSignal ?? 0;

  const workspaceRoot = workspace?.root ?? null;
  const recentWorkspaces = workspace?.recent ?? EMPTY_STRINGS;
  const workspaceSaving = workspace?.saving ?? false;
  const workspaceError = workspace?.error ?? null;
  const onPickWorkspace = workspace?.onPick ?? NOOP_ASYNC_FALSE;
  const onSelectWorkspace = workspace?.onSelect ?? NOOP_ASYNC_FALSE;
  const onClearWorkspace = workspace?.onClear ?? NOOP_ASYNC_FALSE;
  const onClearWorkspaceError = workspace?.onClearError ?? NOOP;

  const approvalItems = approvals?.items ?? EMPTY_APPROVALS;
  const onResolveApproval = approvals?.onResolve ?? NOOP;
  const approvalModeSaving = approvalMode?.saving ?? false;
  const approvalModeError = approvalMode?.error ?? null;
  const onClearApprovalModeError = approvalMode?.onClearError ?? NOOP;

  const rewindBusy = rewind?.busy ?? false;
  const onRequestRewind = rewind?.onRequest ?? NOOP;

  const compactionItems = compaction?.items ?? EMPTY_COMPACTIONS;
  const contextStatus = compaction?.contextStatus ?? null;
  const isManualCompacting = compaction?.isManualCompacting ?? false;
  const streamCompactingTrigger = compaction?.streamCompactingTrigger ?? null;
  const compactionNotice = compaction?.notice ?? null;
  const onCompactSession = compaction?.onCompact ?? NOOP;
  const onCancelCompaction = compaction?.onCancel ?? NOOP;
  const onDismissCompactionNotice = compaction?.onDismissNotice ?? NOOP;

  const showScrollToBottom = scroll?.showToBottom ?? false;
  const onScrollToBottom = scroll?.onScrollToBottom ?? NOOP;

  const [approvalModePopoverOpen, setApprovalModePopoverOpen] = useState(false);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const handledFocusSignalRef = useRef(focusComposerSignal);
  useAutoResizeTextarea(textareaRef, draft);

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

  const canSend =
    isDesktop &&
    !isStreaming &&
    !isManualCompacting &&
    !sessionLoading &&
    !workspaceSaving &&
    !approvalModeSaving &&
    !rewindBusy &&
    draft.trim() !== "";

  const canManualCompact =
    isDesktop &&
    messages.length > 0 &&
    !isStreaming &&
    !isManualCompacting &&
    !sessionLoading &&
    !workspaceSaving &&
    !rewindBusy;

  const hasPendingApproval = approvalItems.some(isPendingApproval);

  // 多张待审批卡并存时仅让当前可见会话的最新一张待审批卡获得默认焦点（patterns.md 第 5 节）。
  let latestPendingKey: string | null = null;
  for (let i = approvalItems.length - 1; i >= 0; i -= 1) {
    const candidate = approvalItems[i];
    if (candidate && candidate.status === "pending") {
      latestPendingKey = approvalCardKey(candidate);
      break;
    }
  }

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (canSend) {
      conversation.onSend();
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (isApprovalModeCycleShortcut(event)) {
      if (
        active &&
        isDesktop &&
        approvalMode?.onSelect &&
        !isStreaming &&
        !isManualCompacting &&
        !sessionLoading &&
        !workspaceSaving &&
        !rewindBusy &&
        !approvalModeSaving &&
        !hasVisibleOpenDialog()
      ) {
        event.preventDefault();
        void approvalMode.onSelect(nextApprovalMode(approvalMode.mode));
      }
      return;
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
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      if (canSend) {
        conversation.onSend();
      }
    }
  }

  const timelineCarriesChatError = useMemo(
    () => hasTimelineCarryingChatError(messages, chatError, approvalItems),
    [messages, chatError, approvalItems],
  );
  const showComposerError = chatError !== null && !timelineCarriesChatError;
  const hasConversation =
    messages.length > 0 ||
    approvalItems.some(isVisibleFallbackApproval) ||
    compactionItems.length > 0 ||
    isManualCompacting;
  const sessionMetrics = useMemo(
    () => computeSessionMetrics(messages, compactionItems),
    [messages, compactionItems],
  );
  const compactionListSlice = useMemo(
    () => ({
      items: compactionItems,
      isManualCompacting,
      streamCompactingTrigger,
    }),
    [compactionItems, isManualCompacting, streamCompactingTrigger],
  );
  const showContextInBar = hasConversation && contextStatus !== null;
  const showMetricsBar = sessionMetrics !== null || showContextInBar;
  const scrollToBottomLabel = isStreaming ? "回到底部（正在生成）" : "回到底部";

  const composerErrorAlert = showComposerError && (
    <div
      role="alert"
      className="mb-2 flex flex-wrap items-center justify-between gap-x-3 gap-y-2 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger"
    >
      <span className="min-w-[min(180px,100%)] flex-1 break-words">{formatErrorHint(chatError)}</span>
      {(chatError.code === "MISSING_API_KEY" || chatError.code === "CREDENTIAL_ERROR") && (
        <Button
          variant="outline"
          className="ml-auto h-7 shrink-0 px-2.5"
          onClick={() => onOpenSettings("providers")}
        >
          前往设置
        </Button>
      )}
      {chatError.code === "INVALID_WORKSPACE" && (
        <div className="ml-auto flex shrink-0 items-center gap-1.5">
          <Button
            variant="outline"
            className="h-7 px-2.5"
            disabled={!isDesktop || isStreaming || isManualCompacting || workspaceSaving}
            onClick={() => void onPickWorkspace()}
          >
            重选工作区
          </Button>
          <Button
            className="h-7 px-2.5"
            disabled={!isDesktop || isStreaming || isManualCompacting || workspaceSaving}
            onClick={() => void onClearWorkspace()}
          >
            解除绑定
          </Button>
        </div>
      )}
    </div>
  );

  const compactionNoticeBar = compactionNotice && (
    <div
      data-compaction-notice
      role={compactionNotice.tone === "info" ? "status" : "alert"}
      className={`mb-2 flex items-start justify-between gap-2 rounded-sm px-3 py-2 text-ui ${COMPACTION_NOTICE_CLASS[compactionNotice.tone]}`}
    >
      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1.5">
        <span className="min-w-[min(180px,100%)] flex-1 break-words">
          {compactionNotice.tone === "error" && compactionNotice.errorCode
            ? formatErrorHint({
                code: compactionNotice.errorCode,
                message: compactionNotice.message,
                retryable: false,
              })
            : compactionNotice.message}
        </span>
        {compactionNotice.tone === "error" &&
          (compactionNotice.errorCode === "MISSING_API_KEY" ||
            compactionNotice.errorCode === "CREDENTIAL_ERROR") && (
            <Button
              variant="outline"
              className="ml-auto h-7 shrink-0 px-2.5"
              onClick={() => onOpenSettings("providers")}
            >
              前往设置
            </Button>
          )}
      </div>
      <Button
        variant="plain"
        size="icon-sm"
        aria-label="关闭压缩提示"
        className="shrink-0"
        onClick={onDismissCompactionNotice}
      >
        <X size={13} strokeWidth={1.6} aria-hidden />
      </Button>
    </div>
  );

  const approvalModeErrorBar = approvalModeError && !approvalModePopoverOpen && (
    <div
      data-approval-mode-error
      role="alert"
      className="mb-2 flex items-center justify-between gap-2 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger"
    >
      <span className="min-w-0 flex-1 break-words">{approvalModeError.message}</span>
      <Button
        variant="plain"
        size="icon-sm"
        aria-label="关闭权限模式错误提示"
        className="shrink-0"
        onClick={onClearApprovalModeError}
      >
        <X size={13} strokeWidth={1.6} aria-hidden />
      </Button>
    </div>
  );

  const composerForm = (
    <form
      onSubmit={handleSubmit}
      className="rounded-lg bg-surface-raised px-3 pt-3 pb-2.5 shadow-composer focus-within:ring-1 focus-within:ring-accent @lg:px-4"
    >
      <textarea
        ref={textareaRef}
        aria-label="输入消息"
        rows={1}
        value={draft}
        onChange={(event) => conversation.onDraftChange(event.target.value)}
        onKeyDown={handleKeyDown}
        placeholder={
          !isDesktop
            ? "桌面应用中可发送消息"
            : isManualCompacting
              ? "正在压缩上下文…"
              : hasPendingApproval
                ? "请先处理上方审批请求"
                : "输入消息…"
        }
        className="block max-h-[min(140px,22vh)] min-h-11 w-full resize-none overflow-y-auto bg-transparent text-body text-fg outline-none placeholder:text-fg-tertiary"
      />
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
                isStreaming || isManualCompacting || sessionLoading || rewindBusy || workspaceSaving
              }
              saving={approvalModeSaving}
              error={approvalModeError}
              onSelectMode={approvalMode.onSelect ?? NOOP_ASYNC_FALSE}
              onClearError={onClearApprovalModeError}
              onOpenChange={setApprovalModePopoverOpen}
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
            aria-label="发送"
            disabled={!canSend}
            className="size-8 shrink-0 rounded-full"
          >
            <ArrowUp size={16} strokeWidth={1.8} aria-hidden />
          </Button>
        )}
      </div>
    </form>
  );

  return (
    <div
      data-approval-mode={approvalMode?.mode}
      className="@container flex min-w-0 flex-1 flex-col"
    >
      {!hasConversation ? (
        <ChatEmptyState
          isDesktop={isDesktop}
          runtimeStatus={runtime.status}
          runtimeLoading={runtime.loading}
          runtimeError={runtime.error}
          sessionLoading={sessionLoading}
          onOpenSettings={onOpenSettings}
        />
      ) : (
        <ChatMessageList
          isDesktop={isDesktop}
          isStreaming={isStreaming}
          sessionLoading={sessionLoading}
          messages={messages}
          approvals={approvalItems}
          workspaceRoot={workspaceRoot}
          platform={runtime.status?.platform ?? null}
          terminalShellSyntax={runtime.terminalShellSyntax ?? null}
          chatError={chatError}
          timelineCarriesChatError={timelineCarriesChatError}
          latestPendingKey={latestPendingKey}
          rewindBusy={rewindBusy}
          compaction={compactionListSlice}
          onResolveApproval={onResolveApproval}
          onRequestRewind={onRequestRewind}
        />
      )}

      {/* 停靠层整宽铺满：输入舱是悬浮层，正文会从它下方 16px 底缝与阅读列两侧露出半截行，
          `composer-fade` 把这段区域盖成画布实色并向上渐隐，内容退到输入舱之后。
          `-top-8` 必须等于上方对话流尾部的 `pb-8`：落底静止时最后一行正好落在渐隐区之外，改一个就得改另一个。
          遮挡层要排在阅读列之前，否则不透明画布色会盖住输入舱本身。 */}
      <div data-composer-dock className="sticky bottom-0 z-10 w-full">
        <div
          data-composer-fade
          aria-hidden
          className="composer-fade pointer-events-none absolute inset-x-0 -top-8 bottom-0"
        />
        <div
          className={
            showMetricsBar
              ? "relative mx-auto w-full max-w-[1000px] px-4 pt-2 pb-2 @lg:px-6"
              : "relative mx-auto w-full max-w-[1000px] px-4 pt-2 pb-4 @lg:px-6"
          }
        >
          {showScrollToBottom && hasConversation && (
            <div className="pointer-events-none absolute inset-x-0 bottom-full mb-1 flex justify-center">
              <span className="pointer-events-auto inline-flex rounded-full bg-surface-raised shadow-composer">
                <Button
                  variant="plain"
                  aria-label={scrollToBottomLabel}
                  title={scrollToBottomLabel}
                  className="size-8 rounded-full active:bg-fill-active"
                  onClick={onScrollToBottom}
                >
                  {isStreaming ? (
                    <ChevronsDown
                      size={16}
                      strokeWidth={1.6}
                      aria-hidden
                      className="text-accent animate-breathe"
                    />
                  ) : (
                    <ArrowDown size={16} strokeWidth={1.6} aria-hidden />
                  )}
                </Button>
              </span>
            </div>
          )}
          {composerErrorAlert}
          {compactionNoticeBar}
          {approvalModeErrorBar}
          {composerForm}
          {showMetricsBar && (
            <SessionMetricsBar
              key={sessionKey}
              metrics={sessionMetrics}
              {...(showContextInBar
                ? {
                    context: {
                      status: contextStatus,
                      isDesktop,
                      active,
                      canCompact: canManualCompact,
                      isCompacting: isManualCompacting,
                      onCompact: onCompactSession,
                      onCancelCompact: onCancelCompaction,
                    },
                  }
                : {})}
            />
          )}
        </div>
      </div>
    </div>
  );
}
