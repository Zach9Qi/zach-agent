import { BookOpen, ChartColumn, PanelLeft, Puzzle, Settings, SquarePen } from "lucide-react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { ListRow } from "@/lib/ui/list-row";
import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { IpcError, Platform } from "@/types/ipc-common";
import type { WorkbenchView } from "@/types/ui-navigation";

import { SessionList } from "./SessionList";

const ICON = { size: 16, strokeWidth: 1.6, "aria-hidden": true } as const;

export interface SidebarProps {
  platform: Platform | null;
  view: WorkbenchView;
  sessions: readonly SessionSummaryDto[];
  selectedSessionId: string | null;
  activeSessionIds?: ReadonlySet<string>;
  sessionsLoading?: boolean;
  sidebarError?: IpcError | null;
  now?: Date;
  onCollapse: () => void;
  onNewSession: () => void;
  onSelectSession: (sessionId: string) => void;
  onRenameSession: (sessionId: string, title: string) => Promise<boolean>;
  onDeleteSession: (sessionId: string) => Promise<boolean>;
  onClearSidebarError?: () => void;
  onOpenSettings: () => void;
}

// 通顶左栏（patterns.md 第 1、2 节）：实体 bg-surface-sidebar，右侧 hairline 分隔。
export function Sidebar({
  platform,
  view,
  sessions,
  selectedSessionId,
  activeSessionIds,
  sessionsLoading = false,
  sidebarError = null,
  now,
  onCollapse,
  onNewSession,
  onSelectSession,
  onRenameSession,
  onDeleteSession,
  onClearSidebarError,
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
      <SessionList
        sessions={sessions}
        selectedSessionId={view === "chat" ? selectedSessionId : null}
        {...(activeSessionIds ? { activeSessionIds } : {})}
        loading={sessionsLoading}
        error={sidebarError}
        {...(now ? { now } : {})}
        onSelectSession={onSelectSession}
        onRenameSession={onRenameSession}
        onDeleteSession={onDeleteSession}
        {...(onClearSidebarError ? { onClearError: onClearSidebarError } : {})}
      />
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
