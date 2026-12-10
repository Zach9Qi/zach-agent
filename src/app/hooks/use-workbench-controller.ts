import { useEffect, useState } from "react";

import { useWindowMaximized } from "@/features/window-chrome/use-window-maximized";
import {
  applyThemePreference,
  readThemePreference,
  saveThemePreference,
  type ThemePreference,
} from "@/lib/theme";
import { useStickToBottom } from "@/lib/ui/use-stick-to-bottom";
import { isTauriDesktop } from "@/services/window";
import type { SettingsTabId, WorkbenchView } from "@/types/ui-navigation";

import { useChatSessions } from "./use-chat-sessions";
import { useChatStreamRunner } from "./use-chat-stream-runner";
import { useRuntimeSettings } from "./use-runtime-settings";
import { useSessionApprovals } from "./use-session-approvals";
import { useSessionRewind } from "./use-session-rewind";
import { useSessionWorkspace } from "./use-session-workspace";
import { createWorkbenchCoordinator } from "./workbench-coordinator";

/**
 * 顶层工作台编排控制器：
 * 持有单一稳定 WorkbenchCoordinator 实例，并按最小权限窄端口组装会话、流式运行、工作区、审批、回退与设置 6 个领域 hook。
 */
export function useWorkbenchController() {
  const [isDesktop] = useState<boolean>(() => isTauriDesktop());
  const [theme, setTheme] = useState<ThemePreference>(() => readThemePreference());
  const [view, setView] = useState<WorkbenchView>("chat");
  const [settingsTab, setSettingsTab] = useState<SettingsTabId>("general");
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [coordinator] = useState(createWorkbenchCoordinator);

  const approvals = useSessionApprovals(isDesktop);
  const chatSessions = useChatSessions({
    isDesktop,
    coord: coordinator,
    pruneStaleApprovals: approvals.pruneStaleApprovals,
    clearSessionApprovals: approvals.clearSessionApprovals,
  });
  const workspace = useSessionWorkspace({
    isDesktop,
    sessions: chatSessions.sessions,
    activeSessionId: chatSessions.activeSessionId,
    coord: coordinator,
    onWorkspacePersisted: chatSessions.applyWorkspacePersisted,
    onWorkspacePersistError: chatSessions.applyWorkspacePersistError,
    onClearNewSessionWorkspaceError: chatSessions.clearNewSessionWorkspaceError,
  });
  const runtime = useRuntimeSettings({
    isDesktop,
    onApiKeyReady: chatSessions.clearMissingApiKeyErrors,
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
    pinChatToBottom,
    onRunStarted: runtime.refreshRuntimeStatus,
    sessionSink: chatSessions.streamSink,
    approvalsActions: {
      recordApprovalRequested: approvals.recordApprovalRequested,
      recordApprovalResolved: approvals.recordApprovalResolved,
      abortRunApprovals: approvals.abortRunApprovals,
    },
  });

  useEffect(() => {
    applyThemePreference(theme);
  }, [theme]);

  function handleThemeChange(next: ThemePreference) {
    saveThemePreference(next);
    setTheme(next);
  }

  function openSettings(tab: SettingsTabId = "general") {
    rewind.resetForSessionChange();
    setSettingsTab(tab);
    setView("settings");
    runtime.refreshTerminalShells();
  }

  function handleNewSession() {
    rewind.resetForSessionChange();
    chatSessions.startNewSession();
    workspace.resetPendingWorkspace();
    setView("chat");
  }

  function handleSelectSession(sessionId: string) {
    rewind.resetForSessionChange();
    workspace.clearWorkspaceError();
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
    }
    return result.deleted;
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
    runtime,
    chatSessions,
    workspace,
    approvals,
    rewind,
    runner,
    setView,
    setSettingsTab,
    setSidebarCollapsed,
    handleThemeChange,
    openSettings,
    handleNewSession,
    handleSelectSession,
    handleDeleteSession,
  };
}
