import { Plus, Terminal, X } from "lucide-react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import type { TerminalAttachOptions } from "@/services/terminal";
import type { Platform } from "@/types/ipc-common";
import type {
  TerminalAttachInput,
  TerminalSessionDto,
  TerminalSnapshotDto,
} from "@/types/ipc-terminal";

import { XtermViewport, type TerminalViewportSize } from "./XtermViewport";

export interface TerminalPaneState {
  allTerminals: readonly TerminalSessionDto[];
  visibleTerminalIds: ReadonlySet<string>;
  activeTerminalId: string | null;
  clearSignals: Readonly<Record<string, number>>;
  focusSignals?: Readonly<Record<string, number>>;
  creating: boolean;
  error: string | null;
}

export interface TerminalPaneActions {
  onCreate: () => void;
  onDismissError: () => void;
  onRefresh: () => void;
  onAttach: (
    input: TerminalAttachInput,
    options: TerminalAttachOptions,
  ) => Promise<TerminalSnapshotDto>;
  onWriteInput: (terminalId: string, data: string) => Promise<void>;
  onResize: (terminalId: string, cols: number, rows: number) => Promise<void>;
  onViewportError: (message: string) => void;
}

export interface TerminalPaneProps {
  isDesktop: boolean;
  platform: Platform | null;
  active: boolean;
  viewportRect: TerminalViewportSize | null;
  state: TerminalPaneState;
  actions: TerminalPaneActions;
}

// 右侧终端工作面主体（ADR-0026 第 5 节）：
// - 浏览器预览态展示克制空态且零 IPC；
// - 桌面态无可见终端时展示轻引导与新建入口；
// - 活跃终端全量保活挂载，非当前标签以 hidden + inert 保留实例状态与历史输出。
export function TerminalPane({
  isDesktop,
  platform,
  active,
  viewportRect,
  state,
  actions,
}: TerminalPaneProps) {
  if (!isDesktop) {
    return (
      <div
        data-terminal-empty="preview"
        className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 bg-terminal-bg px-6 text-center text-terminal-fg"
      >
        <Terminal size={20} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <p className="text-ui font-medium text-fg">内置终端仅在桌面应用中可用</p>
        <p className="max-w-[260px] text-meta text-fg-secondary">
          当前为浏览器预览模式，无法启动本地 PTY 会话。
        </p>
      </div>
    );
  }

  const hasVisibleTerminal = state.visibleTerminalIds.size > 0 && state.activeTerminalId !== null;

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-terminal-bg text-terminal-fg">
      {state.error && (
        <div
          role="alert"
          className="flex shrink-0 items-center justify-between gap-2 border-b border-hairline bg-surface-canvas px-3 py-1.5 text-meta text-danger"
        >
          <span className="min-w-0 truncate">{state.error}</span>
          <div className="flex shrink-0 items-center gap-1">
            <Button size="xs" variant="plain" onClick={actions.onRefresh}>
              重试
            </Button>
            <Button size="icon-xs" aria-label="关闭终端报错" onClick={actions.onDismissError}>
              <X size={12} strokeWidth={1.6} aria-hidden />
            </Button>
          </div>
        </div>
      )}

      {!hasVisibleTerminal && (
        <div
          data-terminal-empty="idle"
          className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 px-6 text-center"
        >
          <Terminal size={20} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
          <div className="flex flex-col gap-1">
            <p className="text-ui font-medium text-fg">
              {state.creating ? "正在启动终端..." : "当前会话暂无终端"}
            </p>
            <p className="text-meta text-fg-secondary">
              新建本地终端以运行命令，或在 Agent 执行命令时自动查看输出。
            </p>
          </div>
          <Button size="sm" variant="outline" disabled={state.creating} onClick={actions.onCreate}>
            <Plus size={13} strokeWidth={1.7} aria-hidden />
            <span>新建终端</span>
          </Button>
        </div>
      )}

      {state.allTerminals.map((session) => {
        const isSelected =
          state.visibleTerminalIds.has(session.terminalId) &&
          session.terminalId === state.activeTerminalId;
        const isForeground = active && isSelected;
        return (
          <div
            key={session.terminalId}
            hidden={!isSelected}
            inert={!isSelected || undefined}
            className={cn(
              "min-h-0 min-w-0 flex-1 flex-col overflow-hidden",
              isSelected ? "flex" : "hidden",
            )}
          >
            <XtermViewport
              session={session}
              platform={platform}
              active={isForeground}
              viewportRect={isForeground ? viewportRect : null}
              clearSignal={state.clearSignals[session.terminalId] ?? 0}
              focusSignal={state.focusSignals?.[session.terminalId] ?? 0}
              onAttach={actions.onAttach}
              onWriteInput={actions.onWriteInput}
              onResize={actions.onResize}
              onError={actions.onViewportError}
            />
          </div>
        );
      })}
    </div>
  );
}
