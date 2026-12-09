import { FolderOpen } from "lucide-react";
import { lazy, Suspense, useEffect, useRef, useState } from "react";

import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";
import { ChatWorkspace } from "@/features/chat/ChatWorkspace";
import { RewindConfirmDialog } from "@/features/chat/RewindConfirmDialog";
import { SessionCacheIndicator } from "@/features/chat/SessionCacheIndicator";
import { SettingsView } from "@/features/settings/SettingsView";
import { Sidebar } from "@/features/window-chrome/Sidebar";
import { TitleBar } from "@/features/window-chrome/TitleBar";
import { useWindowMaximized } from "@/features/window-chrome/use-window-maximized";
import {
  applyThemePreference,
  readThemePreference,
  saveThemePreference,
  type ThemePreference,
} from "@/lib/theme";
import { attachScrollbarActivity } from "@/lib/ui/scrollbar-activity";
import { useStickToBottom } from "@/lib/ui/use-stick-to-bottom";
import { workspaceBasename } from "@/lib/workspace-path";
import { isTauriDesktop } from "@/services/window";
import type { SettingsTabId, WorkbenchView } from "@/types/ui-navigation";

import {
  createRunRegistry,
  createSessionCoord,
  type RunRegistry,
  type SessionCoord,
} from "./hooks/session-helpers";
import { useChatSessions } from "./hooks/use-chat-sessions";
import { useChatStreamRunner } from "./hooks/use-chat-stream-runner";
import { useRuntimeSettings } from "./hooks/use-runtime-settings";
import { useSessionApprovals } from "./hooks/use-session-approvals";
import { useSessionRewind } from "./hooks/use-session-rewind";
import { useSessionWorkspace } from "./hooks/use-session-workspace";

// 生产构建里 import.meta.env.DEV 被替换成 false，整个三元连同动态 import 一起作为死代码删除，
// 样板页不会进 dist。静态 import 能否被摇树取决于模块副作用判断，不可靠（T-006 设计要点）。
const DesignSpecimen = import.meta.env.DEV
  ? lazy(() => import("@/features/design-specimen/DesignSpecimen").then((m) => ({ default: m.DesignSpecimen })))
  : null;

function specimenRequested(): boolean {
  return new URLSearchParams(window.location.search).get("specimen") === "1";
}

function WorkbenchShell() {
  const [isDesktop] = useState<boolean>(() => isTauriDesktop());
  const [theme, setTheme] = useState<ThemePreference>(() => readThemePreference());
  const [view, setView] = useState<WorkbenchView>("chat");
  const [settingsTab, setSettingsTab] = useState<SettingsTabId>("general");
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);

  const coordRef = useRef<SessionCoord>(createSessionCoord());
  const runsRef = useRef<RunRegistry>(createRunRegistry());

  const approvals = useSessionApprovals(isDesktop);
  const chatSessions = useChatSessions({
    isDesktop,
    coordRef,
    runsRef,
    pruneStaleApprovals: approvals.pruneStaleApprovals,
    clearSessionApprovals: approvals.clearSessionApprovals,
  });
  const workspace = useSessionWorkspace({
    isDesktop,
    sessions: chatSessions.sessions,
    activeSessionId: chatSessions.activeSessionId,
    coordRef,
    runsRef,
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
    coordRef,
    runsRef,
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
    coordRef,
    runsRef,
    activeSessionId: chatSessions.activeSessionId,
    newSessionViewId: chatSessions.newSessionViewId,
    drafts: chatSessions.drafts,
    transcripts: chatSessions.transcripts,
    activeModel: runtime.runtimeStatus?.activeModel,
    isWorkspaceSaving: workspace.isWorkspaceSaving,
    getPendingNewWorkspace: workspace.getPendingNewWorkspace,
    resetPendingWorkspace: workspace.resetPendingWorkspace,
    pinChatToBottom,
    onRunStarted: runtime.refreshRuntimeStatus,
    sessionsActions: {
      setSessions: chatSessions.setSessions,
      setTranscripts: chatSessions.setTranscripts,
      setDrafts: chatSessions.setDrafts,
      setSidebarError: chatSessions.setSidebarError,
      setNewSessionError: chatSessions.setNewSessionError,
      setLoadingSessionId: chatSessions.setLoadingSessionId,
      setSessionError: chatSessions.setSessionError,
      refreshSessionsList: chatSessions.refreshSessionsList,
      focusAckSession: chatSessions.focusAckSession,
    },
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

  if (view === "settings") {
    return (
      <div className="h-screen overflow-hidden bg-surface-sidebar text-fg">
        <SettingsView
          theme={theme}
          onThemeChange={handleThemeChange}
          isDesktop={isDesktop}
          platform={runtime.effectivePlatform}
          activeTab={settingsTab}
          onTabChange={setSettingsTab}
          onBack={() => setView("chat")}
          renderTopBar={(title) => (
            <TitleBar
              title={title}
              platform={runtime.effectivePlatform}
              isDesktop={isDesktop}
              isMaximized={windowMaximized.isMaximized}
              onToggleMaximize={windowMaximized.toggleMaximize}
            />
          )}
          runtimeStatus={runtime.runtimeStatus}
          runtimeLoading={runtime.runtimeLoading}
          runtimeError={runtime.runtimeError}
          securityPolicy={runtime.securityPolicy}
          securityPolicyLoading={runtime.securityPolicyLoading}
          securityPolicyError={runtime.securityPolicyError}
          terminalShells={runtime.terminalShells}
          terminalShellsLoading={runtime.terminalShellsLoading}
          terminalShellsError={runtime.terminalShellsError}
          onSaveProfile={runtime.handleSaveProfile}
          onDeleteProfile={runtime.handleDeleteProfile}
          onSyncModels={runtime.handleSyncModels}
          onRefreshModels={runtime.handleRefreshModels}
          onTestModel={runtime.handleTestModel}
          onSetMaxSteps={runtime.handleSetMaxSteps}
          onSetTerminalShell={runtime.handleSetTerminalShell}
          onSaveSecurityPolicy={runtime.handleSaveSecurityPolicy}
          aboutSlot={
            <AppInfoPanel runtimeAvailable={isDesktop} platform={runtime.effectivePlatform} />
          }
        />
      </div>
    );
  }

  const workspaceBadge = workspace.currentWorkspaceRoot ? (
    <span
      data-titlebar-workspace
      title={workspace.currentWorkspaceRoot}
      className="pointer-events-none hidden max-w-[180px] shrink-0 items-center gap-1 rounded-xs bg-accent-soft px-1.5 py-0.5 font-mono text-meta text-accent sm:inline-flex"
    >
      <FolderOpen size={11} strokeWidth={1.8} aria-hidden className="shrink-0" />
      <span className="truncate">{workspaceBasename(workspace.currentWorkspaceRoot)}</span>
    </span>
  ) : undefined;

  return (
    <div className="flex h-screen overflow-hidden bg-surface-sidebar text-fg">
      {!sidebarCollapsed && (
        <Sidebar
          platform={runtime.effectivePlatform}
          view={view}
          sessions={chatSessions.sessions}
          selectedSessionId={chatSessions.activeSessionId}
          activeSessionIds={runner.activeRunSessionIds}
          sessionsLoading={chatSessions.sessionsLoading}
          sidebarError={chatSessions.sidebarError}
          onCollapse={() => setSidebarCollapsed(true)}
          onNewSession={handleNewSession}
          onSelectSession={handleSelectSession}
          onRenameSession={chatSessions.renameSessionById}
          onDeleteSession={handleDeleteSession}
          onClearSidebarError={chatSessions.clearSidebarError}
          onOpenSettings={() => openSettings("general")}
        />
      )}
      {/* 画布贴齐窗口上、右、下边缘（patterns.md 第 1 节）：窗口三键始终落在窗口右上角热区；
          顶栏是画布内独立的固定行，只有其下方的正文区滚动，滚动条不会延伸到顶栏与三键旁。 */}
      <div
        data-canvas-sheet
        className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-surface-canvas shadow-sheet"
      >
        <TitleBar
          title={chatSessions.sessionTitle}
          platform={runtime.effectivePlatform}
          isDesktop={isDesktop}
          isMaximized={windowMaximized.isMaximized}
          onToggleMaximize={windowMaximized.toggleMaximize}
          sidebarCollapsed={sidebarCollapsed}
          onExpandSidebar={() => setSidebarCollapsed(false)}
          badge={workspaceBadge}
          trailing={<SessionCacheIndicator messages={chatSessions.currentMessages} />}
        />
        <div
          ref={chatScrollRef}
          data-canvas-scroll
          className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto"
        >
          <main ref={chatContentRef} className="flex flex-1 flex-col">
            <ChatWorkspace
              sessionKey={sessionKey}
              isDesktop={isDesktop}
              runtimeStatus={runtime.runtimeStatus}
              runtimeLoading={runtime.runtimeLoading}
              runtimeError={runtime.runtimeError}
              sessionLoading={chatSessions.isCurrentSessionLoading}
              messages={chatSessions.currentMessages}
              draft={chatSessions.currentDraft}
              isStreaming={runner.currentIsStreaming}
              chatError={chatSessions.currentChatError}
              workspaceRoot={workspace.currentWorkspaceRoot}
              recentWorkspaces={workspace.recentWorkspaces}
              workspaceSaving={workspace.workspaceSaving}
              workspaceError={workspace.workspaceError}
              approvals={approvals.getSessionApprovals(chatSessions.activeSessionId)}
              onDraftChange={chatSessions.handleDraftChange}
              onSend={runner.handleSend}
              onStop={runner.handleStop}
              onOpenSettings={openSettings}
              onSelectActiveModel={runtime.handleSelectActiveModel}
              onSetReasoningEffort={runtime.handleSetReasoningEffort}
              onSetModelFavorite={runtime.handleSetModelFavorite}
              onPickWorkspace={workspace.handlePickWorkspace}
              onSelectWorkspace={workspace.handleSelectWorkspace}
              onClearWorkspace={workspace.handleClearWorkspace}
              onClearWorkspaceError={workspace.clearWorkspaceError}
              onResolveApproval={approvals.handleResolveApproval}
              rewindBusy={rewind.rewindBusy}
              onRequestRewind={rewind.requestRewind}
              focusComposerSignal={rewind.focusComposerSignal}
              showScrollToBottom={!isChatAtBottom}
              onScrollToBottom={pinChatToBottom}
            />
          </main>
        </div>
      </div>
      {rewind.preview && (
        <RewindConfirmDialog
          preview={rewind.preview}
          currentWorkspaceRoot={workspace.currentWorkspaceRoot}
          submitting={rewind.submitting}
          submitError={rewind.submitError}
          onConfirm={rewind.confirmRewind}
          onClose={rewind.closeDialog}
        />
      )}
    </div>
  );
}

export function App() {
  useEffect(() => attachScrollbarActivity(), []);

  if (DesignSpecimen && specimenRequested()) {
    return (
      <Suspense fallback={null}>
        <DesignSpecimen />
      </Suspense>
    );
  }

  return <WorkbenchShell />;
}
