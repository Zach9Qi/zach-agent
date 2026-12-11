import { FolderOpen, Plus, Terminal, X } from "lucide-react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import type { TerminalAttachOptions } from "@/services/terminal";
import type { Platform } from "@/types/ipc-common";
import type {
  TerminalAttachInput,
  TerminalSessionDto,
  TerminalSnapshotDto,
} from "@/types/ipc-terminal";

import { formatTerminalFooterPath, shellShortLabel } from "./terminal-view-model";
import { XtermViewport, type TerminalViewportSize } from "./XtermViewport";

export interface TerminalPaneState {
  allTerminals: readonly TerminalSessionDto[];
  visibleTerminalIds: ReadonlySet<string>;
  activeTerminalId: string | null;
  workspaceRoot?: string | null;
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

function TerminalStatusFooter({
  session,
  workspaceRoot,
}: {
  session: TerminalSessionDto;
  workspaceRoot?: string | null;
}) {
  const displayPath = formatTerminalFooterPath(session.cwd, workspaceRoot);
  const statusText = session.awaitingInput
    ? "等待输入"
    : session.commandState.kind === "running"
      ? "运行中"
      : session.commandState.kind === "exited"
        ? `已退出 (${session.commandState.exitCode})`
        : null;

  return (
    <div
      data-terminal-footer
      className="flex h-[26px] shrink-0 items-center justify-between gap-3 border-t border-hairline bg-terminal-bg px-3.5 text-meta text-fg-secondary tabular-nums select-none"
    >
      <span
        title={session.cwd || undefined}
        className="inline-flex min-w-0 items-center gap-1.5 font-mono"
      >
        <FolderOpen size={11} strokeWidth={1.6} aria-hidden className="shrink-0" />
        <span className="truncate">{displayPath}</span>
      </span>

      <div className="flex shrink-0 items-center gap-2">
        {statusText !== null && (
          <>
            <span
              className={cn(
                session.awaitingInput && "font-medium text-warning",
                !session.awaitingInput && session.commandState.kind === "running" && "text-accent",
              )}
            >
              {statusText}
            </span>
            <span aria-hidden className="h-2.5 w-px bg-hairline" />
          </>
        )}
        <span className="font-mono">{shellShortLabel(session.shellKind)}</span>
        <span aria-hidden className="h-2.5 w-px bg-hairline" />
        <span className="font-mono">
          {session.cols}×{session.rows}
        </span>
      </div>
    </div>
  );
}

// 内置终端工作面主体（ADR-0026 第 5 节）：
// - 浏览器预览态展示克制空态且零 IPC；
// - 桌面态无可见终端时展示轻引导与新建入口；
// - 活跃终端全量保活挂载，非当前标签以 hidden + inert 保留实例状态与历史输出；
// - 底部 26px 轻量状态条承接 cwd / shell / 尺寸，解放顶部标签栏并与左中栏底部收口呼应。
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

  const activeSession =
    state.activeTerminalId !== null && state.visibleTerminalIds.has(state.activeTerminalId)
      ? (state.allTerminals.find((item) => item.terminalId === state.activeTerminalId) ?? null)
      : null;
  const hasVisibleTerminal = activeSession !== null;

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

      {activeSession && (
        <TerminalStatusFooter
          session={activeSession}
          workspaceRoot={state.workspaceRoot ?? null}
        />
      )}
    </div>
  );
}
