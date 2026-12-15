import ArrowDown from "~icons/lucide/arrow-down";
import ChevronsDown from "~icons/lucide/chevrons-down";
import X from "~icons/lucide/x";
import { useMemo, useState } from "react";

import { Button } from "@/lib/ui/button";
import type {
  CompactionTriggerKind,
  ContextStatusDto,
  SessionCompactionDto,
} from "@/types/ipc-chat";
import type { ApprovalDecision, ApprovalMode, IpcError } from "@/types/ipc-common";
import type { SecurityPolicyDto, SetWorkspaceContentTrustInput } from "@/types/ipc-policy";
import type { PresetSummaryDto, SkillSummaryDto, TemplateSummaryDto } from "@/types/ipc-prompts";
import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";
import type { TerminalShellSyntax } from "@/types/ipc-terminal";
import type {
  ApprovalCardItem,
  ChatMessage,
  CompactionNotice,
} from "@/types/ui-chat";
import type { SettingsTabId } from "@/types/ui-navigation";

import { AttachmentProvider } from "./attachments/AttachmentViews";
import { isDisplayableExactContextStatus } from "./compaction/compaction-helpers";
import { ChatComposer } from "./composer/ChatComposer";
import { ChatEmptyState } from "./composer/ChatEmptyState";
import type { ComposerDraft } from "./composer/slash-commands";
import { WorkspaceContentTrustDialog } from "./composer/WorkspaceContentTrustDialog";
import { ChatMessageList } from "./message/ChatMessageList";
import { computeSessionMetrics } from "./metrics/session-metrics";
import { SessionMetricsBar } from "./metrics/SessionMetricsBar";
import type { PromptPreviewTarget } from "./state/preset-helpers";
import { usePromptAssets } from "./state/use-prompt-assets";
import {
  approvalCardKey,
  hasTimelineCarryingChatError,
  isPendingApproval,
  isSettingsFixRequiredError,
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

export interface ChatPromptAssetsSlice {
  readonly templates: readonly TemplateSummaryDto[];
  readonly skills: readonly SkillSummaryDto[];
}

export interface ChatConversationSlice {
  sessionId?: string | null;
  loading?: boolean;
  messages: ChatMessage[];
  draft: ComposerDraft;
  isStreaming: boolean;
  resumable?: boolean;
  error: IpcError | null;
  onDraftChange: (value: ComposerDraft) => void;
  onSend: (draftOverride?: ComposerDraft) => void;
  onStop: () => void;
  onResumeSession?: () => void;
  onSkipRetryWait?: () => void;
  focusComposerSignal?: number;
}

export interface ChatWorkspaceBindingSlice {
  root?: string | null;
  recent?: readonly string[];
  saving?: boolean;
  error?: IpcError | null;
  securityPolicy?: SecurityPolicyDto | null;
  pendingTrustPromptRoot?: string | null;
  onPick?: () => Promise<boolean>;
  onSelect?: (path: string) => Promise<boolean>;
  onClear?: () => Promise<boolean>;
  onClearError?: () => void;
  onSetContentTrust?: (
    input: SetWorkspaceContentTrustInput,
  ) => Promise<SecurityPolicyDto> | Promise<void>;
  onDismissTrustPrompt?: () => void;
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

export interface ChatPresetSlice {
  presetId: string | null;
  presets: readonly PresetSummaryDto[];
  loading?: boolean;
  presetsError?: IpcError | null;
  saving?: boolean;
  error?: IpcError | null;
  onSelect?: (presetId: string | null) => Promise<boolean>;
  onClearError?: () => void;
  onRetryLoad?: () => void;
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
  preset?: ChatPresetSlice;
  approvals?: ChatApprovalSlice;
  rewind?: ChatRewindSlice;
  compaction?: ChatCompactionSlice;
  scroll?: ChatScrollSlice;
  onOpenSettings: (tab?: SettingsTabId) => void;
  onOpenPromptSettings?: () => void;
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
      if (error.category === "auth") {
        return `鉴权失败：${error.message}。请前往设置检查 API 密钥或账号权限。`;
      }
      if (error.category === "billing") {
        return `账户配额或余额不足：${error.message}。请前往设置检查服务商配额。`;
      }
      if (error.category === "rate_limited") {
        return `请求触发限流或过载：${error.message}。可切换模型后继续。`;
      }
      if (error.category === "transient") {
        return `模型服务请求失败（可重试）：${error.message}。可切换模型后继续。`;
      }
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
const NOOP = () => undefined;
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
  preset,
  approvals,
  rewind,
  compaction,
  scroll,
  onOpenSettings,
  onOpenPromptSettings,
}: ChatWorkspaceProps) {
  const sessionLoading = conversation.loading ?? false;
  const { messages, isStreaming, error: chatError } = conversation;

  const workspaceRoot = workspace?.root ?? null;
  const workspaceSaving = workspace?.saving ?? false;
  const onPickWorkspace = workspace?.onPick ?? NOOP_ASYNC_FALSE;
  const onClearWorkspace = workspace?.onClear ?? NOOP_ASYNC_FALSE;
  const trustPromptRoot = active ? (workspace?.pendingTrustPromptRoot ?? null) : null;
  const onSetContentTrust = workspace?.onSetContentTrust;
  const onDismissTrustPrompt = workspace?.onDismissTrustPrompt ?? NOOP;

  const approvalItems = approvals?.items ?? EMPTY_APPROVALS;
  const onResolveApproval = approvals?.onResolve ?? NOOP;
  const approvalModeError = approvalMode?.error ?? null;
  const onClearApprovalModeError = approvalMode?.onClearError ?? NOOP;
  const presetError = preset?.error ?? null;
  const onClearPresetError = preset?.onClearError ?? NOOP;

  const rewindBusy = rewind?.busy ?? false;
  const onRequestRewind = rewind?.onRequest ?? NOOP;

  const compactionItems = compaction?.items ?? EMPTY_COMPACTIONS;
  const contextStatus = compaction?.contextStatus ?? null;
  const isManualCompacting = compaction?.isManualCompacting ?? false;
  const streamCompactingTrigger = compaction?.streamCompactingTrigger ?? null;
  const compactionNotice = compaction?.notice ?? null;
  const onCancelCompaction = compaction?.onCancel ?? NOOP;
  const onDismissCompactionNotice = compaction?.onDismissNotice ?? NOOP;

  const showScrollToBottom = scroll?.showToBottom ?? false;
  const onScrollToBottom = scroll?.onScrollToBottom ?? NOOP;

  const [approvalModePopoverOpen, setApprovalModePopoverOpen] = useState(false);
  const [presetPopoverOpen, setPresetPopoverOpen] = useState(false);

  const rawPromptAssets = usePromptAssets({
    isDesktop,
    active,
    sessionKey,
    workspaceRoot,
    securityPolicy: workspace?.securityPolicy,
  });

  const activePresetAllowedSkills =
    preset?.presetId !== null && preset?.presetId !== undefined
      ? preset.presets.find((item) => item.id === preset.presetId)?.allowedSkills
      : undefined;

  const promptAssets = useMemo<ChatPromptAssetsSlice>(() => {
    if (activePresetAllowedSkills === undefined) return rawPromptAssets;
    const allowSet = new Set(activePresetAllowedSkills);
    return {
      templates: rawPromptAssets.templates,
      skills: rawPromptAssets.skills.filter((skill) => allowSet.has(skill.id)),
    };
  }, [activePresetAllowedSkills, rawPromptAssets]);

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
  const rewindListSlice = useMemo(
    () => ({ busy: rewindBusy, onRequest: onRequestRewind }),
    [onRequestRewind, rewindBusy],
  );
  const runControlSlice = useMemo(
    () => ({
      resumable: conversation.resumable ?? false,
      ...(conversation.onResumeSession ? { onResumeSession: conversation.onResumeSession } : {}),
      ...(conversation.onSkipRetryWait ? { onSkipRetryWait: conversation.onSkipRetryWait } : {}),
      onStop: conversation.onStop,
      onOpenSettings: () => onOpenSettings("providers"),
    }),
    [
      conversation.onResumeSession,
      conversation.onSkipRetryWait,
      conversation.onStop,
      conversation.resumable,
      onOpenSettings,
    ],
  );
  const promptPreviewTarget = useMemo<PromptPreviewTarget>(
    () => ({
      sessionId: conversation.sessionId ?? null,
      presetId: preset?.presetId ?? null,
      workspaceRoot,
      approvalMode: approvalMode?.mode ?? null,
    }),
    [approvalMode?.mode, conversation.sessionId, preset?.presetId, workspaceRoot],
  );
  const showContextInBar =
    hasConversation && isDisplayableExactContextStatus(contextStatus);
  const showMetricsBar = sessionMetrics !== null || showContextInBar;
  const scrollToBottomLabel = isStreaming ? "回到底部（正在生成）" : "回到底部";

  const composerErrorAlert = showComposerError && (
    <div
      role="alert"
      className="mb-2 flex flex-wrap items-center justify-between gap-x-3 gap-y-2 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger"
    >
      <span className="min-w-[min(180px,100%)] flex-1 break-words">{formatErrorHint(chatError)}</span>
      {isSettingsFixRequiredError(chatError) && (
        <Button
          variant="outline"
          size="sm"
          className="ml-auto shrink-0"
          onClick={() => onOpenSettings("providers")}
        >
          前往设置
        </Button>
      )}
      {chatError.code === "INVALID_WORKSPACE" && (
        <div className="ml-auto flex shrink-0 items-center gap-1.5">
          <Button
            variant="outline"
            size="sm"
            disabled={!isDesktop || isStreaming || isManualCompacting || workspaceSaving}
            onClick={() => void onPickWorkspace()}
          >
            重选工作区
          </Button>
          <Button
            size="sm"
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
              size="sm"
              className="ml-auto shrink-0"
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

  const presetErrorBar = presetError && !presetPopoverOpen && (
    <div
      role="alert"
      className="mb-2 flex items-center justify-between gap-2 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger"
    >
      <span className="min-w-0 flex-1 break-words">{presetError.message}</span>
      <Button
        variant="plain"
        size="icon-sm"
        aria-label="关闭角色预设错误提示"
        className="shrink-0"
        onClick={onClearPresetError}
      >
        <X size={13} strokeWidth={1.6} aria-hidden />
      </Button>
    </div>
  );

  const composerForm = (
    <ChatComposer
      sessionKey={sessionKey}
      isDesktop={isDesktop}
      active={active}
      runtime={runtime}
      conversation={conversation}
      {...(workspace ? { workspace } : {})}
      {...(approvalMode
        ? { approvalMode: { ...approvalMode, onOpenChange: setApprovalModePopoverOpen } }
        : {})}
      {...(preset ? { preset: { ...preset, onOpenChange: setPresetPopoverOpen } } : {})}
      promptAssets={promptAssets}
      rewindBusy={rewindBusy}
      isManualCompacting={isManualCompacting}
      hasPendingApproval={hasPendingApproval}
      onCancelCompaction={onCancelCompaction}
      onOpenSettings={onOpenSettings}
      {...(onOpenPromptSettings ? { onOpenPromptSettings } : {})}
    />
  );

  return (
    <AttachmentProvider sessionId={conversation.sessionId ?? null} isDesktop={isDesktop}>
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
          rewind={rewindListSlice}
          compaction={compactionListSlice}
          runControl={runControlSlice}
          onResolveApproval={onResolveApproval}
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
          {presetErrorBar}
          {composerForm}
          {showMetricsBar && (
            <SessionMetricsBar
              key={sessionKey}
              metrics={sessionMetrics}
              {...(showContextInBar && contextStatus !== null
                ? {
                    context: {
                      status: contextStatus,
                      active,
                      isDesktop,
                      previewTarget: promptPreviewTarget,
                    },
                  }
                : {})}
            />
          )}
        </div>
      </div>
      </div>
      {trustPromptRoot !== null && onSetContentTrust && (
        <WorkspaceContentTrustDialog
          workspaceRoot={trustPromptRoot}
          onConfirm={async (decision) => {
            await onSetContentTrust({ workspaceRoot: trustPromptRoot, decision });
            onDismissTrustPrompt();
          }}
          onClose={onDismissTrustPrompt}
        />
      )}
    </AttachmentProvider>
  );
}
