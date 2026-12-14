import BookOpen from "~icons/lucide/book-open";
import ChartColumn from "~icons/lucide/chart-column";
import Ellipsis from "~icons/lucide/ellipsis";
import PanelLeft from "~icons/lucide/panel-left";
import Puzzle from "~icons/lucide/puzzle";
import Settings from "~icons/lucide/settings";
import SquarePen from "~icons/lucide/square-pen";
import Terminal from "~icons/lucide/terminal";
import { useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { ListRow } from "@/lib/ui/list-row";

import { Composer } from "./Composer";
import { Conversation } from "./Conversation";
import { SESSION_GROUPS } from "./demo-data";

const ICON = { size: 16, strokeWidth: 1.6, "aria-hidden": true } as const;

function Sidebar({ current, onSelect }: { current: string; onSelect: (id: string) => void }) {
  return (
    <nav aria-label="侧栏" className="flex w-[220px] shrink-0 flex-col bg-surface-sidebar">
      <div className="px-2.5 pt-0.5 pb-2">
        <ListRow
          icon={<SquarePen size={15} strokeWidth={1.7} aria-hidden className="shrink-0 text-fg-secondary" />}
          label="新建会话"
          className="bg-surface-raised font-medium text-fg shadow-card hover:bg-fill-hover"
        />
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-2">
        {SESSION_GROUPS.map((group) => (
          <section key={group.label} aria-label={group.label} className="mt-4">
            <h3 className="px-2.5 pb-1 text-meta text-fg-secondary">{group.label}</h3>
            <ul>
              {group.sessions.map((session) => (
                <li key={session.id}>
                  <ListRow label={session.title} selected={session.id === current} onClick={() => onSelect(session.id)} />
                </li>
              ))}
            </ul>
          </section>
        ))}
      </div>
      <div className="border-t border-hairline px-2 py-1.5">
        <ListRow icon={<BookOpen {...ICON} />} label="知识库" />
        <ListRow icon={<Puzzle {...ICON} />} label="插件" />
        <ListRow icon={<ChartColumn {...ICON} />} label="用量与审计" />
        <ListRow icon={<Settings {...ICON} />} label="设置" className="mt-1" />
      </div>
    </nav>
  );
}

// 统一 40px 底座顶栏与等高圆角嵌面工作台实景（patterns.md 第 1、2 节）。浏览器预览里不渲染窗口控制按钮。
export function Workbench() {
  const [collapsed, setCollapsed] = useState(false);
  const [current, setCurrent] = useState("s1");
  const title = SESSION_GROUPS.flatMap((g) => g.sessions).find((s) => s.id === current)?.title ?? "";

  return (
    <div className="flex h-[calc(100vh-44px)] min-h-[600px] flex-col border-y border-hairline bg-surface-sidebar">
      <header data-tauri-drag-region className="flex h-10 shrink-0 items-center bg-surface-sidebar pr-2.5 select-none">
        <div
          data-tauri-drag-region
          className={cn(
            "flex h-full shrink-0 items-center gap-2 pl-3",
            collapsed ? "pr-1.5" : "w-[220px] justify-between pr-2",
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
          <Button size="icon-md" aria-label={collapsed ? "展开侧栏" : "收起侧栏"} className="shrink-0" onClick={() => setCollapsed((v) => !v)}>
            <PanelLeft {...ICON} />
          </Button>
        </div>
        {collapsed && <span aria-hidden className="pointer-events-none mr-2 h-3.5 w-px shrink-0 bg-hairline" />}
        <h2 data-tauri-drag-region className={cn("min-w-0 flex-1 truncate text-ui font-medium text-fg", !collapsed && "pl-1")}>
          {title}
        </h2>
        <Button size="icon-md" aria-label="更多操作" className="shrink-0">
          <Ellipsis {...ICON} />
        </Button>
      </header>
      <div className="flex min-h-0 flex-1 overflow-hidden">
        {!collapsed && <Sidebar current={current} onSelect={setCurrent} />}
        <div className={cn("flex min-h-0 min-w-0 flex-1 pr-1.5 pb-1.5", collapsed && "pl-1.5")}>
          <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden rounded-sm bg-surface-canvas shadow-sheet">
            <div className="relative min-h-0 flex-1 overflow-y-auto">
              <Conversation />
              {/* T-044：停靠层整宽 + composer-fade 遮挡，与 patterns.md 第 6 节一致。 */}
              <div className="sticky bottom-0 z-10 w-full">
                <div
                  aria-hidden
                  className="composer-fade pointer-events-none absolute inset-x-0 -top-8 bottom-0"
                />
                <div className="relative mx-auto w-full max-w-[1000px] px-6 pt-2 pb-4">
                  <Composer />
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
