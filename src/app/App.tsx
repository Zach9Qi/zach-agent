import { FolderOpen } from "lucide-react";
import { lazy, Suspense, useEffect, useMemo } from "react";

import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";
import { ChatWorkspace } from "@/features/chat/ChatWorkspace";
import { RewindConfirmDialog } from "@/features/chat/RewindConfirmDialog";
import { RightPane, type RightPaneModuleDescriptor } from "@/features/right-pane/RightPane";
import { SettingsView } from "@/features/settings/SettingsView";
import { TerminalHeader } from "@/features/terminal/TerminalHeader";
import { TerminalPane } from "@/features/terminal/TerminalPane";
import { Sidebar } from "@/features/window-chrome/Sidebar";
import { TitleBar } from "@/features/window-chrome/TitleBar";
import { cn } from "@/lib/cn";
import { attachScrollbarActivity } from "@/lib/ui/scrollbar-activity";
import { workspaceBasename } from "@/lib/workspace-path";
import type { TimelineTerminalLink, TimelineTerminalLinkState } from "@/types/ui-chat";
import type { RightPaneModuleId } from "@/types/ui-navigation";

import { extractTerminalCommandLabels } from "./hooks/session-helpers";
import { useWorkbenchController } from "./hooks/use-workbench-controller";

// 生产构建里 import.meta.env.DEV 被替换成 false，整个三元连同动态 import 一起作为死代码删除，
// 样板页不会进 dist。静态 import 能否被摇树取决于模块副作用判断，不可靠（T-006 设计要点）。
const DesignSpecimen = import.meta.env.DEV
  ? lazy(() =>
      import("@/dev/design-specimen/DesignSpecimen").then((m) => ({ default: m.DesignSpecimen })),
    )
  : null;

// T-090 真终端接入前，仅在开发态显式带 ?rightPanePreview=1|multi 时懒加载纯预览内容辅助 E2E 与视觉验收，
// 生产构建零打入且默认 / 零占位模块（ADR-0026）。
const RightPanePreviewContent = import.meta.env.DEV
  ? lazy(() =>
      import("@/dev/right-pane-preview/RightPanePreviewContent").then((m) => ({
        default: m.RightPanePreviewContent,
      })),
    )
  : null;

function specimenRequested(): boolean {
  return new URLSearchParams(window.location.search).get("specimen") === "1";
}

function readDevRightPanePreviewIds(): readonly RightPaneModuleId[] {
  if (!RightPanePreviewContent) return [];
  const mode = new URLSearchParams(window.location.search).get("rightPanePreview");
  if (mode === "1") return ["terminal"];
  if (mode === "multi") return ["terminal", "preview"];
  return [];
}

const PRODUCTION_RIGHT_PANE_MODULE_IDS: readonly RightPaneModuleId[] = ["terminal"];

const PREVIEW_MODULE_LABELS: Record<RightPaneModuleId, string> = {
  terminal: "终端",
  browser: "浏览器",
  preview: "预览",
};

function WorkbenchShell() {
  const devPreviewIds = useMemo(() => readDevRightPanePreviewIds(), []);
  const isDevRightPanePreview = RightPanePreviewContent !== null && devPreviewIds.length > 0;
  const rightPaneModuleIds = isDevRightPanePreview
    ? devPreviewIds
    : PRODUCTION_RIGHT_PANE_MODULE_IDS;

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
    rightPane,
    terminals,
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
    handleThemeChange,
    openSettings,
    handleNewSession,
    handleSelectSession,
    handleDeleteSession,
    handleComposerSubmit,
    handleDismissCompactionNotice,
    handleSelectModelWithContextRefresh,
    handleOpenTerminal,
  } = useWorkbenchController(rightPaneModuleIds, isDevRightPanePreview);

  const {
    allTerminals,
    visibleTerminals,
    visibleTerminalIds,
    activeTerminalId,
    clearSignals,
    focusSignals,
    creating: terminalCreating,
    error: terminalError,
    hasActivity: terminalHasActivity,
    selectTerminal,
    createTerminalSession,
    closeTerminalSession,
    clearActiveTerminal,
    refreshTerminals,
    dismissError: dismissTerminalError,
    reportViewportError,
    handleAttach,
    handleWriteInput,
    handleResize,
  } = terminals;

  const terminalCommandLabels = useMemo(
    () => extractTerminalCommandLabels(chatSessions.currentMessages),
    [chatSessions.currentMessages],
  );

  const terminalPaneState = useMemo(
    () => ({
      allTerminals,
      visibleTerminalIds,
      activeTerminalId,
      workspaceRoot: workspace.currentWorkspaceRoot,
      clearSignals,
      focusSignals,
      creating: terminalCreating,
      error: terminalError,
    }),
    [
      activeTerminalId,
      allTerminals,
      clearSignals,
      focusSignals,
      terminalCreating,
      terminalError,
      visibleTerminalIds,
      workspace.currentWorkspaceRoot,
    ],
  );

  const chatTerminalLink = useMemo<TimelineTerminalLink | undefined>(() => {
    if (isDevRightPanePreview || !isDesktop || !rightPane.hasModules) return undefined;
    const terminalsById = new Map<string, TimelineTerminalLinkState>();
    for (const session of visibleTerminals) {
      terminalsById.set(session.terminalId, {
        terminalId: session.terminalId,
        role: session.role,
        running: session.commandState.kind === "running",
        awaitingInput: session.awaitingInput,
      });
    }
    return {
      terminalsById,
      onOpenTerminal: handleOpenTerminal,
    };
  }, [handleOpenTerminal, isDesktop, isDevRightPanePreview, rightPane.hasModules, visibleTerminals]);

  const terminalPaneActions = useMemo(
    () => ({
      onCreate: () => void createTerminalSession(),
      onDismissError: dismissTerminalError,
      onRefresh: () => void refreshTerminals(),
      onAttach: handleAttach,
      onWriteInput: handleWriteInput,
      onResize: handleResize,
      onViewportError: reportViewportError,
    }),
    [
      createTerminalSession,
      dismissTerminalError,
      handleAttach,
      handleResize,
      handleWriteInput,
      refreshTerminals,
      reportViewportError,
    ],
  );

  const rightPaneModules = useMemo<RightPaneModuleDescriptor[]>(() => {
    const Preview = RightPanePreviewContent;
    if (Preview && isDevRightPanePreview) {
      return devPreviewIds.map((id) => ({
        id,
        label: PREVIEW_MODULE_LABELS[id],
        renderContent: ({ active, viewportRect }) => (
          <Suspense fallback={null}>
            <Preview moduleId={id} active={active} viewportRect={viewportRect} />
          </Suspense>
        ),
      }));
    }
    return [
      {
        id: "terminal",
        label: "终端",
        surface: "terminal",
        headerContent: (
          <TerminalHeader
            isDesktop={isDesktop}
            terminals={visibleTerminals}
            activeTerminalId={activeTerminalId}
            workspaceRoot={workspace.currentWorkspaceRoot}
            commandLabels={terminalCommandLabels}
            creating={terminalCreating}
            onSelect={selectTerminal}
            onCreate={() => void createTerminalSession()}
            onClear={clearActiveTerminal}
            onClose={(id) => void closeTerminalSession(id)}
          />
        ),
        renderContent: ({ active, viewportRect }) => (
          <TerminalPane
            isDesktop={isDesktop}
            platform={runtime.effectivePlatform}
            active={active}
            viewportRect={viewportRect}
            state={terminalPaneState}
            actions={terminalPaneActions}
          />
        ),
      },
    ];
  }, [
    activeTerminalId,
    clearActiveTerminal,
    closeTerminalSession,
    createTerminalSession,
    devPreviewIds,
    isDesktop,
    isDevRightPanePreview,
    runtime.effectivePlatform,
    selectTerminal,
    terminalCommandLabels,
    terminalCreating,
    terminalPaneActions,
    terminalPaneState,
    visibleTerminals,
    workspace.currentWorkspaceRoot,
  ]);

  const isSettings = view === "settings";
  const isBottomDock = rightPane.dock === "bottom";

  const workspaceBadge = workspace.currentWorkspaceRoot ? (
    <span
      data-titlebar-workspace
      title={workspace.currentWorkspaceRoot}
      className="pointer-events-none hidden max-w-[180px] shrink-0 items-center gap-1 rounded-xs border border-accent-border bg-accent-tint px-1.5 py-0.5 font-mono text-meta text-accent sm:inline-flex"
    >
      <FolderOpen size={11} strokeWidth={1.8} aria-hidden className="shrink-0" />
      <span className="truncate">{workspaceBasename(workspace.currentWorkspaceRoot)}</span>
    </span>
  ) : undefined;

  const rightPaneToggle = rightPane.hasModules
    ? {
        open: rightPane.open,
        dock: rightPane.dock,
        onToggle: rightPane.toggle,
        hasActivity: !isDevRightPanePreview && terminalHasActivity,
      }
    : undefined;

  return (
    <div className="flex h-screen w-full overflow-hidden bg-surface-sidebar text-fg">
      {/* 对话主工作台与工作面板在切入设置页时常驻挂载并以 hidden + inert 保活，不卸载终端等交互实例（ADR-0026）。 */}
      <div
        data-workbench-chat
        hidden={isSettings}
        inert={isSettings || undefined}
        className={cn(
          "min-h-0 min-w-0 flex-1 flex-col overflow-hidden",
          isSettings ? "hidden" : "flex",
        )}
      >
        <TitleBar
          title={chatSessions.sessionTitle}
          platform={runtime.effectivePlatform}
          isDesktop={isDesktop}
          isMaximized={windowMaximized.isMaximized}
          onToggleMaximize={windowMaximized.toggleMaximize}
          sidebar={{
            collapsed: sidebarCollapsed,
            onToggle: rightPane.handleToggleSidebar,
          }}
          badge={workspaceBadge}
          {...(rightPaneToggle ? { rightPaneToggle } : {})}
        />

        {/* 统一 40px 底座顶栏下方：左栏与中/右（或底）圆角独立嵌面同高起跳，消除双层错位顶栏。 */}
        <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
          {!sidebarCollapsed && (
            <Sidebar
              view={view}
              sessions={chatSessions.sessions}
              selectedSessionId={chatSessions.activeSessionId}
              activeSessionIds={activeBusySessionIds}
              sessionsLoading={chatSessions.sessionsLoading}
              sidebarError={chatSessions.sidebarError}
              onNewSession={handleNewSession}
              onSelectSession={handleSelectSession}
              onRenameSession={chatSessions.renameSessionById}
              onDeleteSession={handleDeleteSession}
              onClearSidebarError={chatSessions.clearSidebarError}
              onOpenSettings={() => openSettings("general")}
            />
          )}

          <div
            data-workbench-stage
            className={cn(
              "flex min-h-0 min-w-0 flex-1 overflow-hidden pr-1.5 pb-1.5",
              sidebarCollapsed && "pl-1.5",
              isBottomDock ? "flex-col" : "flex-row",
            )}
          >
            <div
              data-canvas-sheet
              className={cn(
                "flex min-h-0 flex-1 flex-col overflow-hidden rounded-sm bg-surface-canvas shadow-sheet",
                isBottomDock ? "min-w-0" : "min-w-[min(420px,100%)]",
              )}
            >
              <div
                ref={chatScrollRef}
                data-canvas-scroll
                className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto"
              >
                <main ref={chatContentRef} className="flex min-w-0 flex-1 flex-col">
                  <ChatWorkspace
                    sessionKey={sessionKey}
                    isDesktop={isDesktop}
                    active={!isSettings}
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
                    {...(chatTerminalLink ? { terminalLink: chatTerminalLink } : {})}
                  />
                </main>
              </div>
            </div>

            <RightPane
              open={rightPane.open}
              visible={!isSettings}
              modules={rightPaneModules}
              activeModuleId={rightPane.activeModuleId}
              visitedModuleIds={rightPane.visitedModuleIds}
              layout={{
                dock: rightPane.dock,
                size: rightPane.renderedSize,
                minSize: rightPane.bounds.min,
                maxSize: rightPane.bounds.max,
                onToggleDock: rightPane.toggleDock,
                onPreviewSize: rightPane.previewSize,
                onCommitSize: rightPane.commitSize,
                onResetSize: rightPane.resetSize,
              }}
              onSelectModule={rightPane.selectModule}
              onViewportRectChange={rightPane.handleViewportRectChange}
            />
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

      {isSettings && (
        <div className="h-full min-h-0 min-w-0 flex-1 overflow-hidden">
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
            renderTopBar={(leadingAction) => (
              <TitleBar
                title=""
                platform={runtime.effectivePlatform}
                isDesktop={isDesktop}
                isMaximized={windowMaximized.isMaximized}
                onToggleMaximize={windowMaximized.toggleMaximize}
                leadingAction={leadingAction}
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
