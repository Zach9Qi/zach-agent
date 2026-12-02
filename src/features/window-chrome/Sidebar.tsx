import { BookOpen, ChartColumn, PanelLeft, Puzzle, Settings, SquarePen } from "lucide-react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { ListRow } from "@/lib/ui/list-row";
import type { Platform, WorkbenchView } from "@/types/chat";

const ICON = { size: 16, strokeWidth: 1.6, "aria-hidden": true } as const;

export interface SidebarProps {
  platform: Platform | null;
  view: WorkbenchView;
  sessionTitle: string;
  onCollapse: () => void;
  onNewSession: () => void;
  onSelectChat: () => void;
  onOpenSettings: () => void;
}

// 通顶左栏（patterns.md 第 1、2 节）：实体 bg-surface-sidebar，右侧 hairline 分隔，不使用 bg-surface-subtle。
export function Sidebar({
  platform,
  view,
  sessionTitle,
  onCollapse,
  onNewSession,
  onSelectChat,
  onOpenSettings,
}: SidebarProps) {
  return (
    <nav
      aria-label="侧栏"
      className="flex h-full w-[248px] shrink-0 flex-col border-r border-hairline bg-surface-sidebar select-none"
    >
      <div
        data-tauri-drag-region
        className={cn(
          "flex h-11 shrink-0 items-center pr-2",
          // macOS 原生 Overlay 交通灯占据左栏左上角，预留 72px 安全距。
          platform === "macos" ? "pl-[72px]" : "pl-2",
        )}
      >
        <Button aria-label="收起侧栏" className="ml-auto size-7" onClick={onCollapse}>
          <PanelLeft {...ICON} />
        </Button>
      </div>
      <div className="px-2 pb-2">
        <ListRow icon={<SquarePen {...ICON} />} label="新建会话" onClick={onNewSession} />
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-2 py-2">
        <section aria-label="当前会话">
          <p className="px-2.5 pb-1 text-meta text-fg-secondary">当前会话</p>
          <ListRow label={sessionTitle} selected={view === "chat"} onClick={onSelectChat} />
        </section>
      </div>
      <div className="border-t border-hairline p-2">
        <ListRow
          icon={<BookOpen {...ICON} />}
          label="知识库"
          hint="后续版本"
          title="后续版本开放"
          disabled
        />
        <ListRow
          icon={<Puzzle {...ICON} />}
          label="插件"
          hint="后续版本"
          title="后续版本开放"
          disabled
        />
        <ListRow
          icon={<ChartColumn {...ICON} />}
          label="用量与审计"
          hint="后续版本"
          title="后续版本开放"
          disabled
        />
        <ListRow
          icon={<Settings {...ICON} />}
          label="设置"
          selected={view === "settings"}
          onClick={onOpenSettings}
          className="mt-1"
        />
      </div>
    </nav>
  );
}
