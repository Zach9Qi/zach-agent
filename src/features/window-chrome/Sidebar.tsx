import Settings from "~icons/lucide/settings";
import SquarePen from "~icons/lucide/square-pen";

import { ListRow } from "@/lib/ui/list-row";
import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";
import type { WorkbenchView } from "@/types/ui-navigation";

import { SessionList } from "./SessionList";

const ICON = { size: 16, strokeWidth: 1.6, "aria-hidden": true } as const;

export interface SidebarProps {
  view: WorkbenchView;
  sessions: readonly SessionSummaryDto[];
  selectedSessionId: string | null;
  activeSessionIds?: ReadonlySet<string>;
  sessionsLoading?: boolean;
  sidebarError?: IpcError | null;
  now?: Date;
  onNewSession: () => void;
  onSelectSession: (sessionId: string) => void;
  onRenameSession: (sessionId: string, title: string) => Promise<boolean>;
  onDeleteSession: (sessionId: string) => Promise<boolean>;
  onClearSidebarError?: () => void;
  onOpenSettings: () => void;
}

// 统一顶栏下方的 220px 实体左栏（patterns.md 第 1、2 节）：与中/右嵌面齐平起跳。
export function Sidebar({
  view,
  sessions,
  selectedSessionId,
  activeSessionIds,
  sessionsLoading = false,
  sidebarError = null,
  now,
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
      className="flex h-full w-[220px] shrink-0 flex-col bg-surface-sidebar select-none"
    >
      <div className="px-2.5 pt-0.5 pb-2">
        <ListRow
          icon={
            <SquarePen
              size={15}
              strokeWidth={1.7}
              aria-hidden
              className="shrink-0 text-fg-secondary"
            />
          }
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
      <div className="border-t border-hairline px-2 py-1.5">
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
