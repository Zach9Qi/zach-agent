import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { parseCompactSlashCommand } from "@/features/chat/compaction/compaction-helpers";
import { useWindowBackground } from "@/features/window-chrome/use-window-background";
import { useWindowMaximized } from "@/features/window-chrome/use-window-maximized";
import {
  applyThemePreference,
  readThemePreference,
  saveThemePreference,
  type ThemePreference,
} from "@/lib/theme";
import { useStickToBottom } from "@/lib/ui/use-stick-to-bottom";
import { isTauriDesktop } from "@/services/window";
import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { RightPaneModuleId, SettingsTabId, WorkbenchView } from "@/types/ui-navigation";

import { useChatSessions } from "./use-chat-sessions";
import { useChatStreamRunner } from "./use-chat-stream-runner";
import { useRightPane } from "./use-right-pane";
import { useRuntimeSettings } from "./use-runtime-settings";
import { useSessionApprovalMode } from "./use-session-approval-mode";
import { useSessionApprovals } from "./use-session-approvals";
import { useSessionCompaction } from "./use-session-compaction";
import { useSessionRewind } from "./use-session-rewind";
import { useSessionWorkspace } from "./use-session-workspace";
import { useTerminalSessions } from "./use-terminal-sessions";
import { createWorkbenchCoordinator } from "./workbench-coordinator";

/**
 * 顶层工作台编排控制器：
 * 持有单一稳定 WorkbenchCoordinator 实例，并按最小权限窄端口组装会话、流式运行、工作区、审批、回退、压缩、右栏、终端与设置 9 个领域 hook。
 */
export function useWorkbenchController(
  rightPaneModuleIds: readonly RightPaneModuleId[] = [],
  devRightPanePreview = false,
) {
  const [isDesktop] = useState<boolean>(() => isTauriDesktop());
  const [theme, setTheme] = useState<ThemePreference>(() => readThemePreference());
  const [view, setView] = useState<WorkbenchView>("chat");
  const [settingsTab, setSettingsTab] = useState<SettingsTabId>("general");
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [coordinator] = useState(createWorkbenchCoordinator);

  const refreshSecurityPolicyRef = useRef<() => void>(() => {});
  const approvals = useSessionApprovals(isDesktop, () => refreshSecurityPolicyRef.current());
  const chatSessions = useChatSessions({
    isDesktop,
    coord: coordinator,
    pruneStaleApprovals: approvals.pruneStaleApprovals,
    clearSessionApprovals: approvals.clearSessionApprovals,
  });

  const handleWorkspacePersisted = useCallback(
    (updated: SessionSummaryDto) => {
      chatSessions.applyWorkspacePersisted(updated);
      chatSessions.refreshSessionContextStatus(updated.id);
    },
    [chatSessions],
  );

  const workspace = useSessionWorkspace({
    isDesktop,
    sessions: chatSessions.sessions,
    activeSessionId: chatSessions.activeSessionId,
    coord: coordinator,
    onWorkspacePersisted: handleWorkspacePersisted,
    onWorkspacePersistError: chatSessions.applyWorkspacePersistError,
    onClearNewSessionWorkspaceError: chatSessions.clearNewSessionWorkspaceError,
  });
  const runtime = useRuntimeSettings({
    isDesktop,
    onApiKeyReady: chatSessions.clearMissingApiKeyErrors,
  });
  useEffect(() => {
    refreshSecurityPolicyRef.current = runtime.refreshSecurityPolicy;
  }, [runtime.refreshSecurityPolicy]);
  const approvalMode = useSessionApprovalMode({
    isDesktop,
    sessions: chatSessions.sessions,
    activeSessionId: chatSessions.activeSessionId,
    defaultMode: runtime.securityPolicy?.defaultMode ?? "auto_edit",
    coord: coordinator,
    onApprovalModePersisted: chatSessions.applyApprovalModePersisted,
  });
  const rewind = useSessionRewind({
    isDesktop,
    activeSessionId: chatSessions.activeSessionId,
    coord: coordinator,
    setSessionError: chatSessions.setSessionError,
    applyRewindResult: chatSessions.applyRewindResult,
  });
  const windowMaximized = useWindowMaximized(
    isDesktop && (runtime.effectivePlatform === "windows" || runtime.effectivePlatform === "linux"),
  );
  const rightPane = useRightPane({
    view,
    platform: runtime.effectivePlatform,
    moduleIds: rightPaneModuleIds,
    sidebarCollapsed,
    setSidebarCollapsed,
    shortcutDisabled: rewind.preview !== null,
  });
  const terminals = useTerminalSessions({
    isDesktop,
    currentWorkspaceRoot: workspace.currentWorkspaceRoot,
    terminalPaneForeground:
      !devRightPanePreview && rightPane.open && rightPane.activeModuleId === "terminal",
    getViewportRect: rightPane.getViewportRect,
  });

  // 对话流贴底跟随：切换会话或进入新的空白会话时重新贴底。
  const sessionKey = chatSessions.activeSessionId ?? `new:${chatSessions.newSessionViewId}`;
  const {
    scrollRef: chatScrollRef,
    contentRef: chatContentRef,
    pinToBottom: pinChatToBottom,
    isAtBottom: isChatAtBottom,
  } = useStickToBottom(sessionKey);

  const runner = useChatStreamRunner({
    isDesktop,
    view,
    coord: coordinator,
    activeSessionId: chatSessions.activeSessionId,
    newSessionViewId: chatSessions.newSessionViewId,
    readDraft: chatSessions.readDraft,
    countUserMessages: chatSessions.countUserMessages,
    activeModel: runtime.runtimeStatus?.activeModel,
    isWorkspaceSaving: workspace.isWorkspaceSaving,
    getPendingNewWorkspace: workspace.getPendingNewWorkspace,
    resetPendingWorkspace: workspace.resetPendingWorkspace,
    isApprovalModeSaving: approvalMode.isApprovalModeSaving,
    getPendingNewApprovalMode: approvalMode.getPendingNewApprovalMode,
    resetPendingApprovalMode: approvalMode.resetPendingApprovalMode,
    pinChatToBottom,
    onRunStarted: runtime.refreshRuntimeStatus,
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
    pinChatToBottom,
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

  // 先于首次绘制与 useWindowBackground 的 CSS 变量读取写入 data-theme，避免亮暗切换首帧错拍。
  useLayoutEffect(() => {
    applyThemePreference(theme);
  }, [theme]);

  useWindowBackground(isDesktop, theme);

  function handleThemeChange(next: ThemePreference) {
    saveThemePreference(next);
    setTheme(next);
  }

  function openSettings(tab: SettingsTabId = "general") {
    rewind.resetForSessionChange();
    setSettingsTab(tab);
    setView("settings");
    runtime.refreshTerminalShells();
    runtime.refreshSecurityPolicy();
  }

  function handleNewSession() {
    rewind.resetForSessionChange();
    compaction.dismissNewSessionNotice();
    chatSessions.startNewSession();
    workspace.resetPendingWorkspace();
    approvalMode.resetPendingApprovalMode();
    setView("chat");
  }

  function handleSelectSession(sessionId: string) {
    rewind.resetForSessionChange();
    compaction.dismissNewSessionNotice();
    workspace.clearWorkspaceError();
    approvalMode.onClearError();
    setView("chat");
    chatSessions.selectSession(sessionId);
  }

  async function handleDeleteSession(sessionId: string): Promise<boolean> {
    if (chatSessions.activeSessionId === sessionId) {
      rewind.resetForSessionChange();
    }
    const result = await chatSessions.deleteSessionById(sessionId);
    if (result.clearedActive) {
      workspace.resetPendingWorkspace();
      approvalMode.resetPendingApprovalMode();
    }
    return result.deleted;
  }

  function handleComposerSubmit() {
    const rawDraft = chatSessions.readDraft(chatSessions.activeSessionId);
    const parsed = parseCompactSlashCommand(rawDraft);
    if (parsed.isCompact) {
      void compaction.compactActiveSession(parsed.focus, { submittedDraft: rawDraft });
      return;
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

  async function handleSelectModelWithContextRefresh(
    profileId: string,
    model: string,
  ): Promise<void> {
    await runtime.handleSelectActiveModel(profileId, model);
    const currentId = coordinator.getActiveSessionId();
    if (currentId !== null) {
      chatSessions.refreshSessionContextStatus(currentId);
    }
  }

  return {
    isDesktop,
    theme,
    view,
    settingsTab,
    sidebarCollapsed,
    sessionKey,
    chatScrollRef,
    chatContentRef,
    isChatAtBottom,
    pinChatToBottom,
    windowMaximized,
    rightPane,
    terminals,
    runtime,
    chatSessions,
    workspace,
    approvalMode,
    approvals,
    rewind,
    runner,
    compaction,
    activeBusySessionIds,
    currentCompactionNotice,
    setView,
    setSettingsTab,
    setSidebarCollapsed,
    handleThemeChange,
    openSettings,
    handleNewSession,
    handleSelectSession,
    handleDeleteSession,
    handleComposerSubmit,
    handleDismissCompactionNotice,
    handleSelectModelWithContextRefresh,
  };
}
