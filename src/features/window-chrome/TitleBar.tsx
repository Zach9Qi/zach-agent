import PanelBottom from "~icons/lucide/panel-bottom";
import PanelLeft from "~icons/lucide/panel-left";
import PanelRight from "~icons/lucide/panel-right";
import Terminal from "~icons/lucide/terminal";
import type { ReactNode } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { closeWindow, minimizeWindow } from "@/services/window";
import type { Platform } from "@/types/ipc-common";
import type { WorkbenchPaneDock } from "@/types/ui-navigation";

import { useWindowMaximized } from "./use-window-maximized";

// 窗口控制失败（例如权限被收紧）不应让界面崩溃，只是按钮无效。
function ignoreFailure(action: () => Promise<void>) {
  return () => {
    action().catch(() => undefined);
  };
}

// Windows 11 原生标题栏三键使用统一 12×12 视口与 10×10 视觉外框（所有水平/垂直线落在 .5 像素中心），
// 避免 Lucide 图标集中 Square(18/24) 与 Minus(14/24)、X(12/24) 比例悬殊，并在最大化态切换为标准重叠双框还原图标。
function WindowMinimizeIcon() {
  return (
    <svg
      width={12}
      height={12}
      viewBox="0 0 12 12"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.1}
      strokeLinecap="round"
      aria-hidden
    >
      <line x1="1.5" y1="6.5" x2="10.5" y2="6.5" />
    </svg>
  );
}

function WindowMaximizeIcon() {
  return (
    <svg
      width={12}
      height={12}
      viewBox="0 0 12 12"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.1}
      aria-hidden
    >
      <rect x="1.5" y="1.5" width="9" height="9" rx="1.5" />
    </svg>
  );
}

function WindowRestoreIcon() {
  return (
    <svg
      width={12}
      height={12}
      viewBox="0 0 12 12"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.1}
      aria-hidden
    >
      <rect x="1.5" y="3.5" width="7" height="7" rx="1.25" />
      <path d="M3.5 3.5V2.75A1.25 1.25 0 0 1 4.75 1.5H9.25A1.25 1.25 0 0 1 10.5 2.75V7.25A1.25 1.25 0 0 1 9.25 8.5H8.5" />
    </svg>
  );
}

function WindowCloseIcon() {
  return (
    <svg
      width={12}
      height={12}
      viewBox="0 0 12 12"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.1}
      strokeLinecap="round"
      aria-hidden
    >
      <path d="M1.5 1.5L10.5 10.5M10.5 1.5L1.5 10.5" />
    </svg>
  );
}

export interface TitleBarRightPaneToggle {
  open: boolean;
  dock?: WorkbenchPaneDock;
  onToggle: () => void;
  /** 存在运行中或待交互工作面板任务时在按钮右上角展示 6px 呼吸点（ADR-0026）。 */
  hasActivity?: boolean;
  label?: string;
}

export interface TitleBarSidebarControl {
  collapsed: boolean;
  onToggle: () => void;
}

export interface TitleBarProps {
  title?: string;
  platform?: Platform | null;
  isDesktop?: boolean;
  /** 可选受控最大化态（由顶层常驻壳传入，避免切页重挂时图标闪烁）；未传时由组件自身同步窗口状态。 */
  isMaximized?: boolean;
  onToggleMaximize?: () => void;
  /** 对话态品牌徽标与侧栏收折/展开开关（展开态定宽 220px 与左栏右缘精准对齐）。 */
  sidebar?: TitleBarSidebarControl;
  /** 设置页等非对话态的左侧定宽插槽（占宽 220px，承载返回按钮与视图名）。 */
  leadingAction?: ReactNode;
  /** 标题之后、面板开关与窗口三键之前的可选只读状态插槽。 */
  trailing?: ReactNode;
  /** 工作面板唯一开关（仅在已注册至少 1 个模块时传入，随停靠方位切换图标与文案）。 */
  rightPaneToggle?: TitleBarRightPaneToggle;
}

// 全局 40px 统一底座顶栏（patterns.md 第 1 节与 ADR-0026）：
// 位于所有工作嵌面之外，使左导航、中对话与右/底工作面板站在同一水平起点；
// Windows/Linux 三键恒贴窗口右上角 0px 热区，macOS 恒留左侧 72px 交通灯安全距。
export function TitleBar({
  title = "zach-agent",
  platform = null,
  isDesktop = false,
  isMaximized: controlledMaximized,
  onToggleMaximize,
  sidebar,
  leadingAction,
  trailing,
  rightPaneToggle,
}: TitleBarProps) {
  const showWindowControls = isDesktop && (platform === "windows" || platform === "linux");
  const internalWindowState = useWindowMaximized(
    showWindowControls && controlledMaximized === undefined,
  );
  const isMaximized = controlledMaximized ?? internalWindowState.isMaximized;
  const handleToggleMaximize = onToggleMaximize ?? internalWindowState.toggleMaximize;

  const isBottomDock = rightPaneToggle?.dock === "bottom";
  const defaultPaneLabel = isBottomDock
    ? rightPaneToggle?.open
      ? "收起底部面板"
      : "展开底部面板"
    : rightPaneToggle?.open
      ? "收起右侧面板"
      : "展开右侧面板";
  const rightPaneLabel = rightPaneToggle?.label ?? defaultPaneLabel;
  const rightPaneActivityLabel = isBottomDock ? "底部面板有活跃任务" : "右侧面板有活跃任务";
  const rightPaneShortcut = platform === "macos" ? "⌘J" : "Ctrl+J";
  const hasLeadingSection = sidebar !== undefined || leadingAction !== undefined;

  return (
    <header
      data-tauri-drag-region
      className={cn(
        "flex h-10 shrink-0 items-center bg-surface-sidebar select-none",
        !hasLeadingSection && (platform === "macos" ? "pl-[72px]" : "pl-3"),
        showWindowControls ? "pr-0" : "pr-2.5",
      )}
    >
      {sidebar !== undefined && (
        <>
          <div
            data-tauri-drag-region
            className={cn(
              "flex h-full shrink-0 items-center gap-2",
              platform === "macos" ? "pl-[72px]" : "pl-3",
              sidebar.collapsed ? "pr-1.5" : "w-[220px] justify-between pr-2",
            )}
          >
            <span className="pointer-events-none inline-flex min-w-0 items-center gap-2">
              <span
                aria-hidden
                className="inline-flex size-5 shrink-0 items-center justify-center rounded-xs border border-accent-border bg-accent-tint text-accent"
              >
                <Terminal size={12} strokeWidth={1.9} />
              </span>
              <span className="truncate text-ui font-semibold text-fg">zach-agent</span>
            </span>
            <Button
              size="icon-md"
              aria-label={sidebar.collapsed ? "展开侧栏" : "收起侧栏"}
              title={sidebar.collapsed ? "展开侧栏" : "收起侧栏"}
              className="shrink-0"
              onClick={sidebar.onToggle}
            >
              <PanelLeft size={16} strokeWidth={1.6} aria-hidden />
            </Button>
          </div>
          {sidebar.collapsed && (
            <span aria-hidden className="pointer-events-none mr-2 h-3.5 w-px shrink-0 bg-hairline" />
          )}
        </>
      )}

      {sidebar === undefined && leadingAction !== undefined && (
        <div
          data-tauri-drag-region
          className={cn(
            "flex h-full w-[220px] shrink-0 items-center gap-1.5 pr-2.5",
            platform === "macos" ? "pl-[72px]" : "pl-2.5",
          )}
        >
          {leadingAction}
        </div>
      )}

      <div
        data-tauri-drag-region
        className={cn(
          "flex h-full min-w-0 flex-1 items-center gap-2 pr-2",
          sidebar !== undefined && !sidebar.collapsed && "pl-1",
        )}
      >
        {title.length > 0 && (
          <span data-tauri-drag-region className="min-w-0 truncate text-ui font-medium text-fg">
            {title}
          </span>
        )}
      </div>

      {trailing && (
        <div data-tauri-drag-region className="mr-1.5 flex shrink-0 items-center">
          {trailing}
        </div>
      )}

      {rightPaneToggle && (
        <Button
          size="icon-md"
          aria-label={rightPaneLabel}
          aria-expanded={rightPaneToggle.open}
          title={`${rightPaneLabel} (${rightPaneShortcut})`}
          className={cn(
            "relative shrink-0",
            showWindowControls && "mr-1.5",
            rightPaneToggle.open && "bg-fill-selected text-fg hover:bg-fill-selected",
          )}
          onClick={rightPaneToggle.onToggle}
        >
          {isBottomDock ? (
            <PanelBottom size={16} strokeWidth={1.6} aria-hidden />
          ) : (
            <PanelRight size={16} strokeWidth={1.6} aria-hidden />
          )}
          {rightPaneToggle.hasActivity && (
            <span
              aria-label={rightPaneActivityLabel}
              className="pointer-events-none absolute top-1 right-1 size-1.5 rounded-full bg-accent dot-accent-halo animate-breathe"
            />
          )}
        </Button>
      )}

      {showWindowControls && (
        <div className="flex h-full shrink-0">
          <Button
            aria-label="最小化"
            className="h-10 w-11 rounded-none"
            onClick={ignoreFailure(minimizeWindow)}
          >
            <WindowMinimizeIcon />
          </Button>
          <Button
            aria-label={isMaximized ? "还原" : "最大化"}
            className="h-10 w-11 rounded-none"
            onClick={handleToggleMaximize}
          >
            {isMaximized ? <WindowRestoreIcon /> : <WindowMaximizeIcon />}
          </Button>
          <Button
            aria-label="关闭"
            variant="danger"
            className="h-10 w-11 rounded-none"
            onClick={ignoreFailure(closeWindow)}
          >
            <WindowCloseIcon />
          </Button>
        </div>
      )}
    </header>
  );
}
