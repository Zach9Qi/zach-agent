import { PanelLeft, PanelRight } from "lucide-react";
import type { ReactNode } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { closeWindow, minimizeWindow } from "@/services/window";
import type { Platform } from "@/types/ipc-common";

import { useWindowMaximized } from "./use-window-maximized";

// 窗口控制失败（例如权限被收紧）不应让界面崩溃，只是按钮无效。
function ignoreFailure(action: () => Promise<void>) {
  return () => {
    action().catch(() => undefined);
  };
}

// Windows 11 原生标题栏三键使用统一 12×12 视口与 10×10 视觉外框（所有水平/垂直线落在 .5 像素中心），
// 避免 lucide-react 中 Square(18/24) 与 Minus(14/24)、X(12/24) 比例悬殊，并在最大化态切换为标准重叠双框还原图标。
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
  onToggle: () => void;
  /** 存在运行中或待交互右栏任务时在按钮右上角展示 6px 呼吸点（ADR-0026）。 */
  hasActivity?: boolean;
  label?: string;
}

export interface TitleBarProps {
  title?: string;
  platform?: Platform | null;
  isDesktop?: boolean;
  /** 可选受控最大化态（由顶层常驻壳传入，避免切页重挂时图标闪烁）；未传时由组件自身同步窗口状态。 */
  isMaximized?: boolean;
  onToggleMaximize?: () => void;
  sidebarCollapsed?: boolean;
  onExpandSidebar?: () => void;
  leadingAction?: ReactNode;
  /** 标题紧邻的轻量上下文徽标（如已绑定的工作区目录名）。 */
  badge?: ReactNode;
  /** 标题之后、窗口三键之前的可选只读状态插槽。 */
  trailing?: ReactNode;
  /** 右侧按需面板开关（仅在已注册至少 1 个右栏模块时传入，避免渲染空壳占位按钮）。 */
  rightPaneToggle?: TitleBarRightPaneToggle;
}

// 右栏顶部固定导航条（patterns.md 第 1 节与 ADR-0010 第 5 节）：由外壳放在滚动区之外，正文不会滚到它下面，
// 因此不需要磨砂层；画布贴齐窗口右上角，Windows/Linux 三键随之紧贴窗口边缘。
// 空白与标题区挂接 data-tauri-drag-region，确保左栏收折后仍可拖动窗口；按钮本身不挂该属性，避免阻断点击。
export function TitleBar({
  title = "zach-agent",
  platform = null,
  isDesktop = false,
  isMaximized: controlledMaximized,
  onToggleMaximize,
  sidebarCollapsed = false,
  onExpandSidebar,
  leadingAction,
  badge,
  trailing,
  rightPaneToggle,
}: TitleBarProps) {
  const showWindowControls = isDesktop && (platform === "windows" || platform === "linux");
  const internalWindowState = useWindowMaximized(
    showWindowControls && controlledMaximized === undefined,
  );
  const isMaximized = controlledMaximized ?? internalWindowState.isMaximized;
  const handleToggleMaximize = onToggleMaximize ?? internalWindowState.toggleMaximize;
  // macOS 原生 Overlay 交通灯嵌在窗口左上角：左栏收折后右栏顶栏须预留 72px 安全距再放“展开侧栏”按钮。
  const macosCollapsedInset = sidebarCollapsed && platform === "macos";
  const rightPaneLabel =
    rightPaneToggle?.label ?? (rightPaneToggle?.open ? "收起右侧面板" : "展开右侧面板");
  const rightPaneShortcut = platform === "macos" ? "⌘J" : "Ctrl+J";

  return (
    <header
      data-tauri-drag-region
      className={cn(
        "flex h-11 shrink-0 items-center gap-2 border-b border-hairline bg-surface-canvas select-none",
        macosCollapsedInset ? "pl-[72px]" : sidebarCollapsed ? "pl-3" : "pl-4",
        showWindowControls ? "pr-0" : "pr-3",
      )}
    >
      {sidebarCollapsed && onExpandSidebar && (
        <Button size="icon-md" aria-label="展开侧栏" className="shrink-0" onClick={onExpandSidebar}>
          <PanelLeft size={16} strokeWidth={1.6} aria-hidden />
        </Button>
      )}
      {leadingAction}
      <div data-tauri-drag-region className="flex min-w-0 flex-1 items-center gap-2">
        <span data-tauri-drag-region className="min-w-0 truncate text-ui font-medium text-fg">
          {title}
        </span>
        {badge}
      </div>
      {trailing}
      {rightPaneToggle && (
        <Button
          size="icon-md"
          aria-label={rightPaneLabel}
          aria-expanded={rightPaneToggle.open}
          title={`${rightPaneLabel} (${rightPaneShortcut})`}
          className={cn(
            "relative shrink-0",
            rightPaneToggle.open && "bg-fill-selected text-fg hover:bg-fill-selected",
          )}
          onClick={rightPaneToggle.onToggle}
        >
          <PanelRight size={16} strokeWidth={1.6} aria-hidden />
          {rightPaneToggle.hasActivity && (
            <span
              aria-label="右侧面板有活跃任务"
              className="pointer-events-none absolute top-1 right-1 size-1.5 rounded-full bg-accent dot-accent-halo animate-breathe"
            />
          )}
        </Button>
      )}
      {showWindowControls && (
        <div className="flex h-full shrink-0">
          <Button
            aria-label="最小化"
            className="h-11 w-11 rounded-none"
            onClick={ignoreFailure(minimizeWindow)}
          >
            <WindowMinimizeIcon />
          </Button>
          <Button
            aria-label={isMaximized ? "还原" : "最大化"}
            className="h-11 w-11 rounded-none"
            onClick={handleToggleMaximize}
          >
            {isMaximized ? <WindowRestoreIcon /> : <WindowMaximizeIcon />}
          </Button>
          <Button
            aria-label="关闭"
            variant="danger"
            className="h-11 w-11 rounded-none"
            onClick={ignoreFailure(closeWindow)}
          >
            <WindowCloseIcon />
          </Button>
        </div>
      )}
    </header>
  );
}
