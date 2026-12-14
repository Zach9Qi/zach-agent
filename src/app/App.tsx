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
import type { RightPaneModuleId } from "@/types/ui-navigation";

import { useWorkbenchController } from "./hooks/use-workbench-controller";

// 生产构建里 import.meta.env.DEV 被替换成 false，整个三元连同动态 import 一起作为死代码删除，
// 样板页不会进 dist。静态 import 能否被摇树取决于模块副作用判断，不可靠（T-006 设计要点）。
const DesignSpecimen = import.meta.env.DEV
  ? lazy(() =>
      import("@/dev/design-specimen/DesignSpecimen").then((m) => ({ default: m.DesignSpecimen })),
    )
  : null;

// 仅在开发态显式带 ?rightPanePreview=1|multi 时懒加载占位预览内容，辅助单/多模块右栏布局单测与 E2E 验收；
// 生产构建零打入，默认直接挂载真实终端模块（ADR-0026）。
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
    chatScrollRef,
    chatContentRef,
    windowMaximized,
    rightPane,
    terminals,
    prompts,
    runtime,
    chat,
    setSettingsTab,
    handleThemeChange,
    openSettings,
    handleBackToChat,
    handleNewSession,
    handleSelectSession,
    handleSelectModelWithContextRefresh,
  } = useWorkbenchController(rightPaneModuleIds, isDevRightPanePreview);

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
            workspaceRoot={chat.workspace.root}
            {...terminals.header}
          />
        ),
        renderContent: ({ active, viewportRect }) => (
          <TerminalPane
            isDesktop={isDesktop}
            platform={runtime.effectivePlatform}
            active={active}
            viewportRect={viewportRect}
            state={terminals.paneState}
            actions={terminals.paneActions}
          />
        ),
      },
    ];
  }, [
    chat.workspace.root,
    devPreviewIds,
    isDesktop,
    isDevRightPanePreview,
    runtime.effectivePlatform,
    terminals.header,
    terminals.paneActions,
    terminals.paneState,
  ]);

  const isSettings = view === "settings";
  const isBottomDock = rightPane.dock === "bottom";

  const rightPaneToggle = rightPane.hasModules
    ? {
        open: rightPane.open,
        dock: rightPane.dock,
        onToggle: rightPane.toggle,
        hasActivity: !isDevRightPanePreview && terminals.hasActivity,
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
          title={chat.sessionTitle}
          platform={runtime.effectivePlatform}
          isDesktop={isDesktop}
          isMaximized={windowMaximized.isMaximized}
          onToggleMaximize={windowMaximized.toggleMaximize}
          sidebar={{
            collapsed: sidebarCollapsed,
            onToggle: rightPane.handleToggleSidebar,
          }}
          {...(rightPaneToggle ? { rightPaneToggle } : {})}
        />

        {/* 统一 40px 底座顶栏下方：左栏与中/右（或底）圆角独立嵌面同高起跳，消除双层错位顶栏。 */}
        <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
          {!sidebarCollapsed && (
            <Sidebar
              view={view}
              {...chat.sidebar}
              onNewSession={handleNewSession}
              onSelectSession={handleSelectSession}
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
                    sessionKey={chat.sessionKey}
                    isDesktop={isDesktop}
                    active={!isSettings}
                    onOpenSettings={openSettings}
                    onOpenPromptSettings={() => openSettings("prompts")}
                    runtime={{
                      ...runtime.chatRuntime,
                      onSelectModel: handleSelectModelWithContextRefresh,
                    }}
                    conversation={chat.conversation}
                    workspace={{
                      ...chat.workspace,
                      securityPolicy: runtime.securityPolicy,
                      onSetContentTrust: runtime.handleSetWorkspaceContentTrust,
                    }}
                    approvalMode={chat.approvalMode}
                    preset={chat.preset}
                    approvals={chat.approvals}
                    rewind={chat.rewind}
                    compaction={chat.compaction}
                    scroll={chat.scroll}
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

        {chat.rewindDialog && (
          <RewindConfirmDialog
            currentWorkspaceRoot={chat.workspace.root}
            {...chat.rewindDialog}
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
            onBack={handleBackToChat}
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
            runtime={runtime.settingsRuntime}
            prompts={prompts}
            security={runtime.settingsSecurity}
            terminal={runtime.settingsTerminal}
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
