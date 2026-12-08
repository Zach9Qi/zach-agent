import { Minus, PanelLeft, Square, X } from "lucide-react";
import type { ReactNode } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { closeWindow, minimizeWindow, toggleMaximizeWindow } from "@/services/window";
import type { Platform } from "@/types/ipc-common";

// 窗口控制失败（例如权限被收紧）不应让界面崩溃，只是按钮无效。
function ignoreFailure(action: () => Promise<void>) {
  return () => {
    action().catch(() => undefined);
  };
}

export interface TitleBarProps {
  title?: string;
  platform?: Platform | null;
  isDesktop?: boolean;
  sidebarCollapsed?: boolean;
  onExpandSidebar?: () => void;
  leadingAction?: ReactNode;
  /** 标题之后、窗口三键之前的只读状态插槽（如会话缓存命中率，T-055）。 */
  trailing?: ReactNode;
}

// 右栏顶部 .surface-glass 粘性导航条（patterns.md 第 1 节与 ADR-0010 第 5 节）。
// 空白与标题区挂接 data-tauri-drag-region，确保左栏收折后仍可拖动窗口；按钮本身不挂该属性，避免阻断点击。
export function TitleBar({
  title = "zach-agent",
  platform = null,
  isDesktop = false,
  sidebarCollapsed = false,
  onExpandSidebar,
  leadingAction,
  trailing,
}: TitleBarProps) {
  const showWindowControls = isDesktop && (platform === "windows" || platform === "linux");
  // macOS 原生 Overlay 交通灯嵌在窗口左上角：左栏收折后右栏顶栏须预留 72px 安全距再放“展开侧栏”按钮。
  const macosCollapsedInset = sidebarCollapsed && platform === "macos";

  return (
    <header
      data-tauri-drag-region
      className={cn(
        "surface-glass sticky top-0 z-10 flex h-11 shrink-0 items-center gap-2 select-none",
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
      <span data-tauri-drag-region className="min-w-0 flex-1 truncate text-ui font-medium text-fg">
        {title}
      </span>
      {trailing}
      {showWindowControls && (
        <div className="flex h-full shrink-0">
          <Button
            aria-label="最小化"
            className="h-11 w-11 rounded-none"
            onClick={ignoreFailure(minimizeWindow)}
          >
            <Minus size={14} strokeWidth={1.6} aria-hidden />
          </Button>
          <Button
            aria-label="最大化"
            className="h-11 w-11 rounded-none"
            onClick={ignoreFailure(toggleMaximizeWindow)}
          >
            <Square size={14} strokeWidth={1.6} aria-hidden />
          </Button>
          <Button
            aria-label="关闭"
            variant="danger"
            className="h-11 w-11 rounded-none"
            onClick={ignoreFailure(closeWindow)}
          >
            <X size={14} strokeWidth={1.6} aria-hidden />
          </Button>
        </div>
      )}
    </header>
  );
}
