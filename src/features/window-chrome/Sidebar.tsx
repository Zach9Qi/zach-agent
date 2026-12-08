import { PanelLeft, Settings, SquarePen, Terminal } from "lucide-react";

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
      className="flex h-full w-[248px] shrink-0 flex-col bg-surface-sidebar select-none"
    >
      <div
        data-tauri-drag-region
        className={cn(
          "flex h-11 shrink-0 items-center gap-2 pr-2",
          // macOS 原生 Overlay 交通灯占据左栏左上角，预留 72px 安全距。
          platform === "macos" ? "pl-[72px]" : "pl-3",
        )}
      >
        <span
          className="pointer-events-none inline-flex min-w-0 flex-1 items-center gap-2"
        >
          <span
            aria-hidden
            className="inline-flex size-5 shrink-0 items-center justify-center rounded-xs border border-accent-border bg-accent-tint text-accent"
          >
            <Terminal size={12} strokeWidth={1.9} />
          </span>
          <span className="truncate text-ui font-semibold text-fg">
            zach-agent
          </span>
        </span>
        <Button size="icon-md" aria-label="收起侧栏" className="shrink-0" onClick={onCollapse}>
          <PanelLeft {...ICON} />
        </Button>
      </div>
      <div className="px-2.5 pb-2">
        <ListRow
          icon={<SquarePen size={15} strokeWidth={1.7} aria-hidden className="shrink-0 text-fg-secondary" />}
          label="新建会话"
          className="bg-surface-raised font-medium text-fg shadow-card hover:bg-fill-hover"
          onClick={onNewSession}
        />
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
          icon={<Settings {...ICON} />}
          label="设置"
          selected={view === "settings"}
          onClick={onOpenSettings}
        />
      </div>
    </nav>
  );
}
