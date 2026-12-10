import { ArrowDown, ArrowUp, ChevronsDown, Square } from "lucide-react";
import { useEffect, useRef, type FormEvent, type KeyboardEvent } from "react";

import { Button } from "@/lib/ui/button";
import { useAutoResizeTextarea } from "@/lib/ui/use-auto-resize-textarea";
import type { ApprovalDecision, IpcError } from "@/types/ipc-common";
import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";
import type { ApprovalCardItem, ChatMessage } from "@/types/ui-chat";
import type { SettingsTabId } from "@/types/ui-navigation";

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

export interface ChatRewindSlice {
  busy?: boolean;
  onRequest?: (message: ChatMessage) => void;
}

export interface ChatScrollSlice {
  showToBottom?: boolean;
  onScrollToBottom?: () => void;
}

export interface ChatWorkspaceProps {
  sessionKey?: string;
  isDesktop: boolean;
  runtime: ChatRuntimeSlice;
  conversation: ChatConversationSlice;
  workspace?: ChatWorkspaceBindingSlice;
  approvals?: ChatApprovalSlice;
  rewind?: ChatRewindSlice;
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

const NOOP_ASYNC_FALSE = async () => false;
const NOOP_ASYNC_VOID = async () => undefined;
const NOOP = () => undefined;

// 主画布对话流与悬浮输入舱（patterns.md 第 3、5、6、8 节）。
export function ChatWorkspace({
  sessionKey = "default",
  isDesktop,
  runtime,
  conversation,
  workspace,
  approvals,
  rewind,
  scroll,
  onOpenSettings,
}: ChatWorkspaceProps) {
  const sessionLoading = conversation.loading ?? false;
  const { messages, draft, isStreaming, error: chatError } = conversation;
  const focusComposerSignal = conversation.focusComposerSignal ?? 0;

  const workspaceRoot = workspace?.root ?? null;
  const recentWorkspaces = workspace?.recent ?? [];
  const workspaceSaving = workspace?.saving ?? false;
  const workspaceError = workspace?.error ?? null;
  const onPickWorkspace = workspace?.onPick ?? NOOP_ASYNC_FALSE;
  const onSelectWorkspace = workspace?.onSelect ?? NOOP_ASYNC_FALSE;
  const onClearWorkspace = workspace?.onClear ?? NOOP_ASYNC_FALSE;
  const onClearWorkspaceError = workspace?.onClearError ?? NOOP;

  const approvalItems = approvals?.items ?? [];
  const onResolveApproval = approvals?.onResolve ?? NOOP;

  const rewindBusy = rewind?.busy ?? false;
  const onRequestRewind = rewind?.onRequest ?? NOOP;

  const showScrollToBottom = scroll?.showToBottom ?? false;
  const onScrollToBottom = scroll?.onScrollToBottom ?? NOOP;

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
    !sessionLoading &&
    !workspaceSaving &&
    !rewindBusy &&
    draft.trim() !== "";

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
    if (event.key === "Escape" && isStreaming) {
      event.preventDefault();
      event.stopPropagation();
      conversation.onStop();
      return;
    }
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      if (canSend) {
        conversation.onSend();
      }
    }
  }

  const timelineCarriesChatError = hasTimelineCarryingChatError(messages, chatError, approvalItems);
  const showComposerError = chatError !== null && !timelineCarriesChatError;
  const hasConversation = messages.length > 0 || approvalItems.some(isVisibleFallbackApproval);
  const sessionMetrics = computeSessionMetrics(messages);
  const scrollToBottomLabel = isStreaming ? "回到底部（正在生成）" : "回到底部";

  const composerErrorAlert = showComposerError && (
    <div
      role="alert"
      className="mb-2 flex items-center justify-between gap-3 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger"
    >
      <span className="min-w-0 flex-1 break-words">{formatErrorHint(chatError)}</span>
      {(chatError.code === "MISSING_API_KEY" || chatError.code === "CREDENTIAL_ERROR") && (
        <Button
          variant="outline"
          className="h-7 shrink-0 px-2.5"
          onClick={() => onOpenSettings("providers")}
        >
          前往设置
        </Button>
      )}
      {chatError.code === "INVALID_WORKSPACE" && (
        <div className="flex shrink-0 items-center gap-1.5">
          <Button
            variant="outline"
            className="h-7 px-2.5"
            disabled={!isDesktop || isStreaming || workspaceSaving}
            onClick={() => void onPickWorkspace()}
          >
            重选工作区
          </Button>
          <Button
            className="h-7 px-2.5"
            disabled={!isDesktop || isStreaming || workspaceSaving}
            onClick={() => void onClearWorkspace()}
          >
            解除绑定
          </Button>
        </div>
      )}
    </div>
  );

  const composerForm = (
    <form
      onSubmit={handleSubmit}
      className="rounded-lg bg-surface-raised px-4 pt-3 pb-2.5 shadow-composer focus-within:ring-1 focus-within:ring-accent"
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
            : hasPendingApproval
              ? "请先处理上方审批请求"
              : "输入消息…"
        }
        className="block max-h-[min(140px,22vh)] min-h-11 w-full resize-none overflow-y-auto bg-transparent text-body text-fg outline-none placeholder:text-fg-tertiary"
      />
      <div className="mt-2 flex items-center gap-1.5 border-t border-hairline pt-2">
        <ModelSwitcher
          isDesktop={isDesktop}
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
          workspaceRoot={workspaceRoot}
          recentWorkspaces={recentWorkspaces}
          disabled={isStreaming || sessionLoading}
          saving={workspaceSaving}
          error={workspaceError}
          onPickDirectory={onPickWorkspace}
          onSelectWorkspace={onSelectWorkspace}
          onClearWorkspace={onClearWorkspace}
          onClearError={onClearWorkspaceError}
        />
        {isStreaming ? (
          <Button
            variant={hasPendingApproval ? "outline" : "ink"}
            aria-label="停止生成"
            className="ml-auto size-8 rounded-full"
            onClick={conversation.onStop}
          >
            <Square size={12} strokeWidth={1.6} aria-hidden className="fill-current" />
          </Button>
        ) : (
          <Button
            type="submit"
            variant="ink"
            aria-label="发送"
            disabled={!canSend}
            className="ml-auto size-8 rounded-full"
          >
            <ArrowUp size={16} strokeWidth={1.8} aria-hidden />
          </Button>
        )}
      </div>
    </form>
  );

  return (
    <div className="flex flex-1 flex-col">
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
          chatError={chatError}
          timelineCarriesChatError={timelineCarriesChatError}
          latestPendingKey={latestPendingKey}
          rewindBusy={rewindBusy}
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
            sessionMetrics
              ? "relative mx-auto w-full max-w-[840px] px-6 pt-2 pb-2"
              : "relative mx-auto w-full max-w-[840px] px-6 pt-2 pb-4"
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
          {composerForm}
          {sessionMetrics && <SessionMetricsBar metrics={sessionMetrics} />}
        </div>
      </div>
    </div>
  );
}
