import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { useStickToBottom } from "@/lib/ui/use-stick-to-bottom";
import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { ApprovalMode } from "@/types/ipc-common";
import type { SecurityPolicyDto, SetWorkspaceContentTrustInput } from "@/types/ipc-policy";
import type { PresetSummaryDto } from "@/types/ipc-prompts";
import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";
import type { WorkbenchView } from "@/types/ui-navigation";

import type {
  ChatApprovalModeSlice,
  ChatApprovalSlice,
  ChatCompactionSlice,
  ChatConversationSlice,
  ChatPresetSlice,
  ChatRewindSlice,
  ChatScrollSlice,
  ChatWorkspaceBindingSlice,
} from "../ChatWorkspace";
import { resolveComposerSubmission } from "../composer/slash-commands";
import { createChatCoordinator } from "./chat-coordinator";
import { resolvePresetDefaultEffort, resolvePresetDefaultModel } from "./preset-helpers";
import { useChatSessions } from "./use-chat-sessions";
import { useChatStreamRunner } from "./use-chat-stream-runner";
import { useSessionApprovalMode } from "./use-session-approval-mode";
import { useSessionApprovals } from "./use-session-approvals";
import { useSessionCompaction } from "./use-session-compaction";
import { useSessionPreset } from "./use-session-preset";
import { useSessionRewind } from "./use-session-rewind";
import { useSessionWorkspace } from "./use-session-workspace";

export interface UseChatDomainOptions {
  isDesktop: boolean;
  view: WorkbenchView;
  activeModel: string | null | undefined;
  defaultApprovalMode: ApprovalMode;
  runtimeStatus?: RuntimeStatusDto | null;
  securityPolicy?: SecurityPolicyDto | null;
  onRunStarted: () => void;
  onWorkspaceTrustGranted: () => void;
  onSetWorkspaceContentTrust?: (
    input: SetWorkspaceContentTrustInput,
  ) => Promise<SecurityPolicyDto>;
  onApplyPresetModel?: (profileId: string, model: string) => Promise<void>;
  onApplyPresetReasoningEffort?: (effort: ReasoningEffort | null) => Promise<void>;
  onRestoreChatDefaults?: () => Promise<RuntimeStatusDto | undefined>;
}

/**
 * 对话领域状态组合入口（ADR-0029 第 2 节）：
 * 持有单一稳定 ChatCoordinator 实例，内部串联会话、流式运行、工作区、权限模式、审批、回退与压缩 7 个子状态机，
 * 向 app 薄壳仅暴露工作台与对话工作面实际消费的切片与极少量跨面板回调。
 */
export function useChatDomain({
  isDesktop,
  view,
  activeModel,
  defaultApprovalMode,
  runtimeStatus,
  securityPolicy,
  onRunStarted,
  onWorkspaceTrustGranted,
  onSetWorkspaceContentTrust,
  onApplyPresetModel,
  onApplyPresetReasoningEffort,
  onRestoreChatDefaults,
}: UseChatDomainOptions) {
  const [coordinator] = useState(createChatCoordinator);
  const manualModelOverrideRef = useRef(false);
  const manualEffortOverrideRef = useRef(false);
  const appliedPresetRuntimeRef = useRef(false);
  const presetSuggestSeqRef = useRef(0);
  const runtimeStatusRef = useRef(runtimeStatus);

  useEffect(() => {
    runtimeStatusRef.current = runtimeStatus;
  }, [runtimeStatus]);

  const approvals = useSessionApprovals(isDesktop, onWorkspaceTrustGranted);
  const chatSessions = useChatSessions({
    isDesktop,
    coord: coordinator,
    pruneStaleApprovals: approvals.pruneStaleApprovals,
    clearSessionApprovals: approvals.clearSessionApprovals,
  });

  const { applyWorkspacePersisted, refreshSessionContextStatus } = chatSessions;

  const handleWorkspacePersisted = useCallback(
    (updated: SessionSummaryDto) => {
      applyWorkspacePersisted(updated);
      refreshSessionContextStatus(updated.id);
    },
    [applyWorkspacePersisted, refreshSessionContextStatus],
  );

  const workspace = useSessionWorkspace({
    isDesktop,
    sessions: chatSessions.sessions,
    activeSessionId: chatSessions.activeSessionId,
    coord: coordinator,
    ...(securityPolicy !== undefined ? { securityPolicy } : {}),
    onWorkspacePersisted: handleWorkspacePersisted,
    onWorkspacePersistError: chatSessions.applyWorkspacePersistError,
    onClearNewSessionWorkspaceError: chatSessions.clearNewSessionWorkspaceError,
  });

  const approvalMode = useSessionApprovalMode({
    isDesktop,
    sessions: chatSessions.sessions,
    activeSessionId: chatSessions.activeSessionId,
    defaultMode: defaultApprovalMode,
    coord: coordinator,
    onApprovalModePersisted: chatSessions.applyApprovalModePersisted,
  });

  const { applySuggestedNewMode } = approvalMode;

  const applyDraftPresetDefaults = useCallback(
    (selectedPreset: PresetSummaryDto | null, reason: "init" | "user_select") => {
      applySuggestedNewMode(selectedPreset?.defaultApprovalMode ?? null);

      const statusSnapshot = runtimeStatusRef.current;
      const modelTarget = !manualModelOverrideRef.current
        ? resolvePresetDefaultModel(statusSnapshot, selectedPreset?.defaultModel)
        : null;
      const effortTarget = !manualEffortOverrideRef.current
        ? resolvePresetDefaultEffort(statusSnapshot, selectedPreset?.defaultReasoningEffort)
        : ({ apply: false } as const);

      if (modelTarget === null && !effortTarget.apply) {
        if (
          reason === "user_select" &&
          appliedPresetRuntimeRef.current &&
          !manualModelOverrideRef.current &&
          !manualEffortOverrideRef.current &&
          onRestoreChatDefaults
        ) {
          appliedPresetRuntimeRef.current = false;
          presetSuggestSeqRef.current += 1;
          void onRestoreChatDefaults().catch(() => undefined);
        }
        return;
      }

      const seq = ++presetSuggestSeqRef.current;
      appliedPresetRuntimeRef.current = true;
      void (async () => {
        try {
          if (modelTarget !== null && onApplyPresetModel) {
            const latest = runtimeStatusRef.current;
            if (
              latest?.activeProfileId !== modelTarget.profileId ||
              latest?.activeModel !== modelTarget.model
            ) {
              await onApplyPresetModel(modelTarget.profileId, modelTarget.model);
            }
          }
          if (
            presetSuggestSeqRef.current !== seq ||
            coordinator.getActiveSessionId() !== null ||
            coordinator.isCurrentViewRunning()
          ) {
            return;
          }
          if (effortTarget.apply && onApplyPresetReasoningEffort) {
            const latest = runtimeStatusRef.current;
            if (latest?.reasoningEffort !== effortTarget.effort) {
              await onApplyPresetReasoningEffort(effortTarget.effort);
            }
          }
        } catch {
          // 预设建议模型/思考回显失败时保持当前可用选型，不阻断预设切换。
        }
      })();
    },
    [
      applySuggestedNewMode,
      coordinator,
      onApplyPresetModel,
      onApplyPresetReasoningEffort,
      onRestoreChatDefaults,
    ],
  );

  const preset = useSessionPreset({
    isDesktop,
    sessions: chatSessions.sessions,
    activeSessionId: chatSessions.activeSessionId,
    coord: coordinator,
    onPresetPersisted: chatSessions.applyPresetPersisted,
    onApplyDraftPresetDefaults: applyDraftPresetDefaults,
  });

  const rewind = useSessionRewind({
    isDesktop,
    activeSessionId: chatSessions.activeSessionId,
    coord: coordinator,
    setSessionError: chatSessions.setSessionError,
    applyRewindResult: chatSessions.applyRewindResult,
  });

  // 对话流贴底跟随：切换会话或进入新的空白会话时重新贴底。
  const sessionKey = chatSessions.activeSessionId ?? `new:${chatSessions.newSessionViewId}`;
  const {
    scrollRef,
    contentRef,
    pinToBottom,
    isAtBottom,
  } = useStickToBottom(sessionKey);

  const { resetPendingPreset } = preset;

  const handleResetPendingPresetOnRun = useCallback(() => {
    presetSuggestSeqRef.current += 1;
    manualModelOverrideRef.current = false;
    manualEffortOverrideRef.current = false;
    appliedPresetRuntimeRef.current = false;
    resetPendingPreset();
  }, [resetPendingPreset]);

  const runner = useChatStreamRunner({
    isDesktop,
    view,
    coord: coordinator,
    activeSessionId: chatSessions.activeSessionId,
    newSessionViewId: chatSessions.newSessionViewId,
    readDraft: chatSessions.readDraft,
    countUserMessages: chatSessions.countUserMessages,
    activeModel,
    isWorkspaceSaving: workspace.isWorkspaceSaving,
    getPendingNewWorkspace: workspace.getPendingNewWorkspace,
    resetPendingWorkspace: workspace.resetPendingWorkspace,
    isApprovalModeSaving: approvalMode.isApprovalModeSaving,
    getPendingNewApprovalMode: approvalMode.getPendingNewApprovalMode,
    resetPendingApprovalMode: approvalMode.resetPendingApprovalMode,
    isPresetSaving: preset.isPresetSaving,
    getPendingNewPresetId: preset.getPendingNewPresetId,
    resetPendingPreset: handleResetPendingPresetOnRun,
    pinChatToBottom: pinToBottom,
    onRunStarted,
    sessionSink: chatSessions.streamSink,
    approvalsActions: {
      recordApprovalRequested: approvals.recordApprovalRequested,
      recordApprovalResolved: approvals.recordApprovalResolved,
      abortRunApprovals: approvals.abortRunApprovals,
    },
  });

  const compaction = useSessionCompaction({
    isDesktop,
    view,
    activeSessionId: chatSessions.activeSessionId,
    coord: coordinator,
    hasSessionMessages: chatSessions.hasSessionMessages,
    isWorkspaceSaving: workspace.isWorkspaceSaving,
    rewindBusy: rewind.rewindBusy,
    pinChatToBottom: pinToBottom,
    setSessionCompactionNotice: chatSessions.setSessionCompactionNotice,
    clearSessionDraftIfMatches: chatSessions.clearSessionDraftIfMatches,
    applyCompactionDetail: chatSessions.applyCompactionDetail,
    refreshSessionsList: chatSessions.refreshSessionsList,
  });

  const activeBusySessionIds = useMemo(() => {
    if (compaction.compactingSessionIds.size === 0) return runner.activeRunSessionIds;
    if (runner.activeRunSessionIds.size === 0) return compaction.compactingSessionIds;
    const merged = new Set(runner.activeRunSessionIds);
    for (const sid of compaction.compactingSessionIds) {
      merged.add(sid);
    }
    return merged;
  }, [compaction.compactingSessionIds, runner.activeRunSessionIds]);

  const currentCompactionNotice =
    chatSessions.activeSessionId === null
      ? compaction.newSessionNotice
      : chatSessions.currentCompactionNotice;

  function startNewSession() {
    presetSuggestSeqRef.current += 1;
    manualModelOverrideRef.current = false;
    manualEffortOverrideRef.current = false;
    appliedPresetRuntimeRef.current = false;
    rewind.resetForSessionChange();
    compaction.dismissNewSessionNotice();
    chatSessions.startNewSession();
    workspace.resetPendingWorkspace();
    approvalMode.resetPendingApprovalMode();
    preset.resetPendingPreset();
    if (preset.defaultPresetId !== null) {
      const matched = preset.presets.find((item) => item.id === preset.defaultPresetId) ?? null;
      approvalMode.applySuggestedNewMode(matched?.defaultApprovalMode ?? null);
    }
  }

  function reapplyDefaultPresetRuntimeDefaults() {
    if (coordinator.getActiveSessionId() !== null || coordinator.isCurrentViewRunning()) return;
    if (preset.defaultPresetId === null) return;
    const matched = preset.presets.find((item) => item.id === preset.defaultPresetId) ?? null;
    if (matched) {
      applyDraftPresetDefaults(matched, "init");
    }
  }

  function selectSession(sessionId: string) {
    presetSuggestSeqRef.current += 1;
    rewind.resetForSessionChange();
    compaction.dismissNewSessionNotice();
    workspace.dismissTrustPrompt();
    workspace.clearWorkspaceError();
    approvalMode.onClearError();
    preset.onClearError();
    chatSessions.selectSession(sessionId);
  }

  async function deleteSession(sessionId: string): Promise<boolean> {
    if (chatSessions.activeSessionId === sessionId) {
      rewind.resetForSessionChange();
      workspace.dismissTrustPrompt();
    }
    const result = await chatSessions.deleteSessionById(sessionId);
    if (result.clearedActive) {
      presetSuggestSeqRef.current += 1;
      manualModelOverrideRef.current = false;
      manualEffortOverrideRef.current = false;
      appliedPresetRuntimeRef.current = false;
      workspace.resetPendingWorkspace();
      approvalMode.resetPendingApprovalMode();
      preset.resetPendingPreset();
    }
    return result.deleted;
  }

  function handleComposerSubmit() {
    const currentDraft = chatSessions.readDraft(chatSessions.activeSessionId);
    const submission = resolveComposerSubmission(currentDraft);
    if (submission.kind === "blocked") {
      return;
    }
    if (submission.kind === "command") {
      switch (submission.commandId) {
        case "compact": {
          const focus = submission.argsText === "" ? undefined : submission.argsText;
          void compaction.compactActiveSession(focus, { submittedDraft: currentDraft });
          return;
        }
      }
    }
    runner.handleSend();
  }

  function handleDismissCompactionNotice() {
    if (chatSessions.activeSessionId === null) {
      compaction.dismissNewSessionNotice();
    } else {
      chatSessions.setSessionCompactionNotice(chatSessions.activeSessionId, null);
    }
  }

  const refreshActiveSessionContextStatus = useCallback(() => {
    const currentId = coordinator.getActiveSessionId();
    if (currentId !== null) {
      refreshSessionContextStatus(currentId);
    }
  }, [coordinator, refreshSessionContextStatus]);

  const conversationSlice: ChatConversationSlice = {
    sessionId: chatSessions.activeSessionId,
    loading: chatSessions.isCurrentSessionLoading,
    messages: chatSessions.currentMessages,
    draft: chatSessions.currentDraft,
    isStreaming: runner.currentIsStreaming,
    error: chatSessions.currentChatError,
    onDraftChange: chatSessions.handleDraftChange,
    onSend: handleComposerSubmit,
    onStop: runner.handleStop,
    focusComposerSignal: rewind.focusComposerSignal,
  };

  const workspaceSlice = {
    root: workspace.currentWorkspaceRoot,
    recent: workspace.recentWorkspaces,
    saving: workspace.workspaceSaving,
    error: workspace.workspaceError,
    ...(securityPolicy !== undefined ? { securityPolicy } : {}),
    pendingTrustPromptRoot: workspace.activeTrustPromptRoot,
    onPick: workspace.handlePickWorkspace,
    onSelect: workspace.handleSelectWorkspace,
    onClear: workspace.handleClearWorkspace,
    onClearError: workspace.clearWorkspaceError,
    ...(onSetWorkspaceContentTrust ? { onSetContentTrust: onSetWorkspaceContentTrust } : {}),
    onDismissTrustPrompt: workspace.dismissTrustPrompt,
  } satisfies ChatWorkspaceBindingSlice;

  const markManualModelOverride = useCallback(() => {
    if (coordinator.getActiveSessionId() === null) {
      manualModelOverrideRef.current = true;
    }
  }, [coordinator]);

  const markManualEffortOverride = useCallback(() => {
    if (coordinator.getActiveSessionId() === null) {
      manualEffortOverrideRef.current = true;
    }
  }, [coordinator]);

  const approvalModeSlice: ChatApprovalModeSlice = {
    mode: approvalMode.mode,
    saving: approvalMode.saving,
    error: approvalMode.error,
    onSelect: approvalMode.onSelect,
    onClearError: approvalMode.onClearError,
  };

  const presetSlice: ChatPresetSlice = {
    presetId: preset.presetId,
    presets: preset.presets,
    loading: preset.presetsLoading,
    presetsError: preset.presetsError,
    saving: preset.saving,
    error: preset.error,
    onSelect: preset.onSelect,
    onClearError: preset.onClearError,
    onRetryLoad: preset.refreshPresets,
  };

  const approvalsSlice: ChatApprovalSlice = {
    items: approvals.getSessionApprovals(chatSessions.activeSessionId),
    onResolve: approvals.handleResolveApproval,
  };

  const rewindSlice: ChatRewindSlice = {
    busy: rewind.rewindBusy,
    onRequest: rewind.requestRewind,
  };

  const compactionSlice: ChatCompactionSlice = {
    items: chatSessions.currentCompactions,
    contextStatus: chatSessions.currentContextStatus,
    isManualCompacting: compaction.currentIsCompacting,
    streamCompactingTrigger: chatSessions.currentStreamCompactingTrigger,
    notice: currentCompactionNotice,
    onCancel: compaction.handleCancelCompaction,
    onDismissNotice: handleDismissCompactionNotice,
  };

  const scrollSlice: ChatScrollSlice = {
    showToBottom: !isAtBottom,
    onScrollToBottom: pinToBottom,
  };

  const rewindDialog = rewind.preview
    ? {
        preview: rewind.preview,
        submitting: rewind.submitting,
        submitError: rewind.submitError,
        onConfirm: rewind.confirmRewind,
        onClose: rewind.closeDialog,
      }
    : null;

  return {
    chatScrollRef: scrollRef,
    chatContentRef: contentRef,
    viewModel: {
      sessionKey,
      sessionTitle: chatSessions.sessionTitle,
      sidebar: {
        sessions: chatSessions.sessions,
        selectedSessionId: chatSessions.activeSessionId,
        activeSessionIds: activeBusySessionIds,
        sessionsLoading: chatSessions.sessionsLoading,
        sidebarError: chatSessions.sidebarError,
        onRenameSession: chatSessions.renameSessionById,
        onDeleteSession: deleteSession,
        onClearSidebarError: chatSessions.clearSidebarError,
      },
      conversation: conversationSlice,
      workspace: workspaceSlice,
      approvalMode: approvalModeSlice,
      preset: presetSlice,
      approvals: approvalsSlice,
      rewind: rewindSlice,
      rewindDialog,
      compaction: compactionSlice,
      scroll: scrollSlice,
    },
    startNewSession,
    selectSession,
    resetRewindForViewChange: rewind.resetForSessionChange,
    dismissContentTrustPrompt: workspace.dismissTrustPrompt,
    clearMissingApiKeyErrors: chatSessions.clearMissingApiKeyErrors,
    refreshActiveSessionContextStatus,
    refreshPresets: preset.refreshPresets,
    reapplyDefaultPresetRuntimeDefaults,
    markManualModelOverride,
    markManualEffortOverride,
  };
}
