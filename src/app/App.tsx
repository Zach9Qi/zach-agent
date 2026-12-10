import { FolderOpen } from "lucide-react";
import { lazy, Suspense, useEffect } from "react";

import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";
import { ChatWorkspace } from "@/features/chat/ChatWorkspace";
import { RewindConfirmDialog } from "@/features/chat/RewindConfirmDialog";
import { SettingsView } from "@/features/settings/SettingsView";
import { Sidebar } from "@/features/window-chrome/Sidebar";
import { TitleBar } from "@/features/window-chrome/TitleBar";
import { attachScrollbarActivity } from "@/lib/ui/scrollbar-activity";
import { workspaceBasename } from "@/lib/workspace-path";

import { useWorkbenchController } from "./hooks/use-workbench-controller";

// 生产构建里 import.meta.env.DEV 被替换成 false，整个三元连同动态 import 一起作为死代码删除，
// 样板页不会进 dist。静态 import 能否被摇树取决于模块副作用判断，不可靠（T-006 设计要点）。
const DesignSpecimen = import.meta.env.DEV
  ? lazy(() =>
      import("@/dev/design-specimen/DesignSpecimen").then((m) => ({ default: m.DesignSpecimen })),
    )
  : null;

function specimenRequested(): boolean {
  return new URLSearchParams(window.location.search).get("specimen") === "1";
}

function WorkbenchShell() {
  const {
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
  } = useWorkbenchController();

  if (view === "settings") {
    return (
      <div className="h-screen overflow-hidden bg-surface-sidebar text-fg">
        <SettingsView
          isDesktop={isDesktop}
          platform={runtime.effectivePlatform}
          activeTab={settingsTab}
          onTabChange={setSettingsTab}
          onBack={() => {
            setView("chat");
            if (chatSessions.activeSessionId !== null) {
              chatSessions.refreshSessionContextStatus(chatSessions.activeSessionId);
            }
          }}
          renderTopBar={(title) => (
            <TitleBar
              title={title}
              platform={runtime.effectivePlatform}
              isDesktop={isDesktop}
              isMaximized={windowMaximized.isMaximized}
              onToggleMaximize={windowMaximized.toggleMaximize}
            />
          )}
          appearance={{
            theme,
            onThemeChange: handleThemeChange,
          }}
          runtime={{
            status: runtime.runtimeStatus,
            loading: runtime.runtimeLoading,
            error: runtime.runtimeError,
            onSaveProfile: runtime.handleSaveProfile,
            onDeleteProfile: runtime.handleDeleteProfile,
            onSyncModels: runtime.handleSyncModels,
            onRefreshModels: runtime.handleRefreshModels,
            onTestModel: runtime.handleTestModel,
            onSetMaxSteps: runtime.handleSetMaxSteps,
            onSetCompactionSettings: runtime.handleSetCompactionSettings,
          }}
          security={{
            policy: runtime.securityPolicy,
            loading: runtime.securityPolicyLoading,
            error: runtime.securityPolicyError,
            onSavePolicy: runtime.handleSaveSecurityPolicy,
          }}
          terminal={{
            shells: runtime.terminalShells,
            loading: runtime.terminalShellsLoading,
            error: runtime.terminalShellsError,
            onSetShell: runtime.handleSetTerminalShell,
          }}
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
          activeSessionIds={activeBusySessionIds}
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
              onOpenSettings={openSettings}
              runtime={{
                status: runtime.runtimeStatus,
                loading: runtime.runtimeLoading,
                error: runtime.runtimeError,
                onSelectModel: handleSelectModelWithContextRefresh,
                onSetReasoningEffort: runtime.handleSetReasoningEffort,
                onSetModelFavorite: runtime.handleSetModelFavorite,
              }}
              conversation={{
                loading: chatSessions.isCurrentSessionLoading,
                messages: chatSessions.currentMessages,
                draft: chatSessions.currentDraft,
                isStreaming: runner.currentIsStreaming,
                error: chatSessions.currentChatError,
                onDraftChange: chatSessions.handleDraftChange,
                onSend: handleComposerSubmit,
                onStop: runner.handleStop,
                focusComposerSignal: rewind.focusComposerSignal,
              }}
              workspace={{
                root: workspace.currentWorkspaceRoot,
                recent: workspace.recentWorkspaces,
                saving: workspace.workspaceSaving,
                error: workspace.workspaceError,
                onPick: workspace.handlePickWorkspace,
                onSelect: workspace.handleSelectWorkspace,
                onClear: workspace.handleClearWorkspace,
                onClearError: workspace.clearWorkspaceError,
              }}
              approvals={{
                items: approvals.getSessionApprovals(chatSessions.activeSessionId),
                onResolve: approvals.handleResolveApproval,
              }}
              rewind={{
                busy: rewind.rewindBusy,
                onRequest: rewind.requestRewind,
              }}
              compaction={{
                items: chatSessions.currentCompactions,
                contextStatus: chatSessions.currentContextStatus,
                isManualCompacting: compaction.currentIsCompacting,
                streamCompactingTrigger: chatSessions.currentStreamCompactingTrigger,
                notice: currentCompactionNotice,
                onCompact: (focus) => void compaction.compactActiveSession(focus),
                onCancel: compaction.handleCancelCompaction,
                onDismissNotice: handleDismissCompactionNotice,
              }}
              scroll={{
                showToBottom: !isChatAtBottom,
                onScrollToBottom: pinChatToBottom,
              }}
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
