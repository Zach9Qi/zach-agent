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
import { syncDraftPresetRuntime } from "./preset-helpers";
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
  const presetFlowRef = useRef({
    model: false,
    effort: false,
    coldStartSettled: false,
    deferredAfterReady: false,
  });
  const presetSuggestSeqRef = useRef(0);
  const runtimeStatusRef = useRef(runtimeStatus);
  const coldStartResolvingRef = useRef(false);

  const approvals = useSessionApprovals(isDesktop, onWorkspaceTrustGranted);
  const chatSessions = useChatSessions({
    isDesktop,
    coord: coordinator,
    pruneStaleApprovals: approvals.pruneStaleApprovals,
    clearSessionApprovals: approvals.clearSessionApprovals,
  });

  useEffect(() => {
    runtimeStatusRef.current = runtimeStatus;
    coldStartResolvingRef.current = chatSessions.isColdStartSessionResolving;
  }, [chatSessions.isColdStartSessionResolving, runtimeStatus]);

  const { applyWorkspacePersisted, applyPresetPersisted, refreshSessionContextStatus } = chatSessions;

  const handleWorkspacePersisted = useCallback(
    (updated: SessionSummaryDto) => {
      applyWorkspacePersisted(updated);
      refreshSessionContextStatus(updated.id);
    },
    [applyWorkspacePersisted, refreshSessionContextStatus],
  );

  const handlePresetPersisted = useCallback(
    (updated: SessionSummaryDto) => {
      applyPresetPersisted(updated);
      refreshSessionContextStatus(updated.id);
    },
    [applyPresetPersisted, refreshSessionContextStatus],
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
    (
      selectedPreset: PresetSummaryDto | null,
      reason: "init" | "user_select",
      statusOverride?: RuntimeStatusDto,
    ) => {
      applySuggestedNewMode(selectedPreset?.defaultApprovalMode ?? null);

      if (statusOverride) {
        runtimeStatusRef.current = statusOverride;
      }

      if (reason === "init" && (coldStartResolvingRef.current || !runtimeStatusRef.current)) {
        presetFlowRef.current.deferredAfterReady = true;
        return;
      }

      if (reason === "user_select") {
        presetFlowRef.current.coldStartSettled = true;
      }

      if (!runtimeStatusRef.current) {
        presetFlowRef.current.deferredAfterReady = true;
        return;
      }

      presetFlowRef.current.coldStartSettled = true;
      presetFlowRef.current.deferredAfterReady = false;
      const seq = ++presetSuggestSeqRef.current;
      void syncDraftPresetRuntime({
        selectedPreset,
        reason,
        seq,
        getSeq: () => presetSuggestSeqRef.current,
        isDraftStillEligible: () =>
          coordinator.getActiveSessionId() === null && !coordinator.isCurrentViewRunning(),
        getLatestStatus: () => runtimeStatusRef.current,
        setLatestStatus: (next) => {
          runtimeStatusRef.current = next;
        },
        isManualModelOverridden: () => manualModelOverrideRef.current,
        isManualEffortOverridden: () => manualEffortOverrideRef.current,
        appliedFlags: presetFlowRef.current,
        onApplyPresetModel,
        onApplyPresetReasoningEffort,
        onRestoreChatDefaults,
      });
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
    onPresetPersisted: handlePresetPersisted,
    onApplyDraftPresetDefaults: applyDraftPresetDefaults,
  });

  const {
    presets: availablePresets,
    presetsLoading,
    defaultPresetId,
    presetId: activePresetId,
    hasExplicitNewPreset,
    resetPendingPreset,
  } = preset;

  useEffect(() => {
    if (!isDesktop) return;
    if (chatSessions.activeSessionId !== null) {
      presetFlowRef.current.coldStartSettled = true;
      presetFlowRef.current.deferredAfterReady = false;
      return;
    }
    if (chatSessions.isColdStartSessionResolving || presetsLoading || !runtimeStatus) {
      return;
    }
    if (presetFlowRef.current.coldStartSettled && !presetFlowRef.current.deferredAfterReady) {
      return;
    }

    presetFlowRef.current.coldStartSettled = true;
    presetFlowRef.current.deferredAfterReady = false;
    if (coordinator.getActiveSessionId() !== null || coordinator.isCurrentViewRunning()) {
      return;
    }

    const explicit = hasExplicitNewPreset();
    const matched =
      activePresetId !== null
        ? (availablePresets.find((item) => item.id === activePresetId) ?? null)
        : null;
    if (!explicit) {
      if (matched) {
        applyDraftPresetDefaults(matched, "init", runtimeStatus);
      }
      return;
    }
    applyDraftPresetDefaults(matched, "user_select", runtimeStatus);
  }, [
    activePresetId,
    applyDraftPresetDefaults,
    availablePresets,
    chatSessions.activeSessionId,
    chatSessions.isColdStartSessionResolving,
    coordinator,
    hasExplicitNewPreset,
    isDesktop,
    presetsLoading,
    runtimeStatus,
  ]);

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

  const handleResetPendingPresetOnRun = useCallback(() => {
    presetSuggestSeqRef.current += 1;
    manualModelOverrideRef.current = false;
    manualEffortOverrideRef.current = false;
    presetFlowRef.current.model = false;
    presetFlowRef.current.effort = false;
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
    getResumeContext: chatSessions.getResumeContext,
    activeModel,
    isWorkspaceSaving: workspace.isWorkspaceSaving,
    getPendingNewWorkspace: workspace.getPendingNewWorkspace,
    resetPendingWorkspace: workspace.resetPendingWorkspace,
    isApprovalModeSaving: approvalMode.isApprovalModeSaving,
    getPendingNewApprovalMode: approvalMode.getPendingNewApprovalMode,
    resetPendingApprovalMode: approvalMode.resetPendingApprovalMode,
    isPresetSaving: preset.isPresetSaving,
    hasExplicitNewPreset,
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

  function resetDraftPresetAndPendingStates() {
    presetSuggestSeqRef.current += 1;
    manualModelOverrideRef.current = false;
    manualEffortOverrideRef.current = false;
    presetFlowRef.current.model = false;
    presetFlowRef.current.effort = false;
    presetFlowRef.current.coldStartSettled = true;
    presetFlowRef.current.deferredAfterReady = false;
    workspace.resetPendingWorkspace();
    approvalMode.resetPendingApprovalMode();
    resetPendingPreset();
  }

  function startNewSession(): number {
    rewind.resetForSessionChange();
    compaction.dismissNewSessionNotice();
    const nextViewId = chatSessions.startNewSession();
    resetDraftPresetAndPendingStates();
    if (defaultPresetId !== null) {
      const matched = availablePresets.find((item) => item.id === defaultPresetId) ?? null;
      approvalMode.applySuggestedNewMode(matched?.defaultApprovalMode ?? null);
    }
    return nextViewId;
  }

  function reapplyDefaultPresetRuntimeDefaults(
    expectedViewId?: number,
    restoredStatus?: RuntimeStatusDto,
  ) {
    const sendTarget = coordinator.getSendTarget();
    if (sendTarget.sessionIdForRequest !== null || coordinator.isCurrentViewRunning()) return;
    if (expectedViewId !== undefined && sendTarget.capturedNewViewId !== expectedViewId) return;
    if (hasExplicitNewPreset() || manualModelOverrideRef.current || manualEffortOverrideRef.current) {
      return;
    }
    if (defaultPresetId === null) return;
    const matched = availablePresets.find((item) => item.id === defaultPresetId) ?? null;
    if (matched) {
      applyDraftPresetDefaults(matched, "init", restoredStatus);
    }
  }

  function selectSession(sessionId: string) {
    presetSuggestSeqRef.current += 1;
    presetFlowRef.current.coldStartSettled = true;
    presetFlowRef.current.deferredAfterReady = false;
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
      resetDraftPresetAndPendingStates();
      if (defaultPresetId !== null) {
        const matched = availablePresets.find((item) => item.id === defaultPresetId) ?? null;
        if (matched) {
          applyDraftPresetDefaults(matched, "init");
        }
      }
    }
    return result.deleted;
  }

  function handleComposerSubmit(draftOverride?: Parameters<typeof runner.handleSend>[0]) {
    const currentDraft = draftOverride ?? chatSessions.readDraft(chatSessions.activeSessionId);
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
    runner.handleSend(draftOverride);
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
    resumable: chatSessions.currentResumable,
    error: chatSessions.currentChatError,
    onDraftChange: chatSessions.handleDraftChange,
    onSend: handleComposerSubmit,
    onStop: runner.handleStop,
    onResumeSession: runner.handleResume,
    onSkipRetryWait: runner.handleSkipRetryWait,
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
