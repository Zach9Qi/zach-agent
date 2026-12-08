import {
  ArrowDown,
  ArrowUp,
  ChevronsDown,
  KeyRound,
  MessageSquare,
  Monitor,
  SlidersHorizontal,
  Square,
} from "lucide-react";
import { Fragment, useRef, type FormEvent, type KeyboardEvent, type ReactNode } from "react";

import { Button } from "@/lib/ui/button";
import { useAutoResizeTextarea } from "@/lib/ui/use-auto-resize-textarea";
import type { ApprovalDecision, IpcError } from "@/types/ipc-common";
import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";
import type { ApprovalCardItem, ChatMessage } from "@/types/ui-chat";
import type { SettingsTabId } from "@/types/ui-navigation";

import { ApprovalCard } from "./ApprovalCard";
import { MarkdownContent } from "./MarkdownContent";
import { ModelSwitcher } from "./ModelSwitcher";
import { formatStepStatusLabel } from "./step-format";
import {
  approvalCardKey,
  assignApprovalsToSteps,
  hasTimelineCarryingChatError,
  isPendingApproval,
  isVisibleFallbackApproval,
  resolveStreamingPhase,
  resolveTurnPresentation,
} from "./step-projection";
import { StepTimeline } from "./StepTimeline";
import { WorkspacePicker } from "./WorkspacePicker";

export interface ChatWorkspaceProps {
  sessionKey?: string;
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  runtimeError: IpcError | null;
  sessionLoading?: boolean;
  messages: ChatMessage[];
  draft: string;
  isStreaming: boolean;
  chatError: IpcError | null;
  workspaceRoot?: string | null;
  recentWorkspaces?: readonly string[];
  workspaceSaving?: boolean;
  workspaceError?: IpcError | null;
  approvals?: readonly ApprovalCardItem[];
  onDraftChange: (value: string) => void;
  onSend: () => void;
  onStop: () => void;
  onOpenSettings: (tab?: SettingsTabId) => void;
  onSelectActiveModel?: (profileId: string, model: string) => Promise<void>;
  onSetReasoningEffort?: (effort: ReasoningEffort | null) => Promise<void>;
  onSetModelFavorite?: (profileId: string, model: string, favorite: boolean) => Promise<void>;
  onPickWorkspace?: () => Promise<boolean>;
  onSelectWorkspace?: (path: string) => Promise<boolean>;
  onClearWorkspace?: () => Promise<boolean>;
  onClearWorkspaceError?: () => void;
  onResolveApproval?: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
  showScrollToBottom?: boolean;
  onScrollToBottom?: () => void;
}

// 用户消息不解析 Markdown（spec T-031 Q1）：按双换行分段、单换行折行安全渲染，严禁拼接原始 HTML。
// 用户常粘贴日志、路径和带 `*`、`#`、`_` 的片段，原样显示才与输入框里看到的一致。
function renderParagraphs(text: string): ReactNode {
  const paragraphs = text.split(/\n{2,}/);
  return paragraphs.map((paragraph, paragraphIndex) => {
    const lines = paragraph.split("\n");
    return (
      <p key={paragraphIndex} className="break-words">
        {lines.map((line, lineIndex) => (
          <Fragment key={lineIndex}>
            {lineIndex > 0 && <br />}
            {line}
          </Fragment>
        ))}
      </p>
    );
  });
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

// 运行态汇总条展示实时阶段（含审批暂停与等待首字），终态展示状态步数前缀，耗时与真实上下行 Token 由 StepTimeline 微分组承接。
function summaryLabelForTurn(message: ChatMessage, hasPendingApproval: boolean): string {
  const steps = message.steps ?? [];
  if (message.status === "streaming") {
    return resolveStreamingPhase(message, hasPendingApproval);
  }
  return formatStepStatusLabel(steps, message.status);
}

interface EmptyStateProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  runtimeError: IpcError | null;
  sessionLoading: boolean;
  onOpenSettings: (tab?: SettingsTabId) => void;
}

function ChatEmptyState({
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  runtimeError,
  sessionLoading,
  onOpenSettings,
}: EmptyStateProps) {
  if (!isDesktop) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <Monitor size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">当前为浏览器预览模式</h1>
        <p role="status" className="mt-1.5 max-w-[380px] text-ui text-balance text-fg-secondary">
          对话与本地工具仅在桌面应用中可用
        </p>
        <Button variant="outline" className="mt-4 h-8 px-3.5" onClick={() => onOpenSettings("general")}>
          打开设置
        </Button>
      </div>
    );
  }

  if (runtimeLoading && !runtimeStatus) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">正在连接桌面运行时</h1>
        <p role="status" className="mt-1.5 text-ui text-fg-secondary">
          正在读取模型配置与钥匙串状态
        </p>
      </div>
    );
  }

  if (sessionLoading) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">正在加载会话</h1>
        <p role="status" className="mt-1.5 text-ui text-fg-secondary">
          正在从本地数据库读取历史消息
        </p>
      </div>
    );
  }

  if (runtimeError && !runtimeStatus) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">无法读取运行时状态</h1>
        <div role="alert" className="mt-3 max-w-[440px] rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {runtimeError.message}
        </div>
      </div>
    );
  }

  const activeProfile =
    runtimeStatus && runtimeStatus.activeProfileId
      ? (runtimeStatus.profiles.find((p) => p.id === runtimeStatus.activeProfileId) ?? null)
      : null;

  if (runtimeStatus && (!activeProfile || runtimeStatus.profiles.length === 0)) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <SlidersHorizontal size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">尚未配置模型连接</h1>
        <p className="mt-1.5 max-w-[360px] text-ui text-balance text-fg-secondary">
          添加一个模型服务商即可开始对话
        </p>
        <Button variant="outline" className="mt-4 h-8 px-3.5" onClick={() => onOpenSettings("providers")}>
          前往设置
        </Button>
      </div>
    );
  }

  if (runtimeStatus && activeProfile && !runtimeStatus.activeModel) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <SlidersHorizontal size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">尚未选择可用模型</h1>
        <p className="mt-1.5 max-w-[360px] text-ui text-balance text-fg-secondary">
          请为「{activeProfile.name}」同步或添加可用模型
        </p>
        <Button variant="outline" className="mt-4 h-8 px-3.5" onClick={() => onOpenSettings("providers")}>
          前往设置
        </Button>
      </div>
    );
  }

  if (runtimeStatus && activeProfile && !activeProfile.apiKeyConfigured) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <KeyRound size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">尚未配置 API 密钥</h1>
        <p className="mt-1.5 max-w-[360px] text-ui text-balance text-fg-secondary">
          为「{activeProfile.name}」配置 API 密钥后即可对话
        </p>
        <Button variant="outline" className="mt-4 h-8 px-3.5" onClick={() => onOpenSettings("providers")}>
          前往设置
        </Button>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
      <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
      <h1 className="mt-3 text-heading text-fg">开始新对话</h1>
    </div>
  );
}

const NOOP_ASYNC_FALSE = async () => false;
const NOOP_ASYNC_VOID = async () => undefined;
const NOOP = () => undefined;

// 主画布对话流与悬浮输入舱（patterns.md 第 3、5、6、8 节）。
export function ChatWorkspace({
  sessionKey = "default",
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  runtimeError,
  sessionLoading = false,
  messages,
  draft,
  isStreaming,
  chatError,
  workspaceRoot = null,
  recentWorkspaces = [],
  workspaceSaving = false,
  workspaceError = null,
  approvals = [],
  onDraftChange,
  onSend,
  onStop,
  onOpenSettings,
  onSelectActiveModel = NOOP_ASYNC_VOID,
  onSetReasoningEffort = NOOP_ASYNC_VOID,
  onSetModelFavorite = NOOP_ASYNC_VOID,
  onPickWorkspace = NOOP_ASYNC_FALSE,
  onSelectWorkspace = NOOP_ASYNC_FALSE,
  onClearWorkspace = NOOP_ASYNC_FALSE,
  onClearWorkspaceError = NOOP,
  onResolveApproval = NOOP,
  showScrollToBottom = false,
  onScrollToBottom = NOOP,
}: ChatWorkspaceProps) {
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  useAutoResizeTextarea(textareaRef, draft);

  const canSend =
    isDesktop && !isStreaming && !sessionLoading && !workspaceSaving && draft.trim() !== "";

  const hasPendingApproval = approvals.some(isPendingApproval);

  // 多张待审批卡并存时仅让当前可见会话的最新一张待审批卡获得默认焦点（patterns.md 第 5 节）。
  let latestPendingKey: string | null = null;
  for (let i = approvals.length - 1; i >= 0; i -= 1) {
    const candidate = approvals[i];
    if (candidate && candidate.status === "pending") {
      latestPendingKey = approvalCardKey(candidate);
      break;
    }
  }

  const matchedApprovalKeys = new Set<string>();
  const approvalsByRunId = new Map<string, ApprovalCardItem[]>();
  for (const item of approvals) {
    const list = approvalsByRunId.get(item.runId);
    if (list) {
      list.push(item);
    } else {
      approvalsByRunId.set(item.runId, [item]);
    }
  }

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (canSend) {
      onSend();
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === "Escape" && isStreaming) {
      event.preventDefault();
      event.stopPropagation();
      onStop();
      return;
    }
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      if (canSend) {
        onSend();
      }
    }
  }

  const timelineCarriesChatError = hasTimelineCarryingChatError(messages, chatError, approvals);
  const showComposerError = chatError !== null && !timelineCarriesChatError;

  const renderedMessages = messages.map((message, messageIndex) => {
    if (message.role === "user") {
      return (
        <div key={message.id} data-message-role="user" className="flex justify-end">
          <div className="max-w-[78%] space-y-3 rounded-lg bg-surface-subtle px-4 py-2.5 text-body text-fg">
            {renderParagraphs(message.content)}
          </div>
        </div>
      );
    }

    const turnApprovals = message.runId ? (approvalsByRunId.get(message.runId) ?? []) : [];
    for (const card of turnApprovals) {
      matchedApprovalKeys.add(approvalCardKey(card));
    }
    const steps = message.steps ?? [];
    const { byStepId: stepApprovals, unmatched: rawTurnFallbackApprovals } = assignApprovalsToSteps(
      steps,
      turnApprovals,
    );
    const turnFallbackApprovals = rawTurnFallbackApprovals.filter(isVisibleFallbackApproval);
    const hasTurnPendingApproval = turnApprovals.some(isPendingApproval);
    const { closingStepId, closingText } = resolveTurnPresentation(message);

    const isLatestTurn = messageIndex === messages.length - 1;
    const timelineAlertError =
      isLatestTurn && timelineCarriesChatError && chatError ? chatError.message : undefined;

    return (
      <article
        key={message.id}
        data-message-role="assistant"
        className="space-y-3 text-body text-fg"
      >
        {steps.length > 0 && (
          <StepTimeline
            steps={steps}
            summary={summaryLabelForTurn(message, hasTurnPendingApproval)}
            {...(message.usage !== undefined ? { summaryUsage: message.usage } : {})}
            hasPendingApproval={hasTurnPendingApproval}
            running={message.status === "streaming"}
            {...(message.status !== undefined ? { status: message.status } : {})}
            closingStepId={closingStepId}
            workspaceRoot={workspaceRoot}
            approvalsByStepId={stepApprovals}
            latestPendingApprovalKey={latestPendingKey}
            alertError={timelineAlertError}
            onResolveApproval={onResolveApproval}
          />
        )}
        {turnFallbackApprovals.map((card) => {
          const key = approvalCardKey(card);
          return (
            <ApprovalCard
              key={key}
              item={card}
              workspaceRoot={workspaceRoot}
              autoFocus={key === latestPendingKey}
              onResolve={onResolveApproval}
            />
          );
        })}
        {closingText !== null && <MarkdownContent content={closingText} />}
        {message.status === "streaming" &&
          steps.length === 0 &&
          turnFallbackApprovals.length === 0 && (
            <p role="status" className="flex items-center gap-2 text-ui text-fg-secondary">
              <span
                className="size-1.5 rounded-full bg-fg-secondary animate-breathe"
                aria-hidden
              />
              <span>{resolveStreamingPhase(message, hasTurnPendingApproval)}</span>
            </p>
          )}
        {message.status === "cancelled" && (
          <p className="text-meta text-fg-secondary">已停止生成</p>
        )}
        {message.status === "max_steps_exceeded" && (
          <p className="text-meta text-fg-secondary">已达到单轮最大步数上限</p>
        )}
        {message.status === "failed" &&
          steps.length === 0 &&
          closingText === null &&
          message.content.length === 0 && (
            <p className="text-meta text-fg-secondary">本次回复未完成</p>
          )}
      </article>
    );
  });

  const orphanApprovals = approvals.filter(
    (item) => !matchedApprovalKeys.has(approvalCardKey(item)) && isVisibleFallbackApproval(item),
  );
  const hasConversation = messages.length > 0 || orphanApprovals.length > 0;
  const scrollToBottomLabel = isStreaming ? "回到底部（正在生成）" : "回到底部";

  return (
    <div className="flex flex-1 flex-col">
      {!hasConversation ? (
        <ChatEmptyState
          isDesktop={isDesktop}
          runtimeStatus={runtimeStatus}
          runtimeLoading={runtimeLoading}
          runtimeError={runtimeError}
          sessionLoading={sessionLoading}
          onOpenSettings={onOpenSettings}
        />
      ) : (
        <div
          aria-label="对话记录"
          className="mx-auto flex w-full max-w-[680px] flex-1 flex-col gap-7 px-6 pt-6 pb-8"
        >
          {renderedMessages}
          {orphanApprovals.map((card) => {
            const key = approvalCardKey(card);
            return (
              <ApprovalCard
                key={key}
                item={card}
                workspaceRoot={workspaceRoot}
                autoFocus={key === latestPendingKey}
                onResolve={onResolveApproval}
              />
            );
          })}
        </div>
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
        <div className="relative mx-auto w-full max-w-[680px] px-6 pt-2 pb-4">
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
                    <ChevronsDown size={16} strokeWidth={1.6} aria-hidden className="animate-breathe" />
                  ) : (
                    <ArrowDown size={16} strokeWidth={1.6} aria-hidden />
                  )}
                </Button>
              </span>
            </div>
          )}
          {showComposerError && (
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
          )}

          <form
            onSubmit={handleSubmit}
            className="rounded-lg bg-surface-raised px-3.5 pt-3 pb-2.5 shadow-composer focus-within:ring-1 focus-within:ring-accent"
          >
            <textarea
              ref={textareaRef}
              aria-label="输入消息"
              rows={1}
              value={draft}
              onChange={(event) => onDraftChange(event.target.value)}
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
            <div className="mt-1.5 flex items-center gap-1">
              <ModelSwitcher
                isDesktop={isDesktop}
                runtimeStatus={runtimeStatus}
                runtimeLoading={runtimeLoading}
                onSelectModel={onSelectActiveModel}
                onSetReasoningEffort={onSetReasoningEffort}
                onSetModelFavorite={onSetModelFavorite}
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
                  onClick={onStop}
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
                  <ArrowUp size={16} strokeWidth={1.6} aria-hidden />
                </Button>
              )}
            </div>
          </form>
        </div>
      </div>
    </div>
  );
}
